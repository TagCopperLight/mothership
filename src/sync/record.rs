use crate::{
    fleet::{Fleet, Tools},
    home::dconf,
    package::Db,
    release::apply::Change as Binary,
    sync::revert::{Etc, Machine, Revert, Unit, User},
    util::file,
    util::hash,
    util::walk,
};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fs,
    path::{Path, PathBuf},
};

const PATH: &str = "/var/lib/mothership/applied.json";

#[derive(Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Record {
    packages: BTreeSet<String>,
    services: BTreeSet<String>,
    etc: BTreeMap<PathBuf, String>,
    binaries: BTreeMap<PathBuf, String>,
    users: BTreeMap<String, UserRecord>,
}

#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(default, deny_unknown_fields)]
struct UserRecord {
    groups: BTreeSet<String>,
    shell: Option<String>,
    linger: bool,
    user_services: BTreeSet<String>,
    tools: Tools,
    installers: BTreeSet<String>,
    dconf: dconf::Entries,
}

#[derive(Default)]
pub struct Skipped<'a> {
    pub users: Vec<(usize, &'a User)>,
    pub units: Vec<&'a str>,
}

impl Record {
    pub fn load() -> Result<Self> {
        file::read_json(Path::new(PATH))
    }

    pub fn recorded() -> bool {
        Path::new(PATH).exists()
    }

    pub fn save(&self) -> Result<()> {
        file::write_json(Path::new(PATH), self)
    }

    pub fn fleet_changed(&self, revert: &Revert, user: Option<&str>, db: &Db) -> Result<bool> {
        let change = match revert {
            Revert::Machine(change) => return self.machine_changed(change, db),
            Revert::User(change) => change,
        };
        let empty = UserRecord::default();
        let mine = user.and_then(|u| self.users.get(u)).unwrap_or(&empty);
        Ok(match change {
            User::InitChezmoi => true,
            User::Linger(linger) => mine.linger != *linger,
            User::Unit(Unit::Enable(unit)) => !mine.user_services.contains(unit),
            User::Unit(Unit::Disable(unit)) => mine.user_services.contains(unit),
            User::InstallTool { manager, tool } | User::ReinstallTool { manager, tool } => {
                mine.tools.find(*manager, tool.name()) != Some(tool)
            }
            User::UninstallTool { manager, name } => mine.tools.find(*manager, name).is_some(),
            User::RunInstaller(name) => !mine.installers.contains(name),
            User::Join(group) => !mine.groups.contains(group),
            User::Leave(group) => mine.groups.contains(group),
            User::Shell(shell) => mine.shell.as_ref() != Some(shell),
            User::ApplyFile { edited, .. } => !edited,
            User::WriteDconf { key, actual, .. } => mine.dconf.get(key) == actual.as_ref(),
            User::ResetDconf { key, actual } => mine.dconf.get(key) == Some(actual),
        })
    }

    fn machine_changed(&self, change: &Machine, db: &Db) -> Result<bool> {
        Ok(match change {
            Machine::Install(name) => !self.packages.contains(name),
            Machine::Uninstall(name) => self.packages.contains(name),
            Machine::CreateUser { .. } => true,
            Machine::Container(_) | Machine::Applying(_) => false,
            Machine::Unit(Unit::Enable(unit)) => !self.services.contains(unit),
            Machine::Unit(Unit::Disable(unit)) => self.services.contains(unit),
            Machine::Etc(Etc::Write(path)) => match hash(path)? {
                None => !self.etc.contains_key(path),
                Some(actual) => match self.etc.get(path) {
                    Some(written) => *written == actual,
                    None => shipped(db, path) == Some(&actual),
                },
            },
            Machine::Etc(Etc::Restore { path, .. }) => self.unchanged(path)?,
            Machine::Etc(Etc::Delete(path)) if path.is_dir() => {
                if !self.etc.keys().any(|written| written.starts_with(path)) {
                    false
                } else {
                    let mut all_unchanged = true;
                    for file in walk::files(path)? {
                        if !self.unchanged(&path.join(file))? {
                            all_unchanged = false;
                            break;
                        }
                    }
                    all_unchanged
                }
            }
            Machine::Etc(Etc::Delete(path)) => self.unchanged(path)?,
            Machine::Binary(Binary::Write(path)) => match hash::sha256_file(path)? {
                None => !self.binaries.contains_key(path),
                Some(actual) => self.binaries.get(path) == Some(&actual),
            },
            Machine::Binary(Binary::Delete(path)) => hash::sha256_file(path)?
                .is_some_and(|actual| self.binaries.get(path) == Some(&actual)),
        })
    }

