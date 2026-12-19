use super::etc;
use crate::{
    fleet::Fleet,
    sync::item::{Change, Guess, Item, Secret},
    util::file,
    util::style,
    util::walk,
};
use anyhow::Result;
use std::{
    collections::BTreeMap,
    fs,
    io::{ErrorKind, Read},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    thread,
};

const READ: usize = 1 << 20;
const SNIFF: usize = 8 * 1024;

enum Shape {
    Marker(&'static str),
    Token { prefix: &'static str, min: usize },
}

const SHAPES: [(Shape, &str); 10] = [
    (Shape::Marker("PRIVATE KEY-----"), "a private key"),
    (Shape::Marker("PRIVATE KEY BLOCK-----"), "a private key"),
    (Shape::Marker("AGE-SECRET-KEY-1"), "an age key"),
    (
        Shape::Token {
            prefix: "ghp_",
            min: 36,
        },
        "a GitHub token",
    ),
    (
        Shape::Token {
            prefix: "gho_",
            min: 36,
        },
        "a GitHub token",
    ),
    (
        Shape::Token {
            prefix: "ghu_",
            min: 36,
        },
        "a GitHub token",
    ),
    (
        Shape::Token {
            prefix: "ghs_",
            min: 36,
        },
        "a GitHub token",
    ),
    (
        Shape::Token {
            prefix: "github_pat_",
            min: 22,
        },
        "a GitHub token",
    ),
    (
        Shape::Token {
            prefix: "sk-",
            min: 20,
        },
        "an API key",
    ),
    (
        Shape::Token {
            prefix: "tskey-",
            min: 20,
        },
        "a Tailscale key",
    ),
];

fn token_in_bytes(bytes: &[u8]) -> Option<&'static str> {
    let is_word = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'-';
    SHAPES.iter().find_map(|(shape, name)| {
        let found = match shape {
            Shape::Marker(marker) => find_bytes(bytes, marker.as_bytes()).is_some(),
            Shape::Token { prefix, min } => {
                let needle = prefix.as_bytes();
                let mut offset = 0;
                let mut matched = false;
                while let Some(pos) = find_bytes(&bytes[offset..], needle) {
                    let at = offset + pos;
                    let before_ok = at == 0 || !is_word(bytes[at - 1]);
                    if before_ok {
                        let rest = &bytes[at + needle.len()..];
                        let len = rest.iter().take_while(|&&b| is_word(b)).count();
                        if len >= *min {
                            matched = true;
                            break;
                        }
                    }
                    offset = at + needle.len();
                }
                matched
            }
        };
        found.then_some(*name)
    })
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    let first = *needle.first()?;
    let len = needle.len();
    if haystack.len() < len {
        return None;
    }
    let mut i = 0;
    let end = haystack.len() - len;
    while i <= end {
        let rest = &haystack[i..=end];
        let pos = rest.iter().position(|&b| b == first)?;
        let at = i + pos;
        if &haystack[at..at + len] == needle {
            return Some(at);
        }
        i = at + 1;
    }
    None
}

#[cfg(test)]
fn token_in(text: &str) -> Option<&'static str> {
    token_in_bytes(text.as_bytes())
}

fn token_at(path: &Path, buf: &mut Vec<u8>) -> Result<Option<&'static str>> {
    let mut opened = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)?;
    if !opened.metadata()?.is_file() {
        return Ok(None);
    }
    buf.clear();
    let mut head = [0u8; SNIFF];
    let mut read_head = 0;
    while read_head < SNIFF {
        match opened.read(&mut head[read_head..])? {
            0 => break,
            n => read_head += n,
        }
    }
    if head[..read_head].contains(&0) {
        return Ok(None);
    }
    buf.extend_from_slice(&head[..read_head]);
    if read_head == SNIFF {
        opened.take((READ - SNIFF) as u64).read_to_end(buf)?;
    }
    Ok(token_in_bytes(buf))
}

