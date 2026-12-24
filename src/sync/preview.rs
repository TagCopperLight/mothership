use crate::{
    home::chezmoi,
    home::snapshot::Snapshot,
    package::Archive,
    secrets::Keys,
    system::user::{self, User},
    util::cmd::{self, As},
    util::file,
    util::hash,
    util::output,
    util::style::{self, Paint, Style},
    util::walk,
};
use anyhow::{Context, Result, bail};
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Command,
    sync::Mutex,
};

const SNIFF: usize = 8 * 1024;

pub enum Preview {
    None,
    Contents(PathBuf),
    Files {
        dir: PathBuf,
        rels: Vec<PathBuf>,
    },
    Names(Vec<PathBuf>),
    Home {
        path: PathBuf,
        user: User,
    },
    Diff {
        old: PathBuf,
        new: PathBuf,
    },
    Original {
        path: PathBuf,
        archive: Archive,
    },
    Chezmoi {
        path: PathBuf,
        root: Box<chezmoi::Root>,
    },
    Unit(String),
    AsUser {
        path: PathBuf,
        user: User,
    },
    Decrypted {
        source: PathBuf,
        keys: Keys,
        now: Option<PathBuf>,
    },
    Rendered {
        old: Vec<u8>,
        now: Option<PathBuf>,
    },
    Locked,
    Dconf(Vec<String>),
}

#[derive(Default)]
pub struct Seen(Mutex<BTreeMap<PathBuf, String>>);

impl Seen {
    fn keep(&self, path: &Path, digest: String) {
        self.0
            .lock()
            .expect("seen lock not poisoned")
            .insert(path.to_path_buf(), digest);
    }

    fn keep_file(&self, path: &Path) -> Result<()> {
        self.keep(path, hash::sha256(&file::content(path)?));
        Ok(())
    }

    pub fn check(&self, path: &Path, now: &str) -> Result<()> {
        if self
            .0
            .lock()
            .expect("seen lock not poisoned")
            .get(path)
            .map(String::as_str)
            != Some(now)
        {
            bail!("it changed since it was shown: pass, then review it again");
        }
        Ok(())
    }
}

impl Preview {
    fn machine_file(&self) -> Option<&Path> {
        match self {
            Preview::Contents(path)
            | Preview::Original { path, .. }
            | Preview::Diff { new: path, .. }
            | Preview::Decrypted {
                now: Some(path), ..
            }
            | Preview::Rendered {
                now: Some(path), ..
            } => Some(path),
            _ => None,
        }
    }

    pub fn lines(&self, seen: &Seen) -> Vec<String> {
        match self.render(seen) {
            Ok(lines) => lines,
            Err(e) => vec![format!("can't show it: {e:#}")],
        }
    }

    pub fn show(&self, seen: &Seen, style: Style) -> bool {
        let lines = self.lines(seen);
        let lines = match self.is_diff() {
            true => numbered(&lines),
            false => lines.iter().map(|line| (None, line.as_str())).collect(),
        };
        let digits = lines.iter().filter_map(|(number, _)| *number).max();
        let digits = digits.map_or(0, |number| number.to_string().len());
        let side = if digits > 0 { digits + 1 } else { 0 };
        let gutter = output::NAMES_AT + side + 2;
        let width = style::width().saturating_sub(gutter);
        for (number, line) in &lines {
            let paints: &[Paint] = match line.chars().next() {
                Some('+') if self.is_diff() => &[Paint::Green],
                Some('-') if self.is_diff() => &[Paint::Red],
                _ => &[],
            };
            let mut number = number.map_or(String::new(), |number| number.to_string());
            for row in style::wrap(&style::clean(line), width) {
                let side = format!("{:side$}│", format!("{number:>digits$}"));
                let row = format!(
                    "{} {}",
                    style.paint(side, &[Paint::Dim]),
                    style.paint(row, paints)
                );
                println!("{}{}", " ".repeat(output::NAMES_AT), row.trim_end());
                number.clear();
            }
        }
        !lines.is_empty()
    }

    fn is_diff(&self) -> bool {
        match self {
            Preview::Diff { .. } | Preview::Original { .. } | Preview::Chezmoi { .. } => true,
            Preview::Decrypted { now, .. } | Preview::Rendered { now, .. } => now.is_some(),
            _ => false,
        }
    }