    pub fn reverted(&mut self, user: Option<&str>, revert: &Revert) -> Result<()> {
        if let Revert::User(change) = revert {
            if let Some(user) = user {
                match change {
                    User::WriteDconf { key, value, .. } => {
                        self.users
                            .entry(user.to_owned())
                            .or_default()
                            .dconf
                            .insert(key.clone(), value.clone());
                    }
                    User::ResetDconf { key, .. } => {
                        if let Some(mine) = self.users.get_mut(user) {
                            mine.dconf.remove(key);
                        }
                    }
                    _ => {}
                }
            }
            return Ok(());
        }
        if let Revert::Machine(Machine::Binary(change)) = revert {
            match change {
                Binary::Write(path) => {
                    let actual =
                        hash::sha256_file(path)?.context("the fleet's binary was just written")?;
                    self.binaries.insert(path.clone(), actual);
                }
                Binary::Delete(path) => drop(self.binaries.remove(path)),
            }
            return Ok(());
        }
        let Revert::Machine(Machine::Etc(change)) = revert else {
            return Ok(());
        };
        match change {
            Etc::Write(path) => {
                let actual = hash(path)?.context("the fleet's file was just written")?;
                self.etc.insert(path.clone(), actual);
            }
            Etc::Restore { path, .. } | Etc::Delete(path) => {
                self.etc.retain(|written, _| !written.starts_with(path))
            }
        }
        Ok(())
    }

    fn unchanged(&self, path: &Path) -> Result<bool> {
        Ok(self.etc.contains_key(path) && hash(path)?.as_ref() == self.etc.get(path))
    }