pub fn finish_all(fleet: &Fleet, items: Vec<Item>) -> Result<Vec<Item>> {
    type Group = (Option<usize>, Vec<(usize, Item)>);
    let mut groups: BTreeMap<Option<usize>, Vec<(usize, Item)>> = BTreeMap::new();
    for (idx, item) in items.into_iter().enumerate() {
        groups.entry(item.member).or_default().push((idx, item));
    }
    let groups: Vec<Group> = groups.into_iter().collect();
    let mut done: Vec<(usize, Vec<Item>)> = thread::scope(|s| {
        let handles: Vec<_> = groups
            .into_iter()
            .map(|(member, group)| {
                s.spawn(move || {
                    let work = || {
                        let mut buf = Vec::new();
                        let mut out = Vec::with_capacity(group.len());
                        for (idx, item) in group {
                            out.push((idx, finish_in_scope(fleet, item, &mut buf)?));
                        }
                        Ok::<_, anyhow::Error>(out)
                    };
                    match member {
                        None => work(),
                        Some(i) => fleet.members[i].user().with_rights(work),
                    }
                })
            })
            .collect();
        let mut all = Vec::new();
        for handle in handles {
            all.extend(crate::util::parallel::join(handle)?);
        }
        Ok::<_, anyhow::Error>(all)
    })?;
    done.sort_by_key(|(idx, _)| *idx);
    Ok(done.into_iter().flat_map(|(_, items)| items).collect())
}

fn finish_in_scope(fleet: &Fleet, mut item: Item, buf: &mut Vec<u8>) -> Result<Vec<Item>> {
    match item.folder.take() {
        None => Ok(vec![judged_in_scope(fleet, item, buf).0]),
        Some(folder) if item.guess.is_some() => split_in_scope(fleet, item, folder.files, buf),
        Some(folder) => {
            item.folder = Some(folder);
            Ok(vec![item])
        }
    }
}

fn judged_in_scope(
    fleet: &Fleet,
    mut item: Item,
    buf: &mut Vec<u8>,
) -> (Item, Option<&'static str>) {
    let Some(guess) = item.guess.take() else {
        return (item, None);
    };
    let (path, new) = match &guess {
        Guess::New(path) => (path, true),
        Guess::Tracked(path) => (path, false),
    };
    let base = match item.member.map(|i| &fleet.members[i]) {
        None => new.then_some(Path::new(file::ETC)),
        Some(member) => new.then_some(member.user().home.as_path()),
    };
    let found = Found::at_with(path, base, buf);
    if item.change == Change::Added && item.note.is_empty() {
        item.note = found.describe();
    }
    let token = found.token();
    (judge_secret(item, &found, new), token)
}

fn split_in_scope(
    fleet: &Fleet,
    mut folder: Item,
    files: Vec<Item>,
    buf: &mut Vec<u8>,
) -> Result<Vec<Item>> {
    let Some(Guess::New(dir)) = folder.guess.take() else {
        unreachable!("a folder is always guessed as new");
    };
    let total = files.len();
    let mut token = None;
    let mut judged_files = Vec::new();
    for file in files {
        let Some(Guess::New(path)) = &file.guess else {
            unreachable!("a folder's file is always guessed as new");
        };
        let path = path.clone();
        let (file, found) = judged_in_scope(fleet, file, buf);
        token = token.or(found);
        judged_files.push((path, file));
    }
    let secrets = judged_files
        .iter()
        .filter(|(_, file)| file.secret != Secret::No)
        .count();
    let marked = |item: Item, count: usize, secret: bool| {
        let files = match count == total {
            true => style::count(total, "file"),
            false => format!("{count} of {}", style::count(total, "file")),
        };
        match (token, secret) {
            (Some(token), true) => item
                .noting(format!("{files}, holds what looks like {token}"))
                .secret(Secret::Token),
            (None, true) => item.noting(files).secret(Secret::Guessed),
            (_, false) => item.noting(files),
        }
    };
    if !folder.reviewed() || secrets == 0 || secrets == total {
        let files = judged_files.into_iter().map(|(_, file)| file).collect();
        return Ok(vec![marked(
            folder.holding(files, true),
            total,
            secrets > 0,
        )]);
    }
    let (secret, clear): (Vec<_>, Vec<_>) = judged_files
        .into_iter()
        .partition(|(_, file)| file.secret != Secret::No);
    let rest = total - secrets;
    Ok(vec![
        marked(etc::folder(&dir, secret, false)?, secrets, true),
        marked(etc::folder(&dir, clear, false)?, rest, false),
    ])
}

