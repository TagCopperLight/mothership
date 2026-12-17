use super::{File, Release, owner, state::State};
use crate::{
    fleet::{
        Fleet, Member,
        credentials::{self, Host},
    },
    system::systemd::{self, Shown},
    util::file,
    util::log::{self, Level},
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

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Scope {
    System,
    User(String),
}

impl Scope {
    fn label(&self, unit: &str) -> String {
        match self {
            Scope::System => unit.to_owned(),
            Scope::User(user) => format!("{unit} ({user})"),
        }
    }
}

type Show<'a> = &'a dyn Fn(&Scope, &[&str]) -> Result<Vec<Shown>>;
type Restart<'a> = &'a dyn Fn(&Scope, &[&str]) -> Result<()>;

pub struct Units<'a> {
    pub show: Show<'a>,
    pub restart: Restart<'a>,
    pub pause: &'a dyn Fn(Duration),
}

pub fn run(fleet: &Fleet, changes: &[&Change]) -> Result<Vec<String>> {
    let units = Units {
        show: &|scope, units| match scope {
            Scope::System => systemd::show(units),
            Scope::User(name) => {
                let user = fleet
                    .members
                    .iter()
                    .find(|member| member.name == *name)
                    .map(Member::user)
                    .with_context(|| format!("no member named {name}"))?;
                systemd::show_user(user, units)
            }
        },
        restart: &|scope, units| match scope {
            Scope::System => systemd::restart(units),
            Scope::User(name) => systemd::restart_user(name, units),
        },
        pause: &thread::sleep,
    };
    let mut services = Vec::new();
    if !fleet.system.services.is_empty() {
        services.push((Scope::System, fleet.system.services.as_slice()));
    }
    for member in &fleet.members {
        if !member.config.user_services.is_empty() {
            services.push((
                Scope::User(member.name.clone()),
                member.config.user_services.as_slice(),
            ));
        }
    }
    let releases = &fleet.system.releases;
    let mut state = State::load()?;
    let token = || credentials::open(fleet, Host::GitHub);
    let download = |release: &Release, file: &File| {
        super::download(&crate::util::http::download_with, &token, release, file)
    };
    let swapped = swap(releases, &services, changes, &download, &units, &mut state)?;
    for name in swapped.releases {
        let version = &releases[name].version;
        let failure = swapped.failure.as_deref();
        let (level, text) = said(state.version(name), version, failure);
        if failure.is_none() {
            state.installed(name, version);
        }
        log::topic(level, &format!("programs/{name}"), &text);
    }
    state.save()?;
    Ok(swapped.restarted)
}

fn said(previous: Option<&str>, version: &str, failure: Option<&str>) -> (Level, String) {
    match (failure, previous) {
        (Some(why), _) => (
            Level::Warn,
            format!("Update to {version} failed and rolled back: {why}"),
        ),
        (None, None) => (Level::Info, format!("Installed {version}")),
        (None, Some(old)) if old == version => (Level::Info, format!("Still on {version}")),
        (None, Some(old)) => (Level::Info, format!("Updated {old} → {version}")),
    }
}

pub struct Swapped<'a> {
    releases: BTreeSet<&'a str>,
    restarted: Vec<String>,
    failure: Option<String>,
}

