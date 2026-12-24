use crate::{
    system::user::User,
    util::{progress, style},
};
use anyhow::{Context, Result, bail};
use std::{
    ffi::OsStr,
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd, RawFd},
        unix::process::CommandExt,
    },
    process::{Child, Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

const USER_QUERY_LIMIT: Duration = Duration::from_secs(60);
const USER_RUN_LIMIT: Duration = Duration::from_secs(2 * 60 * 60);
const DRAIN_AFTER_EXIT: Duration = Duration::from_secs(2);

#[derive(Clone, Copy)]
pub enum As<'a> {
    Root,
    User(&'a User),
}

impl As<'_> {
    pub fn command<S: AsRef<OsStr>>(self, program: &str, args: &[S]) -> Command {
        let mut command = match self {
            As::Root => Command::new(program),
            As::User(user) => {
                let mut runuser = Command::new("runuser");
                runuser
                    .args(["-u", &user.name, "--", program])
                    .current_dir(&user.home)
                    .env_clear()
                    .envs(user.environment())
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped());
                unsafe {
                    runuser.pre_exec(|| match libc::setsid() {
                        -1 => Err(io::Error::last_os_error()),
                        _ => Ok(()),
                    });
                }
                runuser
            }
        };
        command.args(args);
        command
    }

    fn limit(self, user_limit: Duration) -> Option<Duration> {
        match self {
            As::Root => None,
            As::User(_) => Some(user_limit),
        }
    }
}

pub fn stdout<S: AsRef<OsStr>>(who: As, program: &str, args: &[S]) -> Result<String> {
    Ok(String::from_utf8(bytes(who, program, args)?)?)
}

pub fn bytes<S: AsRef<OsStr>>(who: As, program: &str, args: &[S]) -> Result<Vec<u8>> {
    let limit = who.limit(USER_QUERY_LIMIT);
    capture(who.command(program, args), program, args, limit, None, None)
}

pub fn bytes_with_env<S: AsRef<OsStr>>(
    who: As,
    program: &str,
    args: &[S],
    env: &[(&str, &str)],
) -> Result<Vec<u8>> {
    let limit = who.limit(USER_QUERY_LIMIT);
    let mut command = who.command(program, args);
    command.envs(env.iter().copied());
    capture(command, program, args, limit, None, None)
}

pub fn bytes_allowing_exit<S: AsRef<OsStr>>(
    who: As,
    program: &str,
    args: &[S],
    code: i32,
) -> Result<Vec<u8>> {
    let limit = who.limit(USER_QUERY_LIMIT);
    capture(
        who.command(program, args),
        program,
        args,
        limit,
        Some(code),
        None,
    )
}

pub fn output<S: AsRef<OsStr>>(command: Command, program: &str, args: &[S]) -> Result<Vec<u8>> {
    capture(command, program, args, None, None, None)
}

pub fn output_within<S: AsRef<OsStr>>(
    command: Command,
    program: &str,
    args: &[S],
    limit: Duration,
) -> Result<Vec<u8>> {
    capture(command, program, args, Some(limit), None, None)
}

pub fn status_within<S: AsRef<OsStr>>(
    command: Command,
    program: &str,
    args: &[S],
    limit: Duration,
) -> Result<()> {
    show(command, program, args, Some(limit))
}

pub fn output_with_input<S: AsRef<OsStr>>(
    command: Command,
    program: &str,
    args: &[S],
    input: &[u8],
) -> Result<Vec<u8>> {
    capture(command, program, args, None, None, Some(input))
}