    fn render(&self, seen: &Seen) -> Result<Vec<String>> {
        if let Some(path) = self.machine_file()
            && !fs::symlink_metadata(path)?.is_dir()
        {
            seen.keep_file(path)?;
        }
        Ok(match self {
            Preview::None => Vec::new(),
            Preview::Locked => vec!["locked: this machine's key can't open it".into()],
            Preview::Contents(path) => contents(path)?,
            Preview::Files { dir, rels } => {
                for rel in rels {
                    seen.keep_file(&dir.join(rel))?;
                }
                files(dir, rels)?
            }
            Preview::Names(rels) => rels
                .iter()
                .map(|rel| rel.to_string_lossy().into_owned())
                .collect(),
            Preview::Diff { old, new } => diff(old, new)?,
            Preview::Original { path, archive } => original(path, archive)?,
            Preview::Home { path, user } => {
                let snapshot = Snapshot::take(user, &[path])?;
                seen.keep(path, snapshot.digest().to_owned());
                contents(&snapshot.path(user, path)?)?
            }
            Preview::Chezmoi { path, root } => {
                let snapshot = Snapshot::take(root.user(), &[path])?;
                seen.keep(path, snapshot.digest().to_owned());
                let args = ["diff", "--reverse", "--no-pager", "--color=false"].map(OsStr::new);
                let args = [&args[..], &[path.as_os_str()]].concat();
                let diff = String::from_utf8_lossy(&root.output(&snapshot, &args)?).into_owned();
                hunks(&diff)
            }
            Preview::Unit(name) => {
                lines(&cmd::stdout(As::Root, "systemctl", &["cat", "--", name])?)
            }
            Preview::AsUser { path, user } => user.with_rights(|| contents(path))?,
            Preview::Decrypted { source, keys, now } => {
                show_bytes(&keys.decrypt(source)?, now.as_deref())?
            }
            Preview::Rendered { old, now } => show_bytes(old, now.as_deref())?,
            Preview::Dconf(lines) => lines.clone(),
        })
    }
}

fn show_bytes(plain: &[u8], now: Option<&Path>) -> Result<Vec<String>> {
    match now {
        Some(now) => diff_bytes(plain, now),
        None => {
            if plain[..plain.len().min(SNIFF)].contains(&0) {
                return Ok(vec![format!("binary file, {} bytes", plain.len())]);
            }
            Ok(lines(&String::from_utf8_lossy(plain)))
        }
    }
}

fn lines(text: &str) -> Vec<String> {
    text.lines().map(str::to_owned).collect()
}

fn contents(path: &Path) -> Result<Vec<String>> {
    let meta = fs::symlink_metadata(path)?;
    if meta.is_symlink() {
        let target = fs::read_link(path)?;
        return Ok(vec![format!("→ {}", target.to_string_lossy())]);
    }
    if meta.is_dir() {
        return files(path, &walk::files(path)?);
    }
    let mut file = fs::File::open(path)?;
    let mut head = [0u8; SNIFF];
    let mut read_head = 0;
    while read_head < SNIFF {
        match file.read(&mut head[read_head..])? {
            0 => break,
            n => read_head += n,
        }
    }
    if head[..read_head].contains(&0) {
        return Ok(vec![format!("binary file, {} bytes", meta.len())]);
    }
    let mut all = Vec::with_capacity(meta.len().min(1 << 20) as usize);
    all.extend_from_slice(&head[..read_head]);
    if read_head == SNIFF {
        file.read_to_end(&mut all)?;
    }
    Ok(lines(&String::from_utf8_lossy(&all)))
}

fn files(dir: &Path, rels: &[PathBuf]) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for rel in rels {
        out.push(format!("── {}", rel.to_string_lossy()));
        out.extend(contents(&dir.join(rel))?);
    }
    Ok(out)
}

fn diff(old: &Path, new: &Path) -> Result<Vec<String>> {
    let out = Command::new("git")
        .args(["diff", "--no-index", "--no-ext-diff", "--color=never"])
        .arg("--no-textconv")
        .args([old, new])
        .current_dir("/")
        .env_clear()
        .envs([
            ("PATH", user::SYSTEM_PATH),
            ("LANG", "C.UTF-8"),
            ("GIT_CONFIG_NOSYSTEM", "1"),
            ("GIT_CONFIG_GLOBAL", "/dev/null"),
        ])
        .output()
        .context("running git diff")?;
    if out.status.code() != Some(0) && out.status.code() != Some(1) {
        bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(hunks(&String::from_utf8_lossy(&out.stdout)))
}

fn original(path: &Path, archive: &Archive) -> Result<Vec<String>> {
    if !archive.path.exists() {
        let mut out = vec![format!(
            "The package cache no longer has {}, so here is the file:",
            archive.path.display()
        )];
        out.extend(contents(path)?);
        return Ok(out);
    }
    diff_bytes(&archive.shipped(path)?, path)
}

fn diff_bytes(old: &[u8], new: &Path) -> Result<Vec<String>> {
    let mut file = tempfile::NamedTempFile::new()?;
    file.write_all(old)?;
    diff(file.path(), new)
}

fn numbered(diff: &[String]) -> Vec<(Option<usize>, &str)> {
    let mut lines = Vec::new();
    let mut next = None;
    for line in diff {
        let start = line.strip_prefix("@@ ").and_then(|hunk| {
            let (_, new) = hunk.split_once('+')?;
            let end = new.find([',', ' '])?;
            new[..end].parse::<usize>().ok()
        });
        if start.is_some() {
            if next.is_some() {
                lines.push((None, "…"));
            }
            next = start;
            continue;
        }
        let number = match line.starts_with(['-', '\\']) {
            true => None,
            false => {
                let number = next;
                next = next.map(|number| number + 1);
                number
            }
        };
        lines.push((number, line.as_str()));
    }
    lines
}

fn hunks(diff: &str) -> Vec<String> {
    let start = diff.lines().position(|l| l.starts_with("@@"));
    lines(diff).into_iter().skip(start.unwrap_or(0)).collect()
}

#[cfg(test)]
#[path = "../../tests/sync/preview.rs"]
mod tests;
