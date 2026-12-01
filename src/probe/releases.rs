use super::{
    plan::{self, Found, Round},
    state::State,
};
use crate::{
    fleet::{LAYERS, SYSTEM_TOML, TYPES, git::Git},
    release::{self, Get, Release},
    services::version::Version,
};
use anyhow::{Context, Result};
use serde::Deserialize;
use std::collections::BTreeMap;

const API: &str = "https://api.github.com/repos";

pub struct Watched {
    pub folder: String,
    pub name: String,
    pub release: Release,
    pub mine: bool,
}

impl Watched {
    pub fn key(&self) -> String {
        key(&self.folder, &self.name)
    }

    pub fn path(&self) -> String {
        format!("{}/{SYSTEM_TOML}", self.folder)
    }
}

pub fn key(folder: &str, name: &str) -> String {
    format!("release {folder}/{name}")
}

#[derive(Debug, PartialEq)]
pub struct Update {
    pub folder: String,
    pub name: String,
    pub from: String,
    pub to: String,
    pub sha256: BTreeMap<String, String>,
}

pub fn watched(git: &Git, commit: &str, owner: Option<&str>) -> Result<Vec<Watched>> {
    let mut watched = Vec::new();
    for path in [git.files(commit, TYPES)?, git.files(commit, LAYERS)?].concat() {
        if !release::is_system_toml(&path) {
            continue;
        }
        let path = path.to_str().context("a system.toml's path is UTF-8")?;
        let folder = path
            .strip_suffix(&format!("/{SYSTEM_TOML}"))
            .expect("is_system_toml");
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
                folder: folder.to_owned(),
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
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    digest: Option<String>,
}

fn versions(get: Get, repo: &str) -> Result<BTreeMap<String, Vec<Asset>>> {
    let body = get(&format!("{API}/{repo}/releases?per_page=100"))?;
    let listed: Vec<Listed> =
        serde_json::from_slice(&body).with_context(|| format!("reading {repo}'s releases"))?;
    Ok(listed
        .into_iter()
        .filter(|listed| !listed.draft && !listed.prerelease)
        .filter_map(|listed| {
            let version = listed.tag_name.strip_prefix('v')?.to_owned();
            Some((version, listed.assets))
        })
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
    let versions = versions(get, &release.repo)?;
    let (newer, major) = plan::candidates(&current, versions.keys().cloned().collect());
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
        let sha256 = match hashes(release, &versions[&version]) {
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
                folder: item.folder.clone(),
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

fn hashes(release: &Release, assets: &[Asset]) -> Result<BTreeMap<String, String>> {
    release
        .binaries
        .iter()
        .map(|(name, binary)| {
            let asset = assets
                .iter()
                .find(|asset| asset.name == binary.asset)
                .with_context(|| format!("it has no asset {}", binary.asset))?;
            let sha256 = asset
                .digest
                .as_deref()
                .and_then(|digest| digest.strip_prefix("sha256:"))
                .with_context(|| format!("GitHub lists no sha256 for {}", binary.asset))?;
            release::check_sha256(sha256)?;
            Ok((name.clone(), sha256.to_owned()))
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
