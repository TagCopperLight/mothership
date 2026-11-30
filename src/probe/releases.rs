use super::{
    plan::{self, Found, Round},
    state::State,
};
use crate::{
    fleet::{SYSTEM_TOML, TYPES, git::Git},
    release::{self, Get, Release, SUMS},
    services::version::Version,
};
use anyhow::{Context, Result};
use serde::Deserialize;
use std::collections::BTreeMap;

const API: &str = "https://api.github.com/repos";

pub struct Watched {
    pub type_name: String,
    pub name: String,
    pub release: Release,
    pub mine: bool,
}

impl Watched {
    pub fn key(&self) -> String {
        format!("release {}/{}", self.type_name, self.name)
    }

    pub fn path(&self) -> String {
        format!("{TYPES}/{}/{SYSTEM_TOML}", self.type_name)
    }
}

#[derive(Debug, PartialEq)]
pub struct Update {
    pub type_name: String,
    pub name: String,
    pub from: String,
    pub to: String,
    pub sha256: BTreeMap<String, String>,
}

pub fn watched(git: &Git, commit: &str, owner: Option<&str>) -> Result<Vec<Watched>> {
    let mut watched = Vec::new();
    for path in git.files(commit, TYPES)? {
        if !release::is_system_toml(&path) {
            continue;
        }
        let type_name = path
            .iter()
            .nth(1)
            .and_then(|part| part.to_str())
            .context("a type's name is UTF-8")?;
        let path = path.to_str().context("a type's path is UTF-8")?;
        let text = git.blob(commit, path)?.context("ls-tree listed it")?;
        let releases = release::parse(&text).with_context(|| format!("parsing {path}"))?;
        for (name, release) in releases {
            let mine = owner.is_some_and(|owner| {
                release
                    .repo
                    .split_once('/')
                    .is_some_and(|(theirs, _)| theirs.eq_ignore_ascii_case(owner))
            });
            watched.push(Watched {
                type_name: type_name.to_owned(),
                name,
                release,
                mine,
            });
        }
    }
    Ok(watched)
}

pub fn plan(
    watched: &[Watched],
    get: Get,
    state: &mut State,
    now: u64,
    round: Round,
) -> Found<Update> {
    let mut found = Found {
        updates: Vec::new(),
        failures: Vec::new(),
    };
    for item in watched.iter().filter(|item| round.covers(item.mine)) {
        if let Err(e) = watch(item, get, state, now, &mut found) {
            found
                .failures
                .push(format!("{} in {}: {e:#}", item.release.repo, item.path()));
        }
    }
    found
}

#[derive(Deserialize)]
struct Listed {
    tag_name: String,
    draft: bool,
    prerelease: bool,
}

fn versions(get: Get, repo: &str) -> Result<Vec<String>> {
    let body = get(&format!("{API}/{repo}/releases?per_page=100"))?;
    let listed: Vec<Listed> =
        serde_json::from_slice(&body).with_context(|| format!("reading {repo}'s releases"))?;
    Ok(listed
        .into_iter()
        .filter(|listed| !listed.draft && !listed.prerelease)
        .filter_map(|listed| listed.tag_name.strip_prefix('v').map(str::to_owned))
        .collect())
}

fn watch(
    item: &Watched,
    get: Get,
    state: &mut State,
    now: u64,
    found: &mut Found<Update>,
) -> Result<()> {
    let release = &item.release;
    let current = Version::parse(&release.version)?;
    let (newer, major) = plan::candidates(&current, versions(get, &release.repo)?);
    plan::note_major(
        state,
        item.key(),
        major.map(|version| {
            format!(
                "{} {version} is out, and {} follows {}: move it by hand",
                release.repo,
                item.path(),
                current.major()
            )
        }),
    );
    for version in newer {
        let sums = release::sums(&String::from_utf8(get(&release::url(
            &release.repo,
            &version,
            SUMS,
        ))?)?)?;
        let sha256 = match hashes(release, &sums) {
            Ok(sha256) => sha256,
            Err(e) => {
                found
                    .failures
                    .push(format!("{} {version}: {e:#}", release.repo));
                continue;
            }
        };
        let digest = sha256.values().cloned().collect::<Vec<_>>().join(" ");
        let ripe = plan::ripe(
            state,
            format!("{}@{version}", release.repo),
            &digest,
            now,
            item.mine,
        );
        if version == release.version
            && sha256
                .iter()
                .all(|(name, hash)| release.binaries[name].sha256 == *hash)
        {
            break;
        }
        if ripe {
            found.updates.push(Update {
                type_name: item.type_name.clone(),
                name: item.name.clone(),
                from: release.version.clone(),
                to: version,
                sha256,
            });
            break;
        }
    }
    Ok(())
}

fn hashes(release: &Release, sums: &BTreeMap<String, String>) -> Result<BTreeMap<String, String>> {
    release
        .binaries
        .iter()
        .map(|(name, binary)| {
            let sha256 = sums
                .get(&binary.asset)
                .with_context(|| format!("its {SUMS} doesn't list {}", binary.asset))?;
            Ok((name.clone(), sha256.clone()))
        })
        .collect()
}

pub fn write(doc: &mut toml_edit::DocumentMut, update: &Update) {
    let release = &mut doc["releases"][&update.name];
    release["version"] = toml_edit::value(update.to.as_str());
    for (binary, sha256) in &update.sha256 {
        release["binaries"][binary]["sha256"] = toml_edit::value(sha256.as_str());
    }
}

#[cfg(test)]
#[path = "../../tests/probe/releases.rs"]
mod tests;