enum Found {
    Missing,
    Link(PathBuf),
    Folder {
        files: usize,
        private: bool,
        token: Option<&'static str>,
    },
    File {
        private: bool,
        token: Option<&'static str>,
    },
    Unreadable(anyhow::Error),
}

impl Found {
    #[cfg(test)]
    fn at(path: &Path, base: Option<&Path>) -> Found {
        Found::at_with(path, base, &mut Vec::new())
    }

    fn at_with(path: &Path, base: Option<&Path>, buf: &mut Vec<u8>) -> Found {
        let found = match fs::symlink_metadata(path) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Found::Missing,
            found => found,
        };
        let found = found.map_err(anyhow::Error::from).and_then(|meta| {
            if meta.is_symlink() {
                return Ok(Found::Link(fs::read_link(path)?));
            }
            let hidden = match base {
                Some(base) => hidden_below(path, base)?,
                None => false,
            };
            if !meta.is_dir() {
                return Ok(Found::File {
                    private: hidden || walk::private(&meta),
                    token: token_at(path, buf)?,
                });
            }
            let mut files = 0usize;
            let mut private = hidden || (base.is_some() && closed(&meta));
            let mut token = None;
            let mut stack = vec![(path.to_path_buf(), private)];
            while let Some((dir, dir_closed)) = stack.pop() {
                let Some(entries) = file::if_found(fs::read_dir(&dir))? else {
                    continue;
                };
                for entry in entries {
                    let entry = entry?;
                    let meta = entry.metadata()?;
                    let entry_path = entry.path();
                    if meta.is_dir() {
                        let sub_closed = dir_closed || (base.is_some() && closed(&meta));
                        stack.push((entry_path, sub_closed));
                    } else if meta.is_file() || meta.is_symlink() {
                        files += 1;
                        private |= dir_closed || walk::private(&meta);
                        if token.is_none() && meta.is_file() {
                            token = token_at(&entry_path, buf)?;
                        }
                    }
                }
            }
            Ok(Found::Folder {
                files,
                private,
                token,
            })
        });
        found.unwrap_or_else(Found::Unreadable)
    }

    fn describe(&self) -> String {
        match self {
            Found::Link(target) => format!("→ {}", target.display()),
            Found::Folder { files, .. } => style::count(*files, "file"),
            Found::Missing | Found::File { .. } => String::new(),
            Found::Unreadable(e) => format!("can't read it: {e:#}"),
        }
    }

    fn private(&self) -> bool {
        match self {
            Found::Missing | Found::Link(_) => false,
            Found::Folder { private, .. } | Found::File { private, .. } => *private,
            Found::Unreadable(_) => true,
        }
    }

    fn token(&self) -> Option<&'static str> {
        match self {
            Found::Folder { token, .. } | Found::File { token, .. } => *token,
            Found::Missing | Found::Link(_) | Found::Unreadable(_) => None,
        }
    }
}

fn hidden_below(path: &Path, base: &Path) -> Result<bool> {
    for dir in path.ancestors().skip(1).take_while(|dir| *dir != base) {
        if !dir.starts_with(base) {
            break;
        }
        if closed(&fs::metadata(dir)?) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn closed(dir: &fs::Metadata) -> bool {
    dir.permissions().mode() & 0o001 == 0
}

fn judge_secret(item: Item, found: &Found, new: bool) -> Item {
    if let Some(token) = found.token() {
        let holds = format!("holds what looks like {token}");
        let note = match item.note.is_empty() {
            true => holds,
            false => format!("{}, {holds}", item.note),
        };
        item.noting(note).secret(Secret::Token)
    } else if new && found.private() {
        item.secret(Secret::Guessed)
    } else {
        item
    }
}

#[cfg(test)]
#[path = "../../../tests/sync/scan/secret.rs"]
mod tests;
