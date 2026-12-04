use crate::sync::item::Item;
use anyhow::Result;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

pub struct Collapsed {
    pub items: Vec<Item>,
    pub dirs: Vec<PathBuf>,
}

pub fn is_missing(dir: &Path) -> bool {
    matches!(fs::symlink_metadata(dir), Err(e) if e.kind() == ErrorKind::NotFound)
}

pub fn collapse_deleted(
    root: &Path,
    tracked: &[PathBuf],
    deleted: Vec<(PathBuf, Item)>,
    missing: impl FnOnce(&[&Path]) -> Result<HashSet<PathBuf>>,
    same_group: impl Fn(&Item, &Item) -> bool,
    make_folder: impl Fn(&Path, Vec<(PathBuf, Item)>) -> Result<Item>,
) -> Result<Collapsed> {
    if deleted.is_empty() {
        return Ok(Collapsed {
            items: Vec::new(),
            dirs: Vec::new(),
        });
    }
    let mut tracked_counts: HashMap<&Path, usize> = HashMap::new();
    for path in tracked {
        for dir in ancestors_below(path, root) {
            *tracked_counts.entry(dir).or_insert(0) += 1;
        }
    }
    let mut deleted_counts: HashMap<&Path, usize> = HashMap::new();
    let mut first_item: HashMap<&Path, usize> = HashMap::new();
    let mut mixed: HashSet<&Path> = HashSet::new();
    for (i, (path, item)) in deleted.iter().enumerate() {
        for dir in ancestors_below(path, root) {
            *deleted_counts.entry(dir).or_insert(0) += 1;
            let first = *first_item.entry(dir).or_insert(i);
            if !same_group(&deleted[first].1, item) {
                mixed.insert(dir);
            }
        }
    }
    let candidates: Vec<&Path> = deleted_counts
        .iter()
        .filter(|(dir, count)| {
            **count > 0
                && !mixed.contains(*dir)
                && tracked_counts.get(*dir).copied() == Some(**count)
        })
        .map(|(dir, _)| *dir)
        .collect();
    let gone = if candidates.is_empty() {
        HashSet::new()
    } else {
        missing(&candidates)?
    };
    let mut items = Vec::new();
    let mut groups: BTreeMap<PathBuf, Vec<(PathBuf, Item)>> = BTreeMap::new();
    for (path, item) in deleted {
        let folder = ancestors_below(&path, root)
            .into_iter()
            .rev()
            .find(|dir| gone.contains(*dir))
            .map(Path::to_path_buf);
        match folder {
            Some(dir) => groups.entry(dir).or_default().push((path, item)),
            None => items.push(item),
        }
    }
    let mut dirs = Vec::with_capacity(groups.len());
    for (dir, mut files) in groups {
        files.sort_by(|(a, _), (b, _)| a.cmp(b));
        items.push(make_folder(&dir, files)?);
        dirs.push(dir);
    }
    Ok(Collapsed { items, dirs })
}

fn ancestors_below<'a>(path: &'a Path, root: &Path) -> Vec<&'a Path> {
    if !path.starts_with(root) {
        return Vec::new();
    }
    path.ancestors()
        .skip(1)
        .take_while(|dir| *dir != root)
        .collect()
}

#[cfg(test)]
#[path = "../../../tests/sync/scan/folder.rs"]
mod tests;
