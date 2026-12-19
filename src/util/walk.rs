use anyhow::{Context, Result};
use std::{
    collections::HashSet,
    fs,
    io::{self, ErrorKind},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};

pub struct Walk {
    pub unknown: Vec<PathBuf>,
    pub unreadable: Vec<Unreadable>,
}

pub struct Unreadable {
    pub path: PathBuf,
    pub why: String,
}

pub fn unknown(
    root: &Path,
    known: &HashSet<PathBuf>,
    known_dirs: &HashSet<PathBuf>,
    skip: &dyn Fn(&Path) -> bool,
    ignored: &dyn Fn(&Path) -> bool,
) -> Result<Walk> {
    let mut open = known_dirs.clone();
    for path in known.iter().chain(known_dirs) {
        for ancestor in path.ancestors().skip(1) {
            if !open.insert(ancestor.to_path_buf()) {
                break;
            }
        }
    }
    let mut walk = Walk {
        unknown: Vec::new(),
        unreadable: Vec::new(),
    };
    let rules = Rules {
        known,
        open: &open,
        skip,
        ignored,
        device: fs::metadata(root)
            .with_context(|| format!("reading {}", root.display()))?
            .dev(),
    };
    visit(root, true, &rules, &mut walk);
    walk.unknown.sort();
    walk.unreadable.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(walk)
}

struct Rules<'a> {
    known: &'a HashSet<PathBuf>,
    open: &'a HashSet<PathBuf>,
    skip: &'a dyn Fn(&Path) -> bool,
    ignored: &'a dyn Fn(&Path) -> bool,
    device: u64,
}

enum Entry {
    File,
    Dir,
    Elsewhere,
    Unreadable(io::Error),
}

fn listing(dir: &Path, open: bool, rules: &Rules) -> io::Result<Vec<(PathBuf, Entry)>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if (open && rules.known.contains(&path)) || (rules.skip)(&path) {
            continue;
        }
        let kind = match entry.file_type() {
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(e) => Entry::Unreadable(e),
            Ok(ft) if ft.is_dir() => match entry.metadata() {
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                Err(e) => Entry::Unreadable(e),
                Ok(meta) if meta.dev() != rules.device => Entry::Elsewhere,
                Ok(_) => Entry::Dir,
            },
            Ok(ft) if ft.is_file() || ft.is_symlink() => Entry::File,
            Ok(_) => Entry::Elsewhere,
        };
        found.push((path, kind));
    }
    Ok(found)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Contents {
    Nothing,
    New,
    Mixed,
}

fn visit(dir: &Path, open: bool, rules: &Rules, walk: &mut Walk) -> Contents {
    if !open && (rules.ignored)(dir) {
        walk.unknown.push(dir.to_path_buf());
        return Contents::Mixed;
    }
    let mark = walk.unknown.len();
    let entries = match listing(dir, open, rules) {
        Ok(entries) => entries,
        Err(e) if e.kind() == ErrorKind::NotFound => return Contents::Nothing,
        Err(e) => {
            walk.unreadable(dir.to_path_buf(), e);
            return Contents::Mixed;
        }
    };
    let mut state = Contents::Nothing;
    for (path, entry) in entries {
        match entry {
            Entry::Elsewhere => {}
            Entry::Unreadable(e) => {
                walk.unreadable(path, e);
                state = Contents::Mixed;
            }
            Entry::File => {
                if !open && state != Contents::Mixed && (rules.ignored)(&path) {
                    state = Contents::Mixed;
                } else if state == Contents::Nothing {
                    state = Contents::New;
                }
                walk.unknown.push(path);
            }
            Entry::Dir => {
                let child_open = open && rules.open.contains(&path);
                let child = visit(&path, child_open, rules, walk);
                if child_open {
                    state = Contents::Mixed;
                } else {
                    match child {
                        Contents::Nothing => {}
                        Contents::New if state == Contents::Nothing => state = Contents::New,
                        Contents::New => {}
                        Contents::Mixed => state = Contents::Mixed,
                    }
                }
            }
        }
    }
    if !open && state == Contents::New {
        walk.unknown.truncate(mark);
        walk.unknown.push(dir.to_path_buf());
    }
    state
}

impl Walk {
    fn unreadable(&mut self, path: PathBuf, error: io::Error) {
        self.unreadable.push(Unreadable {
            path,
            why: error.to_string(),
        });
    }
}

pub fn files(root: &Path) -> Result<Vec<PathBuf>> {
    Ok(files_with_metadata(root)?
        .into_iter()
        .map(|(path, _)| path)
        .collect())
}

pub fn files_with_metadata(root: &Path) -> Result<Vec<(PathBuf, fs::Metadata)>> {
    let mut found = Vec::new();
    let mut dirs = vec![root.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        let Some(entries) = crate::util::file::if_found(fs::read_dir(&dir))
            .with_context(|| format!("reading {}", dir.display()))?
        else {
            continue;
        };
        for entry in entries {
            let entry = entry?;
            let meta = entry.metadata()?;
            if meta.is_dir() {
                dirs.push(entry.path());
            } else if meta.is_file() || meta.is_symlink() {
                found.push((entry.path().strip_prefix(root)?.to_path_buf(), meta));
            }
        }
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(found)
}

pub fn private(meta: &fs::Metadata) -> bool {
    meta.is_file() && meta.permissions().mode() & 0o004 == 0
}

pub fn children(dir: &Path) -> Result<Vec<PathBuf>> {
    let Some(entries) = crate::util::file::if_found(fs::read_dir(dir))
        .with_context(|| format!("reading {}", dir.display()))?
    else {
        return Ok(Vec::new());
    };
    let mut paths = entries
        .map(|entry| Ok(entry?.path()))
        .collect::<Result<Vec<_>>>()?;
    paths.sort();
    Ok(paths)
}

#[cfg(test)]
#[path = "../../tests/util/walk.rs"]
mod tests;