fn capture<S: AsRef<OsStr>>(
    mut command: Command,
    program: &str,
    args: &[S],
    limit: Option<Duration>,
    also_ok: Option<i32>,
    input: Option<&[u8]>,
) -> Result<Vec<u8>> {
    let mut child = command
        .stdin(match input {
            Some(_) => Stdio::piped(),
            None => Stdio::null(),
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("running {program}"))?;
    let (finished, written) = match input {
        Some(bytes) => {
            let stdin = child.stdin.take().expect("stdin is piped");
            thread::scope(|s| {
                let writer = s.spawn(move || write_stdin(stdin, bytes));
                let finished = finish(child, limit, Sink::Keep);
                let written = writer.join().expect("the writing thread doesn't panic");
                (finished, Some(written))
            })
        }
        None => (finish(child, limit, Sink::Keep), None),
    };
    let (status, out, err) = finished?;
    if !status.success() && status.code() != also_ok {
        bail!(
            "{program} {} failed: {}",
            shown(args),
            style::clean_lines(String::from_utf8_lossy(&err).trim())
        );
    }
    if let Some(written) = written {
        written.with_context(|| format!("writing to {program}"))?;
    }
    Ok(out)
}

pub fn found(who: As, program: &str) -> bool {
    bytes(who, "sh", &["-c", "command -v \"$1\"", "sh", program]).is_ok()
}

pub fn run<S: AsRef<OsStr>>(who: As, program: &str, args: &[S]) -> Result<()> {
    show(
        who.command(program, args),
        program,
        args,
        who.limit(USER_RUN_LIMIT),
    )
}

pub fn root<S: AsRef<OsStr>>(program: &str, args: &[S]) -> Result<()> {
    run(As::Root, program, args)
}

pub fn with_input<S: AsRef<OsStr>>(who: As, program: &str, args: &[S], input: &[u8]) -> Result<()> {
    let mut cmd = who.command(program, args);
    hide(&mut cmd);
    cmd.stdin(Stdio::piped());
    let mut child = spawn(cmd, program)?;
    let stdin = child.stdin.take().expect("stdin is piped");
    let (finished, written) = thread::scope(|s| {
        let writer = s.spawn(move || write_stdin(stdin, input));
        let finished = finish(child, who.limit(USER_RUN_LIMIT), Sink::Show);
        let written = writer.join().expect("the writing thread doesn't panic");
        (finished, written)
    });
    let (status, ..) = finished?;
    if !status.success() {
        bail!("{program} {} failed", shown(args));
    }
    written.with_context(|| format!("writing to {program}"))
}

fn write_stdin(mut stdin: std::process::ChildStdin, input: &[u8]) -> io::Result<()> {
    unsafe {
        let mut pipe: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut pipe);
        libc::sigaddset(&mut pipe, libc::SIGPIPE);
        libc::pthread_sigmask(libc::SIG_BLOCK, &pipe, std::ptr::null_mut());
    }
    stdin.write_all(input)
}

pub fn status<S: AsRef<OsStr>>(command: Command, program: &str, args: &[S]) -> Result<()> {
    show(command, program, args, None)
}

fn hide(command: &mut Command) {
    if progress::hides_output() {
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
    }
}

fn show<S: AsRef<OsStr>>(
    mut command: Command,
    program: &str,
    args: &[S],
    limit: Option<Duration>,
) -> Result<()> {
    hide(&mut command);
    let child = spawn(command, program)?;
    let (status, ..) = finish(child, limit, Sink::Show)?;
    if !status.success() {
        bail!("{program} {} failed", shown(args));
    }
    Ok(())
}

fn shown<S: AsRef<OsStr>>(args: &[S]) -> String {
    let args: Vec<_> = args.iter().map(|a| a.as_ref().to_string_lossy()).collect();
    style::clean(&args.join(" "))
}

fn spawn(mut cmd: Command, program: &str) -> Result<Child> {
    cmd.spawn().with_context(|| format!("running {program}"))
}

#[derive(Clone, Copy)]
enum Sink {
    Show,
    Keep,
}

fn set_nonblock(fd: RawFd) {
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        if flags >= 0 {
            libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
        }
    }
}

fn open_pidfd(pid: u32) -> Option<OwnedFd> {
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid as libc::pid_t, 0) } as libc::c_int;
    if fd >= 0 {
        Some(unsafe { OwnedFd::from_raw_fd(fd) })
    } else {
        None
    }
}

fn drain_pipe(
    reader: &mut dyn Read,
    sink: Sink,
    to_err: bool,
    keep: &mut Vec<u8>,
    shown: &mut Vec<u8>,
) -> bool {
    let mut buf = [0u8; 8192];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => {
                if let Sink::Show = sink {
                    show_lines(shown, to_err, true);
                }
                return false;
            }
            Ok(n) => {
                let bytes = &buf[..n];
                match sink {
                    Sink::Keep => keep.extend_from_slice(bytes),
                    Sink::Show => {
                        shown.extend_from_slice(bytes);
                        show_lines(shown, to_err, false);
                    }
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return true,
            Err(e) => {
                let message = format!("\nreading the command's output failed: {e}\n");
                match sink {
                    Sink::Keep => keep.extend_from_slice(message.as_bytes()),
                    Sink::Show => {
                        shown.extend_from_slice(message.as_bytes());
                        show_lines(shown, true, true);
                    }
                }
                return false;
            }
        }
    }
}

