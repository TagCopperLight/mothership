pub mod apply;
pub mod state;

use crate::{
    fleet::{self, LAYERS, SYSTEM_TOML, TYPES},
    services::version::{self, Version},
    trust::update,
    util::hash,
};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

pub const BIN: &str = "/usr/local/bin";
pub const GITHUB_API: &str = "https://api.github.com";
pub const JSON: &str = "application/vnd.github+json";
const BYTES: &str = "application/octet-stream";
const DOWNLOADS: &str = "https://github.com";

pub type Get<'a> = &'a (dyn Fn(&str) -> Result<Vec<u8>> + Sync);
pub type Download<'a> = &'a dyn Fn(&str, &[String]) -> Result<Vec<u8>>;
pub type DownloadTo<'a> = &'a dyn Fn(&str, &[String], &Path) -> Result<()>;

#[derive(Deserialize)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub digest: Option<String>,
}

#[derive(Deserialize)]
struct Tagged {
    assets: Vec<Asset>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
#[serde(deny_unknown_fields)]
pub struct Release {
    pub repo: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub private: bool,
    pub binaries: BTreeMap<String, Binary>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
#[serde(untagged)]
pub enum Binary {
    Single(File),
    PerArch(BTreeMap<String, File>),
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
#[serde(deny_unknown_fields)]
pub struct File {
    pub asset: String,
    pub sha256: String,
}

impl Binary {
    #[cfg(test)]
    pub fn single(asset: impl Into<String>, sha256: impl Into<String>) -> Self {
        Self::Single(File {
            asset: asset.into(),
            sha256: sha256.into(),
        })
    }

    pub fn for_arch(&self, arch: &str) -> Result<&File> {
        match self {
            Self::Single(file) => Ok(file),
            Self::PerArch(arches) => arches
                .get(arch)
                .with_context(|| format!("it names no binary for {arch}")),
        }
    }

    pub fn here(&self) -> Result<&File> {
        self.for_arch(std::env::consts::ARCH)
    }

    fn check(&self) -> Result<()> {
        match self {
            Self::Single(file) => file.check(),
            Self::PerArch(arches) => {
                if arches.is_empty() {
                    bail!("it names no architecture");
                }
                for (arch, file) in arches {
                    fleet::check_name(arch)?;
                    file.check().with_context(|| arch.clone())?;
                }
                Ok(())
            }
        }
    }
}

impl File {
    fn check(&self) -> Result<()> {
        fleet::check_name(&self.asset)?;
        check_sha256(&self.sha256)
    }
}

impl Release {
    pub fn url(&self, asset: &str) -> String {
        url(&self.repo, &self.version, asset)
    }

