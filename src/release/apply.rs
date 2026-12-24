use super::{File, Release, owner, state::State};
use crate::{
    fleet::{
        Fleet, Member,
        credentials::{self, Host},
    },
    system::systemd::{self, Shown},
    util::file,
    util::log::{self, Level},
    util::style,
};
use anyhow::{Context, Result, bail};
use std::{
    cell::OnceCell,
    collections::{BTreeMap, BTreeSet},
    fs,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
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

pub struct Ran {
    pub restarted: Vec<String>,
    pub said: Vec<String>,
    pub failed: Vec<String>,
}

pub fn run(fleet: &Fleet, changes: &[&Change]) -> Result<Ran> {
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
    let cached_token: OnceCell<String> = OnceCell::new();
    let token = || -> Result<String> {
        if let Some(t) = cached_token.get() {
            return Ok(t.clone());
        }
        let opened = credentials::open(fleet, Host::GitHub)?;
        let _ = cached_token.set(opened.clone());
        Ok(opened)
    };
    let download = |release: &Release, file: &File, dest: &Path| {
        super::download_to(
            &crate::util::http::download_to,
            &crate::util::http::download_with,
            &token,
            release,
            file,
            dest,
        )
    };
    let swapped = swap_to_disk(releases, &services, changes, &download, &units, &mut state)?;
    let mut ran = Ran {
        restarted: swapped.restarted,
        said: Vec::new(),
        failed: Vec::new(),
    };
    for name in swapped.releases {
        let version = &releases[name].version;
        let failure = swapped.failure.as_deref();
        let (level, text) = said(state.version(name), version, failure);
        if failure.is_none() {
            state.installed(name, version);
        }
        log::journal(level, &format!("programs/{name}"), &text);
        ran.said.push(format!("{name}: {}", style::lower(&text)));
        if failure.is_some() {
            ran.failed.push(name.to_owned());
        }
    }
    state.save()?;
    if !ran.restarted.is_empty() {
        ran.said
            .push(format!("restarted {}", style::list(&ran.restarted)));
    }
    Ok(ran)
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

#[cfg(test)]
pub fn swap<'a>(
    releases: &'a BTreeMap<String, Release>,
    services: &[(Scope, &[String])],
    changes: &[&Change],
    download: &dyn Fn(&Release, &File) -> Result<Vec<u8>>,
    units: &Units,
    state: &mut State,
) -> Result<Swapped<'a>> {
    let to_disk = |release: &Release, file: &File, dest: &Path| {
        let bytes = download(release, file)?;
        fs::write(dest, bytes).with_context(|| format!("writing {}", dest.display()))
    };
    swap_to_disk(releases, services, changes, &to_disk, units, state)
}

pub fn swap_to_disk<'a>(
    releases: &'a BTreeMap<String, Release>,
    services: &[(Scope, &[String])],
    changes: &[&Change],
    download: &dyn Fn(&Release, &File, &Path) -> Result<()>,
    units: &Units,
    state: &mut State,
) -> Result<Swapped<'a>> {
    let stage = tempfile::TempDir::new()?;
    let mut planned: Vec<(&Path, Option<PathBuf>, Option<PathBuf>)> = Vec::new();
    let mut touched = BTreeSet::new();
    for (idx, change) in changes.iter().enumerate() {
        let path = change.path();
        let staged_new = match change {
            Change::Write(_) => {
                let (name, release, binary) = owner(releases, path).with_context(|| {
                    format!("no release of the fleet installs {}", path.display())
                })?;
                let file = binary
                    .here()
                    .with_context(|| format!("releases.{name}.binaries.{}", path.display()))?;
                touched.insert(name);
                let dest = stage.path().join(format!("new-{idx}"));
                fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(&dest)?;
                download(release, file, &dest)?;
                Some(dest)
            }
            Change::Delete(_) => None,
        };
        let backup = if path.is_file() {
            let dest = stage.path().join(format!("old-{idx}"));
            fs::copy(path, &dest).with_context(|| format!("backing up {}", path.display()))?;
            Some(dest)
        } else {
            None
        };
        planned.push((path, staged_new, backup));
    }
    for (path, staged_new, _) in &planned {
        put_file(path, staged_new.as_deref())?;
    }
    let paths: Vec<&Path> = planned
        .iter()
        .filter(|(_, staged_new, _)| staged_new.is_some())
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
        swapped.restarted = labels;
        watch(units, &running)
    });
    let Err(why) = outcome else {
        return Ok(swapped);
    };
    for (path, _, backup) in &planned {
        put_file(path, backup.as_deref())?;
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

fn put_file(path: &Path, src: Option<&Path>) -> Result<()> {
    match src {
        Some(src) => {
            let dir = path.parent().context("no parent folder")?;
            fs::create_dir_all(dir)?;
            let mut temp = tempfile::Builder::new()
                .prefix(".mothership.")
                .tempfile_in(dir)?;
            let mut reader = fs::File::open(src)?;
            std::io::copy(&mut reader, &mut temp)?;
            temp.as_file()
                .set_permissions(fs::Permissions::from_mode(MODE))?;
            temp.as_file().sync_all()?;
            temp.persist(path)?;
            Ok(())
        }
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
