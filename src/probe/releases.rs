use super::{
    plan::{self, Found, Round},
    state::State,
};
use crate::{
    fleet::{LAYERS, SYSTEM_TOML, TYPES, git::Git},
    release::{self, Asset, Binary, File, GITHUB_API, Get, Release},
    services::version::Version,
};
use anyhow::{Context, Result};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet, HashMap};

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
pub enum Hashes {
    Single(String),
    PerArch(BTreeMap<String, String>),
}

impl Hashes {
    fn digest_parts(&self) -> Vec<&str> {
        match self {
            Self::Single(sha256) => vec![sha256.as_str()],
            Self::PerArch(arches) => arches.values().map(String::as_str).collect(),
        }
    }

    fn matches(&self, binary: &Binary) -> bool {
        match (self, binary) {
            (Self::Single(hash), Binary::Single(file)) => file.sha256 == *hash,
            (Self::PerArch(hashes), Binary::PerArch(arches)) => {
                hashes.len() == arches.len()
                    && hashes
                        .iter()
                        .all(|(arch, hash)| arches.get(arch).is_some_and(|f| f.sha256 == *hash))
            }
            _ => false,
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct Update {
    pub folder: String,
    pub name: String,
    pub from: String,
    pub to: String,
    pub sha256: BTreeMap<String, Hashes>,
}

pub fn watched(git: &Git, commit: &str, owner: Option<&str>) -> Result<Vec<Watched>> {
    let mut entries = Vec::new();
    let mut specs = Vec::new();
    for path in [git.files(commit, TYPES)?, git.files(commit, LAYERS)?].concat() {
        if !release::is_system_toml(&path) {
            continue;
        }
        let path_str = path.to_str().context("a system.toml's path is UTF-8")?;
        let folder = path_str
            .strip_suffix(&format!("/{SYSTEM_TOML}"))
            .expect("is_system_toml")
            .to_owned();
        specs.push(format!("{commit}:{path_str}"));
        entries.push((folder, path_str.to_owned()));
    }
    let blobs = git.objects_batch(&specs)?;
    let mut watched = Vec::new();
    for ((folder, path), blob) in entries.into_iter().zip(blobs) {
        let bytes = blob.context("ls-tree listed it")?;
        let text = String::from_utf8(bytes)?;
        let releases = release::parse(&text).with_context(|| format!("parsing {path}"))?;
        for (name, release) in releases {
            let mine = owner.is_some_and(|owner| {
                release
                    .repo
                    .split_once('/')
                    .is_some_and(|(theirs, _)| theirs.eq_ignore_ascii_case(owner))
            });
            watched.push(Watched {
                folder: folder.clone(),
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
    let mut found = Found::default();
    let active: Vec<&Watched> = watched
        .iter()
        .filter(|item| round.covers(item.mine))
        .collect();
    if active.is_empty() {
        return found;
    }
    let repos: Vec<&str> = active
        .iter()
        .map(|item| item.release.repo.as_str())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    type VersionMap = BTreeMap<String, Vec<Asset>>;
    let fetched: Vec<(&str, Result<VersionMap>)> =
        crate::util::parallel::map(&repos, |repo| Ok((*repo, versions(get, repo))))
            .expect("infallible wrapper");
    let mut by_repo: HashMap<&str, Result<VersionMap, String>> = HashMap::new();
    for (repo, res) in fetched {
        by_repo.insert(repo, res.map_err(|e| format!("{e:#}")));
    }
    for item in active {
        let res = match &by_repo[item.release.repo.as_str()] {
            Ok(vers) => watch(item, vers, state, now, &mut found),
            Err(msg) => Err(anyhow::anyhow!("{msg}")),
        };
        if let Err(e) = res {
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

fn versions(get: Get, repo: &str) -> Result<BTreeMap<String, Vec<Asset>>> {
    let body = get(&format!("{GITHUB_API}/repos/{repo}/releases?per_page=100"))?;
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
    versions: &BTreeMap<String, Vec<Asset>>,
    state: &mut State,
    now: u64,
    found: &mut Found<Update>,
) -> Result<()> {
    let release = &item.release;
    let current = Version::parse(&release.version)?;
    let (newer, major) = plan::candidates(&current, versions.keys().cloned().collect());
    plan::note_major(
        state,
        found,
        item.key(),
        current.major(),
        major,
        |version| {
            format!(
                "{} {version} is out, and {} follows {}: move it by hand",
                release.repo,
                item.path(),
                current.major()
            )
        },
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
        let digest = sha256
            .values()
            .flat_map(Hashes::digest_parts)
            .collect::<Vec<_>>()
            .join(" ");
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
                .all(|(name, hash)| hash.matches(&release.binaries[name]))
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

fn asset_sha256(file: &File, assets: &[Asset]) -> Result<String> {
    let asset = assets
        .iter()
        .find(|asset| asset.name == file.asset)
        .with_context(|| format!("it has no asset {}", file.asset))?;
    let sha256 = asset
        .digest
        .as_deref()
        .and_then(|digest| digest.strip_prefix("sha256:"))
        .with_context(|| format!("GitHub lists no sha256 for {}", file.asset))?;
    release::check_sha256(sha256)?;
    Ok(sha256.to_owned())
}

fn hashes(release: &Release, assets: &[Asset]) -> Result<BTreeMap<String, Hashes>> {
    release
        .binaries
        .iter()
        .map(|(name, binary)| {
            let entry = match binary {
                Binary::Single(file) => Hashes::Single(asset_sha256(file, assets)?),
                Binary::PerArch(arches) => Hashes::PerArch(
                    arches
                        .iter()
                        .map(|(arch, file)| Ok((arch.clone(), asset_sha256(file, assets)?)))
                        .collect::<Result<_>>()?,
                ),
            };
            Ok((name.clone(), entry))
        })
        .collect()
}

pub fn write(doc: &mut toml_edit::DocumentMut, update: &Update) {
    let release = &mut doc["releases"][&update.name];
    release["version"] = toml_edit::value(update.to.as_str());
    for (binary, entry) in &update.sha256 {
        match entry {
            Hashes::Single(sha256) => {
                release["binaries"][binary]["sha256"] = toml_edit::value(sha256.as_str());
            }
            Hashes::PerArch(arches) => {
                for (arch, sha256) in arches {
                    release["binaries"][binary][arch]["sha256"] = toml_edit::value(sha256.as_str());
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "../../tests/probe/releases.rs"]
mod tests;