    fn check(&self, name: &str) -> Result<()> {
        fleet::check_name(name)?;
        check_repo(&self.repo)?;
        Version::parse(&self.version)?;
        if self.binaries.is_empty() {
            bail!("it names no binary");
        }
        for (binary, entry) in &self.binaries {
            fleet::check_name(binary)?;
            if path(binary) == Path::new(update::BINARY) {
                bail!("mothership updates itself from mothership.toml");
            }
            entry
                .check()
                .with_context(|| format!("binaries.{binary}"))?;
        }
        Ok(())
    }
}

pub fn url(repo: &str, version: &str, asset: &str) -> String {
    format!("{DOWNLOADS}/{repo}/releases/download/v{version}/{asset}")
}

pub fn path(binary: &str) -> PathBuf {
    Path::new(BIN).join(binary)
}

pub fn check(releases: &BTreeMap<String, Release>) -> Result<()> {
    let mut owners = BTreeMap::new();
    for (name, release) in releases {
        release
            .check(name)
            .with_context(|| format!("[releases.{name}]"))?;
        for binary in release.binaries.keys() {
            if let Some(other) = owners.insert(binary, name) {
                bail!("[releases.{other}] and [releases.{name}] both install {binary}");
            }
        }
    }
    Ok(())
}

pub fn owner<'a>(
    releases: &'a BTreeMap<String, Release>,
    path: &Path,
) -> Option<(&'a str, &'a Release, &'a Binary)> {
    let name = path.file_name()?.to_str()?;
    releases.iter().find_map(|(release_name, release)| {
        release
            .binaries
            .get(name)
            .map(|binary| (release_name.as_str(), release, binary))
    })
}

fn check_repo(repo: &str) -> Result<()> {
    let part = |text: &str| {
        !text.is_empty()
            && text != "."
            && text != ".."
            && text
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    };
    match repo.split_once('/') {
        Some((owner, name)) if part(owner) && part(name) => Ok(()),
        _ => bail!("{repo} isn't a GitHub repo like owner/name"),
    }
}

pub fn check_sha256(text: &str) -> Result<()> {
    if text.len() != 64 || !text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        bail!("{text} isn't a sha256 hash");
    }
    Ok(())
}

pub fn fetch(get: Get, url: &str, sha256: &str) -> Result<Vec<u8>> {
    checked(get(url)?, url, sha256)
}

fn checked(bytes: Vec<u8>, url: &str, sha256: &str) -> Result<Vec<u8>> {
    if hash::sha256(&bytes) != sha256 {
        bail!("{url} doesn't have the hash the fleet names");
    }
    Ok(bytes)
}

pub fn github_headers(token: Option<&str>, accept: &str) -> Vec<String> {
    let mut headers = vec![
        format!("Accept: {accept}"),
        "X-GitHub-Api-Version: 2022-11-28".to_owned(),
        "User-Agent: mothership".to_owned(),
    ];
    headers.extend(token.map(|token| format!("Authorization: Bearer {token}")));
    headers
}

pub fn download_to(
    download_file: DownloadTo,
    get: Download,
    token: &dyn Fn() -> Result<String>,
    release: &Release,
    file: &File,
    dest: &Path,
) -> Result<()> {
    let url = release.url(&file.asset);
    if !release.private {
        download_file(&url, &[], dest)?;
    } else {
        let token = token()?;
        let (repo, version) = (&release.repo, &release.version);
        let tag = format!("{GITHUB_API}/repos/{repo}/releases/tags/v{version}");
        let tagged: Tagged =
            serde_json::from_slice(&get(&tag, &github_headers(Some(&token), JSON))?)
                .with_context(|| format!("reading {repo}'s release v{version}"))?;
        let asset = tagged
            .assets
            .into_iter()
            .find(|asset| asset.name == file.asset)
            .with_context(|| format!("{repo}'s release v{version} has no asset {}", file.asset))?;
        download_file(&asset.url, &github_headers(Some(&token), BYTES), dest)?;
    }
    let actual = hash::sha256_file(dest)?.with_context(|| format!("reading {}", dest.display()))?;
    if actual != file.sha256 {
        bail!("{url} doesn't have the hash the fleet names");
    }
    Ok(())
}

#[cfg(test)]
pub fn download(
    get: Download,
    token: &dyn Fn() -> Result<String>,
    release: &Release,
    file: &File,
) -> Result<Vec<u8>> {
    let url = release.url(&file.asset);
    if !release.private {
        return checked(get(&url, &[])?, &url, &file.sha256);
    }
    let token = token()?;
    let (repo, version) = (&release.repo, &release.version);
    let tag = format!("{GITHUB_API}/repos/{repo}/releases/tags/v{version}");
    let tagged: Tagged = serde_json::from_slice(&get(&tag, &github_headers(Some(&token), JSON))?)
        .with_context(|| format!("reading {repo}'s release v{version}"))?;
    let asset = tagged
        .assets
        .into_iter()
        .find(|asset| asset.name == file.asset)
        .with_context(|| format!("{repo}'s release v{version} has no asset {}", file.asset))?;
    let bytes = get(&asset.url, &github_headers(Some(&token), BYTES))?;
    checked(bytes, &url, &file.sha256)
}

pub fn is_system_toml(path: &Path) -> bool {
    let parts: Vec<_> = path.iter().collect();
    matches!(parts[..], [root, _, file] if (root == TYPES || root == LAYERS) && file == SYSTEM_TOML)
}

#[derive(Deserialize, Default)]
struct Releases {
    #[serde(default)]
    releases: BTreeMap<String, Release>,
}

pub fn parse(system_toml: &str) -> Result<BTreeMap<String, Release>> {
    Ok(toml::from_str::<Releases>(system_toml)?.releases)
}

pub fn versions_only(before: &str, after: &str) -> Result<()> {
    let (old, mut new): (toml::Table, toml::Table) =
        (toml::from_str(before)?, toml::from_str(after)?);
    let (old_releases, new_releases) = (parse(before)?, parse(after)?);
    if old_releases.keys().ne(new_releases.keys()) {
        bail!("it adds or removes a release");
    }
    for (name, was) in &old_releases {
        let now = &new_releases[name];
        if now == was {
            continue;
        }
        if now.version != was.version {
            version::check_update(&was.version, &now.version)
                .with_context(|| format!("releases.{name}"))?;
        }
        let table = new
            .get_mut("releases")
            .and_then(|r| r.get_mut(name.as_str()))
            .and_then(toml::Value::as_table_mut)
            .context("parsed above")?;
        table.insert("version".into(), was.version.clone().into());
        for (binary, was_binary) in &was.binaries {
            let entry = table
                .get_mut("binaries")
                .and_then(|b| b.get_mut(binary.as_str()))
                .and_then(toml::Value::as_table_mut)
                .with_context(|| format!("it removes releases.{name}.binaries.{binary}"))?;
            match was_binary {
                Binary::Single(file) => {
                    restore_sha256(entry, &file.sha256)
                        .with_context(|| format!("releases.{name}"))?;
                }
                Binary::PerArch(arches) => {
                    for (arch, file) in arches {
                        let arch_entry = entry
                            .get_mut(arch.as_str())
                            .and_then(toml::Value::as_table_mut)
                            .with_context(|| {
                                format!("it removes releases.{name}.binaries.{binary}.{arch}")
                            })?;
                        restore_sha256(arch_entry, &file.sha256)
                            .with_context(|| format!("releases.{name}"))?;
                    }
                }
            }
        }
    }
    if old != new {
        bail!("it changes system.toml beyond release versions and hashes");
    }
    Ok(())
}

fn restore_sha256(entry: &mut toml::Table, was: &str) -> Result<()> {
    if let Some(new) = entry.get("sha256").and_then(toml::Value::as_str) {
        check_sha256(new)?;
    }
    entry.insert("sha256".into(), was.to_owned().into());
    Ok(())
}

#[cfg(test)]
#[path = "../../tests/release/mod.rs"]
mod tests;
