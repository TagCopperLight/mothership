use super::{Checks, folder, join};
use crate::sync::item::{Change, Item, Secret};
use crate::sync::kind::Kind;
use crate::{
    fleet::edit::Add,
    fleet::{Fleet, Member},
    home::chezmoi,
    secrets::Storage,
    sync::preview::Preview,
    sync::revert::User,
    util::cmd::{self, As},
    util::style,
};
use anyhow::{Context, Result};
use std::{
    collections::{BTreeSet, HashSet},
    ffi::OsStr,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    thread,
};

pub struct Chezmoi {
    pub managed: Vec<PathBuf>,
    encrypted: BTreeSet<PathBuf>,
    status: Vec<u8>,
}

impl Chezmoi {
    pub fn load(member: &Member, which: Checks) -> Result<Self> {
        let user = member.user();
        let status_args: &[&str] = if member.open {
            &["status"]
        } else {
            &["status", "--exclude", "encrypted"]
        };
        if which == Checks::Apply {
            let status = cmd::bytes(As::User(user), "chezmoi", status_args)?;
            let has_deleted = status
                .split(|b| *b == b'\n')
                .any(|line| matches!(line, [b'D', _, b' ', ..]));
            let need_encrypted = !member.open || !status.is_empty();
            return thread::scope(|s| {
                let managed =
                    has_deleted.then(|| s.spawn(|| chezmoi::managed(user, "files,symlinks")));
                let encrypted =
                    need_encrypted.then(|| s.spawn(|| chezmoi::managed(user, "encrypted")));
                Ok(Chezmoi {
                    managed: match managed {
                        Some(h) => join(h)?,
                        None => Vec::new(),
                    },
                    encrypted: match encrypted {
                        Some(h) => join(h)?.into_iter().collect(),
                        None => BTreeSet::new(),
                    },
                    status,
                })
            });
        }
        thread::scope(|s| {
            let managed = s.spawn(|| chezmoi::managed(user, "files,symlinks"));
            let encrypted = s.spawn(|| chezmoi::managed(user, "encrypted"));
            let status = s.spawn(|| cmd::bytes(As::User(user), "chezmoi", status_args));
            Ok(Chezmoi {
                managed: join(managed)?,
                encrypted: join(encrypted)?.into_iter().collect(),
                status: join(status)?,
            })
        })
    }
}

pub fn scan(fleet: &Fleet, member: &Member, chezmoi: &Chezmoi) -> Result<Vec<Item>> {
    let user = member.user();
    let Chezmoi {
        managed,
        encrypted,
        status,
    } = chezmoi;
    let managed_set: HashSet<&Path> = managed.iter().map(PathBuf::as_path).collect();
    let mut items = Vec::new();
    let mut deleted_files = Vec::new();
    let mut deleted_dirs = Vec::new();
    let root = member.chezmoi_root(fleet);
    for line in status
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
    {
        let (here, target, rel) = status_line(line).with_context(|| {
            format!("chezmoi status printed {:?}", String::from_utf8_lossy(line))
        })?;
        if here == b'R' || target == b'R' {
            continue;
        }
        let edited = here != b' ';
        let (change, detail) = chezmoi_status(if edited { here } else { target }, edited);
        let path = chezmoi::in_home(user, &user.home.join(rel))?;
        let add = if edited && change == Change::Removed {
            Add::Forget(path.clone())
        } else {
            Add::Update {
                path: path.clone(),
                storage: Storage::Clear,
            }
        };
        let subject = user.tilde(&path);
        let item = match detail {
            Some(detail) => Item::new(Kind::File, change, subject, detail),
            None => Item::plain(Kind::File, change, subject),
        }
        .with(add)
        .reverting(User::ApplyFile {
            path: path.clone(),
            edited,
        })
        .showing(Preview::Chezmoi {
            path: path.clone(),
            root: Box::new(root.clone()),
        });
        let item = if encrypted.contains(&path) {
            item.secret(Secret::Fleet)
        } else {
            item.guessing_tracked(&path)
        };
        if edited && change == Change::Removed && !member.ignore.matches(Kind::File, &item.subject)
        {
            if managed_set.contains(path.as_path()) {
                deleted_files.push((path, item));
            } else {
                deleted_dirs.push((path, item));
            }
        } else {
            items.push(item);
        }
    }
    let collapsed = folder::collapse_deleted(
        &user.home,
        managed,
        deleted_files,
        |dirs| {
            user.with_rights(|| {
                Ok(dirs
                    .iter()
                    .filter(|dir| folder::is_missing(dir))
                    .map(|dir| dir.to_path_buf())
                    .collect())
            })
        },
        |_, _| true,
        |dir, files| deleted_folder(user, dir, files),
    )?;
    items.extend(collapsed.items);
    for (dir_path, item) in deleted_dirs {
        if !collapsed
            .dirs
            .iter()
            .any(|root| dir_path == *root || dir_path.starts_with(root))
        {
            items.push(item);
        }
    }
    if !member.open {
        items.extend(
            encrypted
                .iter()
                .map(|path| Item::locked(Kind::File, user.tilde(path))),
        );
    }

    Ok(items)
}

fn deleted_folder(
    user: &crate::system::user::User,
    dir: &Path,
    files: Vec<(PathBuf, Item)>,
) -> Result<Item> {
    let names = files
        .iter()
        .map(|(path, _)| Ok(path.strip_prefix(dir)?.to_path_buf()))
        .collect::<Result<Vec<_>>>()?;
    let secret = files.iter().any(|(_, file)| file.secret == Secret::Fleet);
    let count = style::count(files.len(), "file");
    let children = files.into_iter().map(|(_, file)| file).collect();
    let item = Item::plain(Kind::File, Change::Removed, user.tilde(dir))
        .noting(count)
        .with(Add::Forget(dir.to_path_buf()))
        .reverting(User::ApplyFile {
            path: dir.to_path_buf(),
            edited: true,
        })
        .showing(Preview::Names(names))
        .holding(children, true);
    Ok(if secret {
        item.secret(Secret::Fleet)
    } else {
        item
    })
}

fn status_line(line: &[u8]) -> Option<(u8, u8, &Path)> {
    match line {
        [here, target, b' ', rest @ ..] if !rest.is_empty() => {
            Some((*here, *target, Path::new(OsStr::from_bytes(rest))))
        }
        _ => None,
    }
}

fn chezmoi_status(code: u8, edited: bool) -> (Change, Option<&'static str>) {
    match (code, edited) {
        (b'A', true) => (Change::Added, Some("created")),
        (b'D', true) => (Change::Removed, None),
        (_, true) => (Change::Edited, None),
        (b'A', false) => (Change::Removed, Some("missing")),
        (b'D', false) => (Change::Added, Some("dropped by the fleet")),
        (_, false) => (Change::Edited, Some("changed in the fleet")),
    }
}

#[cfg(test)]
#[path = "../../../tests/sync/scan/files.rs"]
mod tests;
