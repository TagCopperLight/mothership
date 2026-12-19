use super::{Fleet, Manifest, SYSTEM_TOML, homes::Reader, layer_dir, read_toml, type_dir, types};
use crate::{release::Release, secrets::AGE, services};
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    fmt, fs,
    path::{Path, PathBuf},
};

pub const DIR: &str = "credentials";

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Host {
    GitHub,
    Ghcr,
}

impl Host {
    pub const ALL: [Host; 2] = [Host::GitHub, Host::Ghcr];

    pub fn name(self) -> &'static str {
        match self {
            Host::GitHub => "github.com",
            Host::Ghcr => "ghcr.io",
        }
    }

    pub fn parse(text: &str) -> Result<Host> {
        match Host::ALL.into_iter().find(|host| host.name() == text) {
            Some(host) => Ok(host),
            None => bail!("mothership keeps credentials for github.com and ghcr.io, not {text}"),
        }
    }

    pub fn of_image(image: &str) -> Option<Host> {
        image
            .split_once('/')
            .and_then(|(registry, _)| (registry == Host::Ghcr.name()).then_some(Host::Ghcr))
    }
}

impl fmt::Display for Host {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(self.name())
    }
}

pub fn path(fleet_dir: &Path, host: Host) -> PathBuf {
    fleet_dir.join(DIR).join(format!("{host}{AGE}"))
}

pub fn host_of(fleet_dir: &Path, source: &Path) -> Option<Host> {
    Host::ALL
        .into_iter()
        .find(|&host| path(fleet_dir, host) == source)
}

#[derive(Deserialize)]
struct Sources {
    #[serde(default)]
    include: Vec<String>,
    #[serde(default)]
    releases: BTreeMap<String, Release>,
}

#[derive(Deserialize)]
struct PrivateService {
    #[serde(default)]
    images: BTreeMap<String, PrivateImage>,
}

#[derive(Deserialize)]
struct PrivateImage {
    #[serde(default)]
    private: bool,
}

fn private_releases(sources: &Sources) -> bool {
    sources.releases.values().any(|release| release.private)
}

fn uses(fleet_dir: &Path, type_name: &str, host: Host) -> Result<bool> {
    let dir = type_dir(fleet_dir, type_name);
    match host {
        Host::GitHub => {
            let sources = read_toml::<Sources>(&dir.join(SYSTEM_TOML))?;
            if private_releases(&sources) {
                return Ok(true);
            }
            for layer in sources.include {
                let layer_sources =
                    read_toml::<Sources>(&layer_dir(fleet_dir, &layer).join(SYSTEM_TOML))?;
                if private_releases(&layer_sources) {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        Host::Ghcr => {
            let services_dir = dir.join(services::SERVICES);
            for folder in crate::util::walk::children(&services_dir)? {
                let path = folder.join(services::SERVICE_TOML);
                if !path.is_file() {
                    continue;
                }
                let parsed: PrivateService = read_toml(&path)?;
                if parsed.images.values().any(|image| image.private) {
                    return Ok(true);
                }
            }
            Ok(false)
        }
    }
}

pub fn types_using(fleet_dir: &Path, host: Host) -> Result<Vec<String>> {
    let mut using = Vec::new();
    for type_name in types(fleet_dir)? {
        if uses(fleet_dir, &type_name, host)? {
            using.push(type_name);
        }
    }
    Ok(using)
}

pub fn readers(fleet_dir: &Path, host: Host) -> Result<Vec<Reader>> {
    let mut readers: Vec<Reader> = types_using(fleet_dir, host)?
        .into_iter()
        .map(Reader::Root)
        .collect();
    readers.extend(
        Manifest::read(fleet_dir)?
            .probe_host()
            .map(|name| Reader::Machine(name.to_owned())),
    );
    Ok(readers)
}

pub fn open(fleet: &Fleet, host: Host) -> Result<String> {
    let path = path(&fleet.dir, host);
    let shown = path.strip_prefix(&fleet.dir).unwrap_or(&path).display();
    if fs::symlink_metadata(&path).is_err() {
        bail!("the fleet has no {shown}: `sudo mothership credential {host}` sets it");
    }
    let bytes = fleet.root_keys().decrypt(&path).with_context(|| {
        format!(
            "this machine can't open {shown} yet: `sudo mothership credential {host}` on a machine \
             that opens it encrypts it for this one"
        )
    })?;
    let token = String::from_utf8(bytes).with_context(|| format!("{shown} isn't text"))?;
    Ok(token.trim().to_owned())
}

pub fn for_probe(fleet: &Fleet, host: Host) -> Result<Option<String>> {
    if types_using(&fleet.dir, host)?.is_empty() {
        return Ok(None);
    }
    open(fleet, host).map(Some)
}

#[cfg(test)]
#[path = "../../tests/fleet/credentials.rs"]
mod tests;
