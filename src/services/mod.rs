pub mod account;
mod apply;
mod check;
mod compose;
pub mod confirm;
pub mod deploy;
pub mod docker;
pub mod link;
mod owner;
mod port;
pub mod recipe;
pub mod registry;
pub mod scan;
pub mod start;
pub mod state;
pub mod version;

pub use apply::{Action, Mode, problems, run};
pub use check::Check;
pub use port::{Network, Port, Published};

use crate::{
    fleet::{
        Fleet,
        credentials::{self, Host},
    },
    secrets::Keys,
    system::host,
    util::walk,
};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

pub const SERVICES: &str = "services";
pub const SERVICE_TOML: &str = "service.toml";
pub const COMPOSE: &str = "compose.yaml";
pub const SECRETS: &str = "secrets";
const TEMPLATE: &str = ".tmpl";
pub const DATA: &str = "/srv";

#[derive(Deserialize, PartialEq, Debug)]
#[serde(deny_unknown_fields)]
pub struct ServiceToml {
    #[serde(default)]
    pub images: BTreeMap<String, Image>,
    #[serde(default)]
    pub snapshot: Vec<PathBuf>,
}

#[derive(Deserialize, Clone, PartialEq, Eq, Debug)]
#[serde(deny_unknown_fields)]
pub struct Image {
    pub image: String,
    pub version: String,
    #[serde(default)]
    pub digest: String,
    #[serde(default)]
    pub repo: Option<String>,
    #[serde(default)]
    pub dockerfile: Option<String>,
    #[serde(default)]
    pub recipe: bool,
    #[serde(default)]
    pub private: bool,
    #[serde(default, deserialize_with = "port::by_network")]
    pub ports: Vec<Published>,
    #[serde(default)]
    pub callers: BTreeSet<String>,
    #[serde(default)]
    pub health: Option<Check>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, PartialOrd, Ord)]
pub struct Pin {
    pub version: String,
    pub digest: String,
}

impl Image {
    pub fn pin(&self) -> Pin {
        Pin {
            version: self.version.clone(),
            digest: self.digest.clone(),
        }
    }

    pub fn reference(&self, pin: &Pin) -> String {
        format!("{}:{}@{}", self.image, pin.version, pin.digest)
    }

    fn check(&self) -> Result<()> {
        let path = self
            .image
            .split_once('/')
            .map_or(&self.image[..], |(_, p)| p);
        let plain = !self.image.is_empty()
            && !path.contains(':')
            && !self.image.contains('@')
            && self
                .image
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"./-_:".contains(&b));
        if !plain {
            bail!("{} isn't an image name without a tag", self.image);
        }
        version::Version::parse(&self.version)
            .with_context(|| format!("{}: the fleet runs only images with versions", self.image))?;
        if !self.unbuilt() {
            check_digest(&self.digest)?;
        }
        if let Some(repo) = &self.repo
            && repo.split('/').count() != 2
        {
            bail!("{repo} isn't a GitHub repository like owner/name");
        }
        if self.private && Host::of_image(&self.image).is_none() {
            bail!(
                "{} is private, and mothership logs in to ghcr.io only",
                self.image
            );
        }
        if self.recipe && self.repo.is_some() {
            bail!("{} comes either from a recipe or from a repo", self.image);
        }
        if let Some(dockerfile) = &self.dockerfile {
            if self.repo.is_none() {
                bail!("{} sets dockerfile without a repo", self.image);
            }
            let valid = !dockerfile.is_empty()
                && !dockerfile.starts_with('/')
                && !dockerfile.bytes().any(|b| b.is_ascii_control())
                && Path::new(dockerfile)
                    .components()
                    .all(|component| matches!(component, std::path::Component::Normal(_)));
            if !valid {
                bail!("{dockerfile:?} isn't a relative Dockerfile path inside the repo");
            }
        }
        if let Some(health) = &self.health {
            health.validate()?;
        }
        Ok(())
    }

    pub fn mine(&self) -> bool {
        self.recipe || self.repo.is_some()
    }

    pub fn unbuilt(&self) -> bool {
        self.recipe && self.digest.is_empty()
    }
}

pub const DOCKERFILE: &str = "Dockerfile";
pub const VERSION_LABEL: &str = "org.opencontainers.image.version";
pub const REVISION_LABEL: &str = "org.opencontainers.image.revision";
pub const WORKFLOW: &str = include_str!("recipes.yml");
pub const WORKFLOW_PATH: &str = ".github/workflows/mothership-recipes.yml";