    #[cfg(test)]
    pub fn after(
        fleet: &Fleet,
        before: &Record,
        etc_root: &Path,
        skipped: &Skipped,
    ) -> Result<Record> {
        let all_members: HashSet<usize> = (0..fleet.members.len()).collect();
        Record::after_with(
            fleet,
            before,
            etc_root,
            skipped,
            true,
            &HashSet::new(),
            &all_members,
            &HashSet::new(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn after_with(
        fleet: &Fleet,
        before: &Record,
        etc_root: &Path,
        skipped: &Skipped,
        mutated_binaries: bool,
        scanned_binary_issues: &HashSet<String>,
        mutated_dconf: &HashSet<usize>,
        scanned_dconf_issues: &HashSet<usize>,
    ) -> Result<Record> {
        let mut etc = BTreeMap::new();
        for rel in &fleet.etc {
            let path = etc_root.join(rel);
            let wanted = wanted(fleet, rel)?;
            let entry = if hash(&path)? == wanted {
                wanted
            } else {
                before.etc.get(&path).cloned()
            };
            if let Some(entry) = entry {
                etc.insert(path, entry);
            }
        }
        let mut binaries = BTreeMap::new();
        for (release_name, release) in &fleet.system.releases {
            let rolled_back = scanned_binary_issues.contains(&format!("release {release_name}"));
            for (name, binary) in &release.binaries {
                let wanted = binary
                    .here()
                    .with_context(|| format!("releases.{release_name}.binaries.{name}"))?;
                let path = crate::release::path(name);
                let subject = path.display().to_string();
                let entry = if !mutated_binaries
                    && !rolled_back
                    && !scanned_binary_issues.contains(&subject)
                {
                    Some(wanted.sha256.clone())
                } else {
                    match hash::sha256_file(&path)? {
                        Some(actual) if actual == wanted.sha256 => Some(actual),
                        _ => before.binaries.get(&path).cloned(),
                    }
                };
                binaries.extend(entry.map(|entry| (path, entry)));
            }
        }
        let empty = UserRecord::default();
        let missing = fleet.missing().filter_map(|profile| {
            let old = before.users.get(&profile.name)?;
            Some((profile.name.clone(), old.clone()))
        });
        let mut users = BTreeMap::new();
        for (i, member) in fleet.members.iter().enumerate() {
            let config = &member.config;
            let old = before.users.get(&member.name).unwrap_or(&empty);
            let dconf = if member.dconf.is_empty() {
                dconf::Entries::new()
            } else if !mutated_dconf.contains(&i) && !scanned_dconf_issues.contains(&i) {
                member.dconf.clone()
            } else {
                let actual_dconf = dconf::dump(member.user())?;
                let mut dconf = dconf::Entries::new();
                for (key, wanted_val) in &member.dconf {
                    let entry = if actual_dconf.get(key) == Some(wanted_val) {
                        Some(wanted_val.clone())
                    } else {
                        old.dconf.get(key).cloned()
                    };
                    if let Some(entry) = entry {
                        dconf.insert(key.clone(), entry);
                    }
                }
                dconf
            };
            let mut record = UserRecord {
                groups: config.groups.iter().cloned().collect(),
                shell: config.shell.clone(),
                linger: config.linger,
                user_services: config.user_services.iter().cloned().collect(),
                tools: config.tools.clone(),
                installers: config.installers.iter().map(|i| i.name.clone()).collect(),
                dconf,
            };
            for (_, change) in skipped.users.iter().filter(|(owner, _)| *owner == i) {
                match change {
                    User::Linger(_) => record.linger = old.linger,
                    User::Unit(Unit::Enable(unit) | Unit::Disable(unit)) => {
                        if old.user_services.contains(unit) {
                            record.user_services.insert(unit.clone());
                        } else {
                            record.user_services.remove(unit);
                        }
                    }
                    User::WriteDconf { key, .. } | User::ResetDconf { key, .. } => {
                        match old.dconf.get(key) {
                            Some(value) => {
                                record.dconf.insert(key.clone(), value.clone());
                            }
                            None => {
                                record.dconf.remove(key);
                            }
                        }
                    }
                    _ => unreachable!("only service changes are skipped"),
                }
            }
            users.insert(member.name.clone(), record);
        }
        users.extend(missing);
        let mut services: BTreeSet<String> = fleet.system.services.iter().cloned().collect();
        for unit in &skipped.units {
            if before.services.contains(*unit) {
                services.insert((*unit).to_owned());
            } else {
                services.remove(*unit);
            }
        }
        Ok(Record {
            packages: fleet.packages(),
            services,
            etc,
            binaries,
            users,
        })
    }
}

fn wanted(fleet: &Fleet, rel: &Path) -> Result<Option<String>> {
    if fleet.secret_etc.contains(rel) && !fleet.etc_open() {
        return Ok(None);
    }
    if fleet.secret_etc.contains(rel) || fleet.template_etc.contains(rel) {
        return Ok(Some(hash::md5(&fleet.etc_contents(rel)?)));
    }
    hash(&fleet.etc_source(rel))
}

fn hash(path: &Path) -> Result<Option<String>> {
    let meta = file::if_found(fs::symlink_metadata(path))
        .with_context(|| format!("reading {}", path.display()))?;
    match meta {
        Some(meta) if meta.is_symlink() => {
            let bytes = fs::read_link(path)?.into_os_string().into_encoded_bytes();
            Ok(Some(hash::md5(&bytes)))
        }
        Some(_) => hash::md5_file(path).with_context(|| format!("reading {}", path.display())),
        None => Ok(None),
    }
}

fn shipped<'a>(db: &'a Db, path: &Path) -> Option<&'a String> {
    db.packages
        .iter()
        .flat_map(|package| &package.backups)
        .find(|backup| backup.path == path)
        .map(|backup| &backup.md5)
}

#[cfg(test)]
#[path = "../../tests/sync/record.rs"]
mod tests;
