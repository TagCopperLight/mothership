use super::{
    output,
    style::{self, Style},
};
use std::{io, os::unix::net::UnixDatagram, path::Path, sync::OnceLock};

const SOCKET: &str = "/run/systemd/journal/socket";
const TOPIC: &str = "MOTHERSHIP_TOPIC";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Source {
    Mothership,
    Probe,
}

impl Source {
    fn identifier(self) -> &'static str {
        match self {
            Source::Mothership => "mothership",
            Source::Probe => "mothership-probe",
        }
    }
}

#[derive(Clone, Copy)]
struct Topic<'a> {
    source: Source,
    key: &'a str,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Level {
    Error,
    Warn,
    Info,
}

impl Level {
    fn priority(self) -> u8 {
        match self {
            Level::Error => 3,
            Level::Warn => 4,
            Level::Info => 6,
        }
    }
}

pub fn error(error: &anyhow::Error) {
    if to_journal() {
        return journal_or_warn(
            Level::Error,
            None,
            &style::clean_lines(&format!("{error:#}")),
        );
    }
    let style = Style::stderr();
    let width = style.terminal.then(style::width);
    eprintln!("{}", output::error(error, style, width));
}

pub fn warn(text: &str) {
    write(Level::Warn, None, text);
}

pub fn info(text: &str) {
    write(Level::Info, None, text);
}

pub fn from(source: Source, level: Level, key: &str, text: &str) {
    write(level, Some(Topic { source, key }), text);
}

pub fn journal(level: Level, key: &str, text: &str) {
    if to_journal() || Path::new(SOCKET).exists() {
        let topic = Topic {
            source: Source::Mothership,
            key,
        };
        journal_or_warn(level, Some(topic), text);
    }
}

fn write(level: Level, topic: Option<Topic>, text: &str) {
    let under_systemd = to_journal();
    if !under_systemd {
        let shown = shown(topic, text);
        match level {
            Level::Error | Level::Warn => println!("{shown}"),
            Level::Info => println!("{}", shown.lines().next().unwrap_or(&shown)),
        }
    }
    if !under_systemd && (topic.is_none() || !Path::new(SOCKET).exists()) {
        return;
    }
    journal_or_warn(level, topic, text);
}

fn shown(topic: Option<Topic>, text: &str) -> String {
    match topic {
        Some(topic) => format!("{}: {text}", topic.key),
        None => text.to_owned(),
    }
}

fn journal_or_warn(level: Level, topic: Option<Topic>, text: &str) {
    if let Err(e) = send(&entry(level, topic, text)) {
        eprintln!("mothership couldn't write to the journal ({e}): {text}");
    }
}

fn send(entry: &[u8]) -> io::Result<()> {
    UnixDatagram::unbound()?.send_to(entry, SOCKET)?;
    Ok(())
}

pub fn to_journal() -> bool {
    static TO_JOURNAL: OnceLock<bool> = OnceLock::new();
    *TO_JOURNAL.get_or_init(|| {
        let Some(stream) = std::env::var_os("JOURNAL_STREAM") else {
            return false;
        };
        let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
        if unsafe { libc::fstat(2, stat.as_mut_ptr()) } != 0 {
            return false;
        }
        let stat = unsafe { stat.assume_init() };
        stream.to_str() == Some(&format!("{}:{}", stat.st_dev, stat.st_ino))
    })
}

fn entry(level: Level, topic: Option<Topic>, text: &str) -> Vec<u8> {
    let source = topic.map_or(Source::Mothership, |topic| topic.source);
    let mut entry = Vec::new();
    field(&mut entry, "PRIORITY", &level.priority().to_string());
    field(&mut entry, "SYSLOG_IDENTIFIER", source.identifier());
    field(&mut entry, "MESSAGE", text);
    if let Some(topic) = topic {
        field(&mut entry, TOPIC, topic.key);
    }
    entry
}

fn field(entry: &mut Vec<u8>, name: &str, value: &str) {
    entry.extend_from_slice(name.as_bytes());
    if value.contains('\n') {
        entry.push(b'\n');
        entry.extend_from_slice(&(value.len() as u64).to_le_bytes());
    } else {
        entry.push(b'=');
    }
    entry.extend_from_slice(value.as_bytes());
    entry.push(b'\n');
}

#[cfg(test)]
#[path = "../../tests/util/log.rs"]
mod tests;