pub fn recipe_version(dockerfile: &str) -> Result<String> {
    let versions: Vec<&str> = dockerfile
        .lines()
        .filter_map(|line| {
            let rest = line.trim().strip_prefix("LABEL")?.trim_start();
            let value = rest
                .strip_prefix(VERSION_LABEL)?
                .trim_start()
                .strip_prefix('=')?;
            Some(value.trim().trim_matches('"'))
        })
        .collect();
    let [version] = versions[..] else {
        bail!("a recipe names its version once, as LABEL {VERSION_LABEL}=\"1.2.3\"");
    };
    version::Version::parse(version)?;
    Ok(version.to_owned())
}

fn follows(image: &Image, built: &str) -> Result<()> {
    if image.unbuilt() && built != image.version {
        bail!(
            "it builds {built}, and service.toml waits for {}",
            image.version
        );
    }
    version::check_update(&image.version, built).with_context(|| {
        format!(
            "it builds {built}, which the probe can't follow from {}",
            image.version
        )
    })
}

pub fn holds_recipes(fleet_dir: &Path) -> Result<bool> {
    for type_name in crate::fleet::types(fleet_dir)? {
        let dir = crate::fleet::type_dir(fleet_dir, &type_name).join(SERVICES);
        if walk::children(&dir)?
            .iter()
            .any(|service| service.join(DOCKERFILE).is_file())
        {
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn check_digest(digest: &str) -> Result<()> {
    let hex = digest.strip_prefix("sha256:").unwrap_or("");
    if hex.len() != 64 || !hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        bail!("{digest} isn't a digest like sha256:…");
    }
    Ok(())
}

pub fn parse_toml(text: &str) -> Result<ServiceToml> {
    let parsed: ServiceToml = toml::from_str(text)?;
    if parsed.images.is_empty() {
        bail!("it pins no image");
    }
    for (name, image) in &parsed.images {
        image.check().with_context(|| format!("images.{name}"))?;
        link::check_callers(name, &image.callers).with_context(|| format!("images.{name}"))?;
    }
    for part in &parsed.snapshot {
        let plain = part
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)));
        if !plain || part.as_os_str().is_empty() {
            bail!(
                "snapshot names {}, which isn't a path inside the service's data folder",
                part.display()
            );
        }
    }
    Ok(parsed)
}

pub fn parse(text: &str) -> Result<BTreeMap<String, Image>> {
    parse_toml(text).map(|parsed| parsed.images)
}

pub fn sealed(type_dir: &Path) -> Result<Vec<PathBuf>> {
    let dir = type_dir.join(SERVICES);
    Ok(walk::files(&dir)?
        .into_iter()
        .filter(|rel| rel.extension().is_some_and(|e| e == "age"))
        .map(|rel| dir.join(rel))
        .collect())
}

pub fn key(type_name: &str, service: &Service) -> String {
    format!("{type_name}/{}", service.name)
}

pub fn ask_republished(fleet: &Fleet, ask: &mut dyn FnMut(&str) -> Result<bool>) -> Result<()> {
    if fleet.services.is_empty() {
        return Ok(());
    }
    let logins = docker_config(fleet)?;
    let client = registry::Client::new(Box::new(crate::util::http::Curl), logins.as_deref())?;
    let mut unconfirmed = confirm::Unconfirmed::load()?;
    confirm::ask_republished(
        &fleet.type_name,
        &fleet.services,
        &client,
        &|service, image, pin| confirm::origin(&client, service, image, pin),
        &mut unconfirmed,
        ask,
    )?;
    unconfirmed.save()
}

pub fn private_images(fleet: &Fleet) -> bool {
    fleet
        .services
        .iter()
        .flat_map(|service| service.images.values())
        .any(|image| image.private)
}

pub fn docker_config(fleet: &Fleet) -> Result<Option<Vec<u8>>> {
    match private_images(fleet) {
        true => login(fleet, &credentials::open(fleet, Host::Ghcr)?).map(Some),
        false => Ok(None),
    }
}

pub fn login(fleet: &Fleet, token: &str) -> Result<Vec<u8>> {
    let origin = crate::fleet::checkout::origin(fleet.admin())?;
    let repo = crate::trust::github::repo(&origin).with_context(|| {
        format!("ghcr.io logs in as the fleet's GitHub user, and the fleet's origin {origin} isn't on GitHub")
    })?;
    let user = repo.split('/').next().expect("split gives one part");
    Ok(login_file(user, token))
}

pub fn login_file(user: &str, token: &str) -> Vec<u8> {
    use base64::Engine;
    let auth = base64::engine::general_purpose::STANDARD.encode(format!("{user}:{token}"));
    serde_json::json!({ "auths": { Host::Ghcr.name(): { "auth": auth } } })
        .to_string()
        .into_bytes()
}

