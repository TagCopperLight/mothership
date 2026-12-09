use super::Ships;
use crate::{
    fleet::Fleet,
    release::{self, BIN, apply::Change as Binary, state::Failed},
    sync::item::{Change, Item, Section},
    sync::kind::Kind,
    sync::revert::Machine,
    trust::update,
    util::{hash, walk},
};
use anyhow::{Context, Result};
use std::{collections::HashSet, path::Path};

const HANDMADE: &str = "the fleet can't rebuild a binary made by hand";
const DELETED: &str = "drop it from the release in system.toml by hand";

pub fn scan(fleet: &Fleet, ships: &Ships) -> Result<Vec<Item>> {
    let failed = Failed::load()?;
    let mut items = Vec::new();
    let mut tracked = HashSet::new();
    for (name, release) in &fleet.system.releases {
        tracked.extend(release.binaries.keys().map(|binary| release::path(binary)));
        if failed.holds(name, release) {
            let mut item = Item::new(Kind::Binary, Change::Edited, format!("release {name}"), "rolled back")
                .noting(format!(
                    "{} failed to start, so the binaries that ran before are back until the fleet changes",
                    release.version
                ));
            item.section = Section::Attention;
            items.push(item);
            continue;
        }
        for (binary, wanted) in &release.binaries {
            let wanted = wanted
                .here()
                .with_context(|| format!("releases.{name}.binaries.{binary}"))?;
            let path = release::path(binary);
            let subject = path.display().to_string();
            let item = match hash::sha256_file(&path)? {
                Some(actual) if actual == wanted.sha256 => continue,
                Some(_) => {
                    Item::new(Kind::Binary, Change::Edited, subject, "edited").because(HANDMADE)
                }
                None => {
                    Item::new(Kind::Binary, Change::Removed, subject, "deleted").because(DELETED)
                }
            };
            items.push(item.reverting(Machine::Binary(Binary::Write(path))));
        }
    }
    for path in walk::children(Path::new(BIN))? {
        if path.is_dir()
            || tracked.contains(&path)
            || path == Path::new(update::BINARY)
            || ships.path(&path, None)?
        {
            continue;
        }
        let subject = path.display().to_string();
        items.push(
            Item::new(Kind::Binary, Change::Added, subject, "not in the fleet")
                .because(HANDMADE)
                .reverting(Machine::Binary(Binary::Delete(path))),
        );
    }
    Ok(items)
}
