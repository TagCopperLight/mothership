use crate::sync::item::{Change, Item};
use crate::sync::kind::Kind;
use crate::{fleet::Fleet, fleet::edit::Add, package::Db, sync::revert::Machine};
use anyhow::{Result, bail};
use std::collections::BTreeSet;

#[cfg(test)]
fn refuse_provided(db: &Db, listed: &BTreeSet<String>) -> Result<()> {
    for name in listed {
        if let Some(package) = db.resolve(name)
            && package.name != *name
        {
            bail!(
                "{name} isn't a package, {} provides it: list {} instead",
                package.name,
                package.name
            );
        }
    }
    Ok(())
}

pub fn scan(fleet: &Fleet, db: &Db) -> Result<Vec<Item>> {
    let installed_here = fleet.packages();
    let listed = fleet.listed_packages();
    let mut covered: BTreeSet<&str> = BTreeSet::new();
    let mut missing: Vec<&String> = Vec::new();
    for name in &listed {
        match db.resolve(name) {
            Some(package) if package.name != *name => {
                bail!(
                    "{name} isn't a package, {} provides it: list {} instead",
                    package.name,
                    package.name
                );
            }
            Some(package) => {
                covered.insert(package.name.as_str());
            }
            None => missing.push(name),
        }
    }
    let mut items: Vec<Item> = db
        .packages
        .iter()
        .filter(|p| p.explicit && !covered.contains(p.name.as_str()))
        .map(|p| {
            Item::plain(Kind::Package, Change::Added, &p.name)
                .noting(&p.description)
                .with(Add::ListPackage(p.name.clone()))
                .reverting(Machine::Uninstall(p.name.clone()))
        })
        .collect();
    items.extend(missing.into_iter().map(|name| {
        let item = match installed_here.contains(name) {
            true => Item::plain(Kind::Package, Change::Removed, name)
                .reverting(Machine::Install(name.clone())),
            false => Item::new(Kind::Package, Change::Removed, name, "not installed")
                .noting("built elsewhere, nothing installs it"),
        };
        item.with(Add::UnlistPackage(name.clone()))
    }));
    Ok(items)
}

#[cfg(test)]
#[path = "../../../tests/sync/scan/packages.rs"]
mod tests;