pub fn is_service_toml(path: &Path) -> bool {
    service_of(path).is_some()
}

pub fn service_of(path: &Path) -> Option<String> {
    let parts: Vec<&str> = path.iter().map(|p| p.to_str()).collect::<Option<_>>()?;
    match parts[..] {
        ["types", type_name, SERVICES, name, SERVICE_TOML] => Some(format!("{type_name}/{name}")),
        _ => None,
    }
}

pub fn versions_only(before: &str, after: &str) -> Result<()> {
    let (old, new) = (parse_toml(before)?, parse_toml(after)?);
    if old.snapshot != new.snapshot {
        bail!("it changes what the snapshot covers");
    }
    let (old, new) = (old.images, new.images);
    if old.keys().ne(new.keys()) {
        bail!("it adds or removes an image");
    }
    for (name, old) in &old {
        let new = &new[name];
        if old.pin() != new.pin() {
            check_digest(&new.digest).with_context(|| format!("images.{name}"))?;
        }
        let repinned = Image {
            version: old.version.clone(),
            digest: old.digest.clone(),
            ..new.clone()
        };
        if *old != repinned {
            bail!("it changes images.{name} beyond its version and digest");
        }
        if old.pin() != new.pin() {
            version::check_update(&old.version, &new.version)
                .with_context(|| format!("images.{name}"))?;
        }
    }
    Ok(())
}

pub fn changed_pins(before: Option<&str>, after: Option<&str>) -> Vec<(String, Pin)> {
    let read = |text: Option<&str>| text.and_then(|t| parse(t).ok()).unwrap_or_default();
    let (old, new) = (read(before), read(after));
    new.into_iter()
        .filter(|(name, image)| old.get(name).map(Image::pin) != Some(image.pin()))
        .map(|(name, image)| (name, image.pin()))
        .collect()
}

#[derive(Clone)]
pub struct Service {
    pub name: String,
    pub dir: PathBuf,
    pub images: BTreeMap<String, Image>,
    pub snapshot: Vec<PathBuf>,
    pub links: Vec<link::Link>,
}

pub fn load(type_dir: &Path) -> Result<Vec<Service>> {
    let mut services = Vec::new();
    for dir in walk::children(&type_dir.join(SERVICES))? {
        if !dir.is_dir() {
            continue;
        }
        let name = dir
            .file_name()
            .and_then(|n| n.to_str())
            .with_context(|| format!("{} isn't a service name", dir.display()))?
            .to_owned();
        host::check(&name).with_context(|| format!("the service {}", dir.display()))?;
        let path = dir.join(SERVICE_TOML);
        let text =
            fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
        let ServiceToml { images, snapshot } =
            parse_toml(&text).with_context(|| format!("parsing {}", path.display()))?;
        if !dir.join(COMPOSE).is_file() {
            bail!("{} has no {COMPOSE}", dir.display());
        }
        check_recipe(&dir, &images)?;
        services.push(Service {
            name,
            dir,
            images,
            snapshot,
            links: Vec::new(),
        });
    }
    published(&services)?;
    let links = link::between(&services)?;
    for service in &mut services {
        service.links = links
            .iter()
            .filter(|link| link.service == service.name || link.caller == service.name)
            .cloned()
            .collect();
    }
    Ok(services)
}

pub fn find<'a>(services: &'a [Service], name: &str) -> Result<&'a Service> {
    services
        .iter()
        .find(|s| s.name == name)
        .with_context(|| format!("the fleet has no service {name}"))
}

pub fn published(services: &[Service]) -> Result<BTreeSet<Port>> {
    let mut owners: BTreeMap<Port, (&Network, String)> = BTreeMap::new();
    for service in services {
        for (name, image) in &service.images {
            let owner = format!("{}'s images.{name}", service.name);
            for published in &image.ports {
                if let Some((network, first)) = owners.get(&published.port) {
                    match *network == &published.network {
                        true => bail!("{first} and {owner} both publish {published}"),
                        false => bail!(
                            "{first} publishes {} on {network}, and {owner} on {}: rootless \
                             Docker forwards a port to one place whatever its network",
                            published.port,
                            published.network
                        ),
                    }
                }
                owners.insert(published.port, (&published.network, owner.clone()));
            }
        }
    }
    Ok(owners.into_keys().collect())
}

