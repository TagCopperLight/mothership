use super::{folder, services};
use crate::sync::item::{Adding, Change, Item, Secret, Section};
use crate::sync::kind::Kind;
use crate::{
    fleet::edit::Add,
    fleet::{self, Fleet},
    package::{Backup, Db, Origin, Package},
    secrets::{self, Storage},
    sync::preview::Preview,
    sync::revert::{Etc, Machine, Revert},
    system::systemd,
    trust::sign,
    util::file,
    util::hash,
    util::style,
    util::walk,
};
use anyhow::{Context, Result};
use std::{
    collections::HashSet,
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

const ACCOUNT_FILES: [&str; 7] = [
    "/etc/passwd",
    "/etc/group",
    "/etc/shadow",
    "/etc/gshadow",
    "/etc/subuid",
    "/etc/subgid",
    "/etc/shells",
];

pub fn scan(fleet: &Fleet, db: &Db) -> Result<Vec<Item>> {
    let declared = &fleet.etc;
    let declared_paths: HashSet<PathBuf> = declared
        .iter()
        .map(|rel| Path::new(file::ETC).join(rel))
        .collect();

    let templates: Vec<&PathBuf> = declared
        .iter()
        .filter(|rel| {
            fleet.template_etc.contains(*rel)
                && (!fleet.secret_etc.contains(*rel) || fleet.etc_open())
        })
        .collect();
    if templates.len() > 1 {
        crate::util::parallel::map(&templates, |rel| fleet.etc_contents(rel).map(drop))?;
    }

    let mut items = Vec::new();
    for rel in declared {
        let path = Path::new(file::ETC).join(rel);
        let secret = fleet.secret_etc.contains(rel);
        if secret && !fleet.etc_open() {
            items.push(Item::locked(Kind::Etc, path.display().to_string()));
            continue;
        }
        let item =
            |change, detail| Item::new(Kind::Etc, change, path.display().to_string(), detail);
        let layer = fleet.layer(rel).map(str::to_owned);
        let item = match compare(fleet, rel, &path)? {
            Compare::Same => None,
            Compare::Differs(rendered) => Some(
                item(Change::Edited, "edited")
                    .with(Add::CopyEtc {
                        rels: vec![rel.clone()],
                        storage: Storage::Clear,
                        layer: layer.clone(),
                    })
                    .reverting(Etc::Write(path.clone()))
                    .showing(fleet_side(fleet, rel, rendered, Some(&path)))
                    .guessing_tracked(&path),
            ),
            Compare::Missing(rendered) => Some(
                item(Change::Removed, "deleted")
                    .with(Add::RemoveEtc {
                        rels: vec![rel.clone()],
                        layer,
                    })
                    .reverting(Etc::Write(path.clone()))
                    .showing(fleet_side(fleet, rel, rendered, None)),
            ),
        };
        items.extend(item.map(|item| {
            if secret {
                item.secret(Secret::Fleet)
            } else {
                item
            }
        }));
    }

    let mut changed = Vec::new();
    for package in &db.packages {
        for backup in &package.backups {
            let path = &backup.path;
            if let Ok(rel) = path.strip_prefix(file::ETC)
                && !declared_paths.contains(path)
                && !ACCOUNT_FILES.contains(&path.to_string_lossy().as_ref())
            {
                changed.extend(edited(package, backup, rel)?);
            }
        }
    }
    changed.sort_by(|a, b| a.subject.cmp(&b.subject));
    items.extend(changed);

    let (owned_dirs, owned_files): (Vec<&str>, Vec<&str>) = db
        .packages
        .iter()
        .flat_map(|p| &p.files)
        .map(String::as_str)
        .filter(|path| path.starts_with("/etc/"))
        .partition(|path| path.ends_with('/'));
    let mut known: HashSet<PathBuf> = owned_files.into_iter().map(PathBuf::from).collect();
    known.extend(declared_paths);
    known.extend(ACCOUNT_FILES.iter().map(PathBuf::from));
    known.insert(PathBuf::from(fleet::MACHINE));
    known.insert(PathBuf::from(secrets::ROOT_KEY));
    known.insert(PathBuf::from(sign::KEY));
    known.extend(crate::services::account::WRITTEN.map(PathBuf::from));
    known.extend(crate::probe::unit::known());
    known.extend(crate::sync::automatic::known());
    known.extend(services::global_defaults(db.distro)?);
    let known_dirs = owned_dirs
        .into_iter()
        .map(|dir| PathBuf::from(dir.trim_end_matches('/')))
        .collect();
    let ignored = |path: &Path| fleet.ignore.matches(Kind::Etc, &path.display().to_string());
    let walk = walk::unknown(
        Path::new(file::ETC),
        &known,
        &known_dirs,
        &systemd::is_enablement,
        &ignored,
    )?;
    for path in &walk.unknown {
        items.push(
            match fs::symlink_metadata(path)?.is_dir() && !ignored(path) {
                true => new_folder(path)?,
                false => new(path)?,
            },
        );
    }
    items.extend(walk.unreadable.into_iter().map(|place| {
        Item::new(
            Kind::Etc,
            Change::Unreadable,
            place.path.display().to_string(),
            "unreadable",
        )
        .noting(place.why)
    }));
    Ok(items)
}

fn new(path: &Path) -> Result<Item> {
    Ok(
        Item::new(Kind::Etc, Change::Added, path.display().to_string(), "new")
            .with(Add::CopyEtc {
                rels: vec![path.strip_prefix(file::ETC)?.to_path_buf()],
                storage: Storage::Clear,
                layer: None,
            })
            .reverting(Etc::Delete(path.to_path_buf()))
            .showing(Preview::Contents(path.to_path_buf()))
            .guessing(path),
    )
}

fn new_folder(dir: &Path) -> Result<Item> {
    let files = walk::files(dir)?
        .into_iter()
        .map(|rel| {
            let file = dir.join(rel);
            Ok((file.clone(), new(&file)?))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(folder(dir, files, true)?.guessing(dir))
}

pub fn folder(dir: &Path, files: Vec<(PathBuf, Item)>, whole: bool) -> Result<Item> {
    let rels = |base: &Path| {
        files
            .iter()
            .map(|(path, _)| Ok(path.strip_prefix(base)?.to_path_buf()))
            .collect::<Result<Vec<_>>>()
    };
    let item = Item::new(Kind::Etc, Change::Added, dir.display().to_string(), "new")
        .with(Add::CopyEtc {
            rels: rels(Path::new(file::ETC))?,
            storage: Storage::Clear,
            layer: None,
        })
        .showing(Preview::Files {
            dir: dir.to_path_buf(),
            rels: rels(dir)?,
        });
    let item = match whole {
        true => item.reverting(Etc::Delete(dir.to_path_buf())),
        false => item,
    };
    Ok(item.holding(files.into_iter().map(|(_, file)| file).collect(), whole))
}

pub fn collapse_deleted(fleet: &Fleet, items: &mut Vec<Item>) -> Result<()> {
    let mut kept = Vec::with_capacity(items.len());
    let mut deleted = Vec::new();
    for item in items.drain(..) {
        if item.kind == Kind::Etc
            && item.section == Section::Machine
            && item.change == Change::Removed
            && !fleet.ignore.matches(Kind::Etc, &item.subject)
            && let Some(Revert::Machine(Machine::Etc(Etc::Write(path)))) = &item.revert
        {
            deleted.push((path.clone(), item));
        } else {
            kept.push(item);
        }
    }
    let etc_root = Path::new(file::ETC);
    let tracked: Vec<PathBuf> = fleet.etc.iter().map(|rel| etc_root.join(rel)).collect();
    let collapsed = folder::collapse_deleted(
        etc_root,
        &tracked,
        deleted,
        |dirs| {
            Ok(dirs
                .iter()
                .filter(|dir| folder::is_missing(dir))
                .map(|dir| dir.to_path_buf())
                .collect())
        },
        |a, b| etc_layer(a) == etc_layer(b),
        deleted_folder,
    )?;
    kept.extend(collapsed.items);
    *items = kept;
    Ok(())
}

fn etc_layer(item: &Item) -> Option<&str> {
    match &item.add {
        Adding::Offered(Add::RemoveEtc { layer, .. }) => layer.as_deref(),
        _ => None,
    }
}

fn deleted_folder(dir: &Path, files: Vec<(PathBuf, Item)>) -> Result<Item> {
    let rels = files
        .iter()
        .map(|(path, _)| Ok(path.strip_prefix(file::ETC)?.to_path_buf()))
        .collect::<Result<Vec<_>>>()?;
    let names = files
        .iter()
        .map(|(path, _)| Ok(path.strip_prefix(dir)?.to_path_buf()))
        .collect::<Result<Vec<_>>>()?;
    let layer = etc_layer(&files[0].1).map(str::to_owned);
    let secret = files.iter().any(|(_, file)| file.secret == Secret::Fleet);
    let count = style::count(files.len(), "file");
    let children = files.into_iter().map(|(_, file)| file).collect();
    let item = Item::new(
        Kind::Etc,
        Change::Removed,
        dir.display().to_string(),
        "deleted",
    )
    .noting(count)
    .with(Add::RemoveEtc { rels, layer })
    .showing(Preview::Names(names))
    .holding(children, true);
    Ok(if secret {
        item.secret(Secret::Fleet)
    } else {
        item
    })
}

fn fleet_side(fleet: &Fleet, rel: &Path, rendered: Option<Vec<u8>>, now: Option<&Path>) -> Preview {
    if let Some(old) = rendered {
        return Preview::Rendered {
            old,
            now: now.map(Path::to_path_buf),
        };
    }
    let source = fleet.etc_source(rel);
    match (fleet.secret_etc.contains(rel), now) {
        (true, now) => Preview::Decrypted {
            source,
            keys: fleet.root_keys().clone(),
            now: now.map(Path::to_path_buf),
        },
        (false, Some(now)) => Preview::Diff {
            old: source,
            new: now.to_path_buf(),
        },
        (false, None) => Preview::Contents(source),
    }
}

enum Compare {
    Same,
    Differs(Option<Vec<u8>>),
    Missing(Option<Vec<u8>>),
}

fn compare(fleet: &Fleet, rel: &Path, path: &Path) -> Result<Compare> {
    let (same, rendered) = if fleet.etc_is_link(rel)? {
        let wanted = fs::read_link(fleet.etc_source(rel))?;
        (fs::read_link(path).map(|target| target == wanted), None)
    } else {
        let wanted = fleet.etc_contents(rel)?;
        let same = fs::read(path).map(|bytes| bytes == wanted);
        let rendered = fleet.template_etc.contains(rel).then_some(wanted);
        (same, rendered)
    };
    Ok(match same {
        Ok(true) => Compare::Same,
        Ok(false) => Compare::Differs(rendered),
        Err(e) if e.kind() == ErrorKind::NotFound => Compare::Missing(rendered),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    })
}

fn edited(package: &Package, backup: &Backup, rel: &Path) -> Result<Option<Item>> {
    let path = &backup.path;
    let item = |change, detail| Item::new(Kind::Etc, change, path.display().to_string(), detail);
    let Some(actual) =
        hash::md5_file(path).with_context(|| format!("reading {}", path.display()))?
    else {
        return Ok(None);
    };
    if actual == backup.md5 {
        return Ok(None);
    }
    let item = item(Change::Edited, "edited").with(Add::CopyEtc {
        rels: vec![rel.to_path_buf()],
        storage: Storage::Clear,
        layer: None,
    });
    let item = match backup.origin {
        Origin::Archive if package.archive.cached() => item
            .noting(format!("owned by {}", package.name))
            .reverting(Etc::Restore {
                path: path.clone(),
                archive: package.archive.clone(),
            })
            .showing(Preview::Original {
                path: path.clone(),
                archive: package.archive.clone(),
            }),
        Origin::Archive => item
            .noting(format!(
                "owned by {}, whose archive isn't in the package cache to restore it from",
                package.name
            ))
            .showing(Preview::Contents(path.clone())),
        Origin::Script => item
            .noting(format!("written by {}'s install script", package.name))
            .showing(Preview::Contents(path.clone())),
    };
    Ok(Some(item.guessing(path)))
}
