use super::{Get, Release, fetch, owner, state::Failed};
use crate::{
    fleet::Fleet,
    system::systemd::{self, Shown},
    util::{cmd, file},
};
use anyhow::{Context, Result, bail};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    thread,
    time::Duration,
};

const ROUNDS: u32 = 30;
const EVERY: Duration = Duration::from_secs(1);
const MODE: u32 = 0o755;

pub enum Change {
    Write(PathBuf),
    Delete(PathBuf),
}

impl Change {
    pub fn path(&self) -> &Path {
        match self {
            Change::Write(path) | Change::Delete(path) => path,
        }
    }
}

pub struct Units<'a> {
    pub show: &'a dyn Fn(&[&str]) -> Result<Vec<Shown>>,
    pub restart: &'a dyn Fn(&[&str]) -> Result<()>,
    pub pause: &'a dyn Fn(Duration),
}

pub fn run(fleet: &Fleet, changes: &[&Change]) -> Result<()> {
    let units = Units {
        show: &systemd::show,
        restart: &|units| cmd::root("systemctl", &[&["restart", "--"][..], units].concat()),
        pause: &thread::sleep,
    };
    let mut failed = Failed::load()?;
    swap(
        &fleet.system.releases,
        &fleet.system.services,
        changes,
        &crate::util::http::download,
        &units,
        &mut failed,
    )?;
    failed.save()
}

pub fn swap(
    releases: &BTreeMap<String, Release>,
    services: &[String],
    changes: &[&Change],
    get: Get,
    units: &Units,
    failed: &mut Failed,
) -> Result<()> {
    let mut new = Vec::new();
    let mut touched = BTreeSet::new();
    for change in changes {
        let path = change.path();
        let bytes = match change {
            Change::Write(_) => {
                let (name, release, binary) = owner(releases, path).with_context(|| {
                    format!("no release of the fleet installs {}", path.display())
                })?;
                touched.insert(name);
                Some(fetch(get, &release.url(&binary.asset), &binary.sha256)?)
            }
            Change::Delete(_) => None,
        };
        let old = file::if_found(fs::read(path))
            .with_context(|| format!("reading {}", path.display()))?;
        new.push((path, bytes, old));
    }
    for (path, bytes, _) in &new {
        put(path, bytes.as_deref())?;
    }
    let paths: Vec<&Path> = new
        .iter()
        .filter(|(_, bytes, _)| bytes.is_some())
        .map(|(path, ..)| *path)
        .collect();
    let services: Vec<&str> = services.iter().map(String::as_str).collect();
    let running: Vec<Shown> = (units.show)(&services)?
        .into_iter()
        .filter(|shown| {
            shown.running() && shown.programs.iter().any(|p| paths.contains(&p.as_path()))
        })
        .collect();
    if running.is_empty() {
        return Ok(());
    }
    let names: Vec<&str> = running.iter().map(|shown| shown.unit.as_str()).collect();
    (units.restart)(&names)?;
    println!("Restarted {}", names.join(", "));
    let Err(why) = watch(units, &running) else {
        return Ok(());
    };
    for (path, _, old) in &new {
        put(path, old.as_deref())?;
    }
    (units.restart)(&names)?;
    for name in touched {
        failed.add(name, &releases[name]);
    }
    println!("Put the binaries that ran before back, since {why:#}");
    Ok(())
}

fn put(path: &Path, bytes: Option<&[u8]>) -> Result<()> {
    match bytes {
        Some(bytes) => file::write(path, bytes, MODE),
        None => file::remove_if_found(path).map(drop),
    }
    .with_context(|| format!("changing {}", path.display()))
}

fn watch(units: &Units, restarted: &[Shown]) -> Result<()> {
    let names: Vec<&str> = restarted.iter().map(|shown| shown.unit.as_str()).collect();
    let mut first = None::<BTreeMap<String, u64>>;
    for round in 0..=ROUNDS {
        let now = (units.show)(&names)?;
        let base = first.get_or_insert_with(|| {
            now.iter()
                .map(|shown| (shown.unit.clone(), shown.restarts))
                .collect()
        });
        for shown in &now {
            if !shown.running() {
                bail!("{} is {} after the update", shown.unit, shown.active);
            }
            if base
                .get(&shown.unit)
                .is_some_and(|before| shown.restarts > *before)
            {
                bail!("{} restarted on its own after the update", shown.unit);
            }
        }
        if round == ROUNDS {
            if let Some(shown) = now.iter().find(|shown| shown.active != "active") {
                bail!("{} is still {} after {ROUNDS}s", shown.unit, shown.active);
            }
            return Ok(());
        }
        (units.pause)(EVERY);
    }
    unreachable!("the last round returns")
}

pub fn problems(fleet: &Fleet) -> Result<Vec<String>> {
    let failed = Failed::load()?;
    Ok(fleet
        .system
        .releases
        .iter()
        .filter(|(name, release)| failed.holds(name, release))
        .map(|(name, release)| {
            format!(
                "{name}: {} failed to start, so its binaries went back",
                release.version
            )
        })
        .collect())
}

pub fn forget_outdated(fleet: &Fleet) -> Result<()> {
    let mut failed = Failed::load()?;
    failed.keep_current(&fleet.system.releases);
    failed.save()
}

#[cfg(test)]
#[path = "../../tests/release/apply.rs"]
mod tests;