pub fn interfaces(services: &[Service]) -> BTreeSet<&str> {
    services
        .iter()
        .flat_map(|service| service.images.values())
        .flat_map(|image| &image.ports)
        .filter_map(|published| published.network.interface())
        .collect()
}

fn check_recipe(dir: &Path, images: &BTreeMap<String, Image>) -> Result<()> {
    let recipes = images.values().filter(|image| image.recipe).count();
    let dockerfile = dir.join(DOCKERFILE);
    match (recipes, dockerfile.is_file()) {
        (0, false) => Ok(()),
        (1, true) => {
            let text = fs::read_to_string(&dockerfile)
                .with_context(|| format!("reading {}", dockerfile.display()))?;
            let built = recipe_version(&text)
                .with_context(|| format!("reading {}", dockerfile.display()))?;
            let image = images.values().find(|image| image.recipe).expect("counted");
            follows(image, &built).with_context(|| format!("checking {}", dockerfile.display()))
        }
        (0, true) => bail!(
            "{} has a {DOCKERFILE}, and no image in it says recipe = true",
            dir.display()
        ),
        (_, false) => bail!("{} pins a recipe, and has no {DOCKERFILE}", dir.display()),
        (_, true) => bail!(
            "{} holds one {DOCKERFILE}, for one recipe image",
            dir.display()
        ),
    }
}

#[derive(Debug)]
pub struct Rendered {
    pub files: BTreeMap<PathBuf, Vec<u8>>,
    pub secrets: BTreeMap<String, Vec<u8>>,
}

impl Service {
    pub fn pins(&self) -> BTreeMap<String, Pin> {
        self.images
            .iter()
            .map(|(name, image)| (name.clone(), image.pin()))
            .collect()
    }

    pub fn unbuilt(&self) -> bool {
        self.images.values().any(Image::unbuilt)
    }

    pub fn secret_files(&self) -> Result<Vec<PathBuf>> {
        Ok(walk::files(&self.dir.join(SECRETS))?
            .into_iter()
            .map(|file| self.dir.join(SECRETS).join(file))
            .collect())
    }

    pub fn render(&self, keys: &Keys) -> Result<Rendered> {
        let mut secrets = BTreeMap::new();
        for path in self.secret_files()? {
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_suffix(crate::secrets::AGE))
                .with_context(|| format!("{} isn't a secret.age file", path.display()))?;
            host::check(name).with_context(|| format!("the secret {}", path.display()))?;
            secrets.insert(name.to_owned(), keys.decrypt(&path)?);
        }
        let mut files = BTreeMap::new();
        for rel in walk::files(&self.dir)? {
            if rel == Path::new(SERVICE_TOML)
                || rel == Path::new(DOCKERFILE)
                || rel.starts_with(SECRETS)
            {
                continue;
            }
            let path = self.dir.join(&rel);
            if fs::symlink_metadata(&path)?.is_symlink() {
                bail!("{} is a link: a service holds plain files", path.display());
            }
            let bytes = fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
            match rel.to_str().and_then(|r| r.strip_suffix(TEMPLATE)) {
                Some(target) => {
                    let text = String::from_utf8(bytes)
                        .with_context(|| format!("{} isn't text", path.display()))?;
                    let filled = fill(&text, &secrets)
                        .with_context(|| format!("filling {}", path.display()))?;
                    files.insert(PathBuf::from(target), filled.into_bytes());
                }
                None => {
                    files.insert(rel, bytes);
                }
            }
        }
        for rel in files.keys() {
            if rel.starts_with(SECRETS) {
                bail!("{}: secrets/ holds only encrypted secrets", rel.display());
            }
        }
        Ok(Rendered { files, secrets })
    }
}

fn fill(text: &str, secrets: &BTreeMap<String, Vec<u8>>) -> Result<String> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let end = rest[start..].find("}}").context("a {{ without its }}")? + start;
        let inside = rest[start + 2..end].trim();
        let name = inside
            .strip_prefix("secret")
            .map(str::trim)
            .and_then(|n| n.strip_prefix('"'))
            .and_then(|n| n.strip_suffix('"'))
            .with_context(|| format!("{{{{ {inside} }}}} isn't {{{{ secret \"name\" }}}}"))?;
        let value = secrets
            .get(name)
            .with_context(|| format!("the service has no secret {name}"))?;
        out.push_str(
            std::str::from_utf8(value)
                .with_context(|| format!("the secret {name} isn't text"))?
                .trim_end_matches('\n'),
        );
        rest = &rest[end + 2..];
    }
    out.push_str(rest);
    Ok(out)
}

#[cfg(test)]
#[path = "../../tests/services/mod.rs"]
pub mod tests;