pub fn swap<'a>(
    releases: &'a BTreeMap<String, Release>,
    services: &[(Scope, &[String])],
    changes: &[&Change],
    download: &dyn Fn(&Release, &File) -> Result<Vec<u8>>,
    units: &Units,
    state: &mut State,
) -> Result<Swapped<'a>> {
    let mut new = Vec::new();
    let mut touched = BTreeSet::new();
    for change in changes {
        let path = change.path();
        let bytes = match change {
            Change::Write(_) => {
                let (name, release, binary) = owner(releases, path).with_context(|| {
                    format!("no release of the fleet installs {}", path.display())
                })?;
                let file = binary
                    .here()
                    .with_context(|| format!("releases.{name}.binaries.{}", path.display()))?;
                touched.insert(name);
                Some(download(release, file)?)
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
    let mut swapped = Swapped {
        releases: touched,
        restarted: Vec::new(),
        failure: None,
    };
    if paths.is_empty() {
        return Ok(swapped);
    }
    let mut running = Vec::new();
    for (scope, list) in services {
        let names: Vec<&str> = list.iter().map(String::as_str).collect();
        let found: Vec<Shown> = (units.show)(scope, &names)?
            .into_iter()
            .filter(|shown| {
                shown.running() && shown.programs.iter().any(|p| paths.contains(&p.as_path()))
            })
            .collect();
        if !found.is_empty() {
            running.push((scope.clone(), found));
        }
    }
    if running.is_empty() {
        return Ok(swapped);
    }
    let labels: Vec<String> = running
        .iter()
        .flat_map(|(scope, group)| group.iter().map(|shown| scope.label(&shown.unit)))
        .collect();
    let outcome = restart_all(units, &running).and_then(|()| {
        println!("Restarted {}", labels.join(", "));
        swapped.restarted = labels;
        watch(units, &running)
    });
    let Err(why) = outcome else {
        return Ok(swapped);
    };
    for (path, _, old) in &new {
        put(path, old.as_deref())?;
    }
    restart_all(units, &running)?;
    for name in &swapped.releases {
        state.add(name, &releases[*name]);
    }
    swapped.failure = Some(format!("{why:#}"));
    Ok(swapped)
}

fn restart_all(units: &Units, running: &[(Scope, Vec<Shown>)]) -> Result<()> {
    for (scope, group) in running {
        let names: Vec<&str> = group.iter().map(|shown| shown.unit.as_str()).collect();
        (units.restart)(scope, &names)?;
    }
    Ok(())
}

fn put(path: &Path, bytes: Option<&[u8]>) -> Result<()> {
    match bytes {
        Some(bytes) => file::write(path, bytes, MODE),
        None => file::remove_if_found(path).map(drop),
    }
    .with_context(|| format!("changing {}", path.display()))
}

fn watch(units: &Units, restarted: &[(Scope, Vec<Shown>)]) -> Result<()> {
    let mut first = None::<BTreeMap<(Scope, String), u64>>;
    for round in 0..=ROUNDS {
        let mut now = Vec::new();
        for (scope, group) in restarted {
            let names: Vec<&str> = group.iter().map(|shown| shown.unit.as_str()).collect();
            let shown = (units.show)(scope, &names)?;
            for expected in group {
                let Some(current) = shown.iter().find(|s| s.unit == expected.unit) else {
                    bail!("{} stopped after the update", scope.label(&expected.unit));
                };
                now.push((scope.clone(), current.clone()));
            }
        }
        let base = first.get_or_insert_with(|| {
            now.iter()
                .map(|(scope, shown)| ((scope.clone(), shown.unit.clone()), shown.restarts))
                .collect()
        });
        for (scope, shown) in &now {
            if !shown.running() {
                bail!(
                    "{} is {} after the update",
                    scope.label(&shown.unit),
                    shown.active
                );
            }
            if base
                .get(&(scope.clone(), shown.unit.clone()))
                .is_some_and(|before| shown.restarts > *before)
            {
                bail!(
                    "{} restarted on its own after the update",
                    scope.label(&shown.unit)
                );
            }
        }
        if round == ROUNDS {
            if let Some((scope, shown)) = now.iter().find(|(_, shown)| shown.active != "active") {
                bail!(
                    "{} is still {} after {ROUNDS}s",
                    scope.label(&shown.unit),
                    shown.active
                );
            }
            return Ok(());
        }
        (units.pause)(EVERY);
    }
    unreachable!("the last round returns")
}

pub fn problems(fleet: &Fleet) -> Result<Vec<String>> {
    let state = State::load()?;
    Ok(fleet
        .system
        .releases
        .iter()
        .filter(|(name, release)| state.holds(name, release))
        .map(|(name, release)| {
            format!(
                "{name}: {} failed to start, so its binaries went back",
                release.version
            )
        })
        .collect())
}

pub fn forget_outdated(fleet: &Fleet) -> Result<()> {
    let mut state = State::load()?;
    state.keep_current(&fleet.system.releases);
    state.save()
}

#[cfg(test)]
#[path = "../../tests/release/apply.rs"]
mod tests;