fn finish(
    mut child: Child,
    limit: Option<Duration>,
    sink: Sink,
) -> Result<(ExitStatus, Vec<u8>, Vec<u8>)> {
    let pid = child.id();
    let mut pidfd = open_pidfd(pid);
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    if let Some(p) = &stdout {
        set_nonblock(p.as_raw_fd());
    }
    if let Some(p) = &stderr {
        set_nonblock(p.as_raw_fd());
    }
    let mut out = Vec::new();
    let mut err = Vec::new();
    let mut shown_out = Vec::new();
    let mut shown_err = Vec::new();
    let deadline = limit.map(|l| Instant::now() + l);
    let mut status: Option<ExitStatus> = None;
    let mut drain_until: Option<Instant> = None;

    loop {
        if let Some(s) = status {
            if stdout.is_none() && stderr.is_none() {
                return Ok((s, out, err));
            }
        } else if let Some(found) = child.try_wait()? {
            status = Some(found);
            pidfd = None;
            drain_until = Some(Instant::now() + DRAIN_AFTER_EXIT);
        }

        if let Some(ref mut p) = stdout
            && !drain_pipe(p, sink, false, &mut out, &mut shown_out)
        {
            stdout = None;
        }
        if let Some(ref mut p) = stderr
            && !drain_pipe(p, sink, true, &mut err, &mut shown_err)
        {
            stderr = None;
        }

        if let Some(s) = status {
            if stdout.is_none() && stderr.is_none() {
                return Ok((s, out, err));
            }
            if drain_until.is_some_and(|until| Instant::now() >= until) {
                if let Sink::Show = sink {
                    show_lines(&mut shown_out, false, true);
                    show_lines(&mut shown_err, true, true);
                }
                return Ok((s, out, err));
            }
        } else if let (Some(limit), Some(end)) = (limit, deadline)
            && Instant::now() >= end
        {
            unsafe { libc::kill(-(pid as i32), libc::SIGKILL) };
            let _ = child.wait();
            bail!("it took longer than {} s", limit.as_secs());
        }

        let mut fds = [libc::pollfd {
            fd: -1,
            events: 0,
            revents: 0,
        }; 3];
        let mut nfds = 0usize;
        if let Some(p) = &stdout {
            fds[nfds] = libc::pollfd {
                fd: p.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            nfds += 1;
        }
        if let Some(p) = &stderr {
            fds[nfds] = libc::pollfd {
                fd: p.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            nfds += 1;
        }
        if let Some(p) = &pidfd {
            fds[nfds] = libc::pollfd {
                fd: p.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            nfds += 1;
        }

        let timeout_ms: libc::c_int = if let Some(until) = drain_until {
            let rem = until.saturating_duration_since(Instant::now());
            rem.as_millis().min(libc::c_int::MAX as u128) as libc::c_int
        } else if let Some(end) = deadline {
            let rem = end.saturating_duration_since(Instant::now());
            let capped = if pidfd.is_none() {
                rem.min(Duration::from_millis(10))
            } else {
                rem
            };
            capped.as_millis().min(libc::c_int::MAX as u128) as libc::c_int
        } else if pidfd.is_some() {
            -1
        } else {
            10
        };

        let rc = unsafe { libc::poll(fds.as_mut_ptr(), nfds as libc::nfds_t, timeout_ms) };
        if rc < 0 {
            let e = io::Error::last_os_error();
            if e.kind() != io::ErrorKind::Interrupted {
                return Err(e.into());
            }
        }
    }
}

fn show_lines(pending: &mut Vec<u8>, to_err: bool, all: bool) {
    let end = match all {
        true => pending.len(),
        false => match pending.iter().rposition(|b| matches!(b, b'\n' | b'\r')) {
            Some(i) => i + 1,
            None => return,
        },
    };
    if end == 0 {
        return;
    }
    if progress::hides_output() {
        progress::heard(&String::from_utf8_lossy(&pending[..end]));
        pending.drain(..end);
        return;
    }
    let text: String = String::from_utf8_lossy(&pending[..end])
        .split_inclusive(['\n', '\r'])
        .map(|line| {
            let (body, end) = match line.strip_suffix(['\n', '\r']) {
                Some(body) => (body, &line[body.len()..]),
                None => (line, ""),
            };
            format!("{}{end}", style::clean(body))
        })
        .collect();
    pending.drain(..end);
    let written = match to_err {
        true => io::stderr().write_all(text.as_bytes()),
        false => io::stdout().write_all(text.as_bytes()),
    };
    drop(written);
}

#[cfg(test)]
#[path = "../../tests/util/cmd.rs"]
mod tests;
