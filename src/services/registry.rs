use crate::util::http::{Http, Request, Response};
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashMap},
    sync::Mutex,
    time::Duration,
};

const ACCEPT: &str = "Accept: application/vnd.oci.image.index.v1+json, \
    application/vnd.docker.distribution.manifest.list.v2+json, \
    application/vnd.docker.distribution.manifest.v2+json, \
    application/vnd.oci.image.manifest.v1+json";
const DOCKER_HUB: &str = "docker.io";
const DOCKER_HUB_API: &str = "registry-1.docker.io";
const GHCR: &str = "ghcr.io";
const TAGS_PAGE: usize = 1000;
const BUSY: u16 = 429;
const BUSY_TRIES: usize = 3;
const BUSY_WAIT: Duration = Duration::from_secs(1);
const BUSY_WAIT_LIMIT: Duration = Duration::from_secs(60);

#[derive(Deserialize, Default)]
struct Config {
    #[serde(default)]
    auths: BTreeMap<String, Login>,
}

#[derive(Deserialize)]
struct Login {
    auth: String,
}

pub struct Client {
    http: Box<dyn Http>,
    logins: BTreeMap<String, String>,
    tokens: Mutex<HashMap<String, String>>,
    pause: fn(Duration),
}

#[derive(Debug, PartialEq)]
pub struct Name {
    pub host: String,
    pub path: String,
}

pub fn name(image: &str) -> Name {
    let (first, rest) = image.split_once('/').unwrap_or(("", image));
    let is_host = first.contains(['.', ':']) || first == "localhost";
    let (host, path) = match is_host {
        true => (first.to_owned(), rest.to_owned()),
        false => (DOCKER_HUB.to_owned(), image.to_owned()),
    };
    let path = match (host.as_str(), path.contains('/')) {
        (DOCKER_HUB, false) => format!("library/{path}"),
        _ => path,
    };
    Name { host, path }
}

impl Name {
    fn api(&self) -> &str {
        match self.host.as_str() {
            DOCKER_HUB => DOCKER_HUB_API,
            host => host,
        }
    }
}

#[derive(Deserialize)]
struct Tags {
    #[serde(default)]
    tags: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct Token {
    token: Option<String>,
    access_token: Option<String>,
}

impl Client {
    pub fn new(http: Box<dyn Http>, docker_config: Option<&[u8]>) -> Result<Client> {
        let config: Config = match docker_config {
            Some(bytes) => serde_json::from_slice(bytes).context("reading the Docker logins")?,
            None => Config::default(),
        };
        let logins = config
            .auths
            .into_iter()
            .map(|(host, login)| {
                let host = host.trim_start_matches("https://").trim_end_matches('/');
                let host = match host {
                    "index.docker.io/v1" | "index.docker.io" => DOCKER_HUB,
                    host => host,
                };
                (host.to_owned(), login.auth)
            })
            .collect();
        Ok(Client {
            http,
            logins,
            tokens: Mutex::new(HashMap::new()),
            pause: std::thread::sleep,
        })
    }

    pub fn digest(&self, image: &str, tag: &str) -> Result<String> {
        self.digest_if_any(image, tag)?
            .with_context(|| format!("the registry has no {image}:{tag}"))
    }

    fn digest_if_any(&self, image: &str, tag: &str) -> Result<Option<String>> {
        let name = name(image);
        let url = format!("https://{}/v2/{}/manifests/{tag}", name.api(), name.path);
        let response = self.get(&name, "HEAD", &url, &[ACCEPT.to_owned()])?;
        if response.status == 404 {
            return Ok(None);
        }
        let response = response.ok(&format!("{image}:{tag}"))?;
        let digest = response
            .header("docker-content-digest")
            .with_context(|| format!("the registry gave no digest for {image}:{tag}"))?;
        super::check_digest(digest)?;
        Ok(Some(digest.to_owned()))
    }

    pub fn contradicts(&self, image: &super::Image, pin: &super::Pin) -> Result<Option<String>> {
        let Some(digest) = self.digest_if_any(&image.image, &pin.version)? else {
            return Ok(Some(format!(
                "the registry no longer has {}:{}",
                image.image, pin.version
            )));
        };
        Ok((digest != pin.digest).then(|| {
            format!(
                "the registry gives {digest} for {}:{}, not the {} the fleet pins",
                image.image, pin.version, pin.digest
            )
        }))
    }

    pub fn labels(&self, image: &str, digest: &str) -> Result<BTreeMap<String, String>> {
        let name = name(image);
        let mut manifest = self.manifest(&name, image, digest)?;
        if let Some(list) = manifest["manifests"].as_array() {
            let entry = list
                .iter()
                .find(|entry| entry["platform"]["os"].as_str() != Some("unknown"))
                .with_context(|| format!("{image}@{digest} lists no image"))?;
            let inner = entry["digest"]
                .as_str()
                .with_context(|| format!("{image}@{digest} lists an image without a digest"))?;
            manifest = self.manifest(&name, image, inner)?;
        }
        let config = manifest["config"]["digest"]
            .as_str()
            .with_context(|| format!("{image}@{digest} names no config"))?;
        let bytes = self.blob(&name, image, config)?;
        let config: serde_json::Value =
            serde_json::from_slice(&bytes).with_context(|| format!("reading {image}'s config"))?;
        Ok(config["config"]["Labels"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(key, value)| Some((key.clone(), value.as_str()?.to_owned())))
            .collect())
    }

    fn manifest(&self, name: &Name, image: &str, digest: &str) -> Result<serde_json::Value> {
        super::check_digest(digest)?;
        let url = format!("https://{}/v2/{}/manifests/{digest}", name.api(), name.path);
        let response = self.get(name, "GET", &url, &[ACCEPT.to_owned()])?;
        let body = verified(response.ok(&format!("{image}@{digest}"))?.body, digest)?;
        serde_json::from_slice(&body).with_context(|| format!("reading {image}@{digest}"))
    }

    fn blob(&self, name: &Name, image: &str, digest: &str) -> Result<Vec<u8>> {
        super::check_digest(digest)?;
        let url = format!("https://{}/v2/{}/blobs/{digest}", name.api(), name.path);
        let mut response = self.get(name, "GET", &url, &[])?;
        if (300..400).contains(&response.status) {
            let location = response
                .header("location")
                .with_context(|| format!("{image}'s registry moved {digest} without saying where"))?
                .to_owned();
            if !location.starts_with("https://") {
                bail!("{image}'s registry moved {digest} to {location}, which isn't https");
            }
            response = self.send(&Request {
                method: "GET",
                url: &location,
                headers: Vec::new(),
                body: None,
            })?;
        }
        verified(response.ok(&format!("{image}@{digest}"))?.body, digest)
    }

    #[cfg(test)]
    pub fn tags_from(&self, image: &str, pinned: &str) -> Result<Vec<String>> {
        Ok(self.tags_from_with_digest(image, pinned)?.0)
    }

    pub fn tags_from_with_digest(
        &self,
        image: &str,
        pinned: &str,
    ) -> Result<(Vec<String>, Option<String>)> {
        let name = name(image);
        if name.host != GHCR {
            return Ok((self.list(&name, image, None)?, None));
        }
        let mut after = self.list(&name, image, Some(pinned))?;
        if after.is_empty() {
            match self.digest_if_any(image, pinned)? {
                None => return Ok((self.list(&name, image, None)?, None)),
                Some(digest) => return Ok((vec![pinned.to_owned()], Some(digest))),
            }
        }
        after.insert(0, pinned.to_owned());
        Ok((after, None))
    }

    fn list(&self, name: &Name, image: &str, after: Option<&str>) -> Result<Vec<String>> {
        let mut url = format!(
            "https://{}/v2/{}/tags/list?n={TAGS_PAGE}",
            name.api(),
            name.path
        );
        if let Some(tag) = after {
            url.push_str(&format!("&last={tag}"));
        }
        let mut all = Vec::new();
        loop {
            let response = self.get(name, "GET", &url, &[])?.ok(image)?;
            let page: Tags = serde_json::from_slice(&response.body)
                .with_context(|| format!("reading {image}'s tags"))?;
            all.extend(page.tags.unwrap_or_default());
            match response.header("link").and_then(next_page) {
                Some(next) if next.starts_with('/') => {
                    url = format!("https://{}{next}", name.api())
                }
                Some(next) => bail!("{image}'s registry pages its tags to {next}"),
                None => return Ok(all),
            }
        }
    }

    fn get(&self, name: &Name, method: &str, url: &str, extra: &[String]) -> Result<Response> {
        let send = |token: Option<&str>| {
            let mut headers = extra.to_vec();
            if let Some(token) = token {
                headers.push(format!("Authorization: Bearer {token}"));
            }
            self.send(&Request {
                method,
                url,
                headers,
                body: None,
            })
        };
        let key = format!("{}/{}", name.host, name.path);
        let cached = self
            .tokens
            .lock()
            .expect("no panic holds it")
            .get(&key)
            .cloned();
        let response = send(cached.as_deref())?;
        if response.status != 401 {
            return Ok(response);
        }
        let challenge = response
            .header("www-authenticate")
            .context("the registry refused without saying how to log in")?
            .to_owned();
        let token = self.token(name, &challenge)?;
        self.tokens
            .lock()
            .expect("no panic holds it")
            .insert(key, token.clone());
        send(Some(&token))
    }

    fn token(&self, name: &Name, challenge: &str) -> Result<String> {
        let params = challenge
            .strip_prefix("Bearer ")
            .with_context(|| format!("the registry asks for {challenge}"))?;
        let mut realm = None;
        let mut query = Vec::new();
        for (key, value) in parse_params(params) {
            match key.as_str() {
                "realm" => realm = Some(value),
                _ => query.push(format!("{key}={value}")),
            }
        }
        let realm = realm.context("the registry's login names no realm")?;
        if !realm.starts_with("https://") {
            bail!("the registry logs in through {realm}, which isn't https");
        }
        let url = format!("{realm}?{}", query.join("&"));
        let headers = match self.logins.get(&name.host) {
            Some(auth) => vec![format!("Authorization: Basic {auth}")],
            None => Vec::new(),
        };
        let response = self
            .send(&Request {
                method: "GET",
                url: &url,
                headers,
                body: None,
            })?
            .ok(&format!("{}'s login", name.host))?;
        let token: Token =
            serde_json::from_slice(&response.body).context("reading the registry's token")?;
        token
            .token
            .or(token.access_token)
            .context("the registry gave no token")
    }

    fn send(&self, request: &Request) -> Result<Response> {
        let mut response = self.http.send(request)?;
        for _ in 1..BUSY_TRIES {
            if response.status != BUSY {
                break;
            }
            let wait = response
                .header("retry-after")
                .and_then(|seconds| seconds.parse().ok())
                .map_or(BUSY_WAIT, Duration::from_secs);
            if wait > BUSY_WAIT_LIMIT {
                break;
            }
            (self.pause)(wait);
            response = self.http.send(request)?;
        }
        Ok(response)
    }
}

fn verified(bytes: Vec<u8>, digest: &str) -> Result<Vec<u8>> {
    let found = format!("sha256:{}", crate::util::hash::sha256(&bytes));
    if found != digest {
        bail!("the registry sent {found} when asked for {digest}");
    }
    Ok(bytes)
}

fn parse_params(text: &str) -> Vec<(String, String)> {
    let mut params = Vec::new();
    let mut rest = text.trim();
    while let Some((key, after)) = rest.split_once('=') {
        let key = key.trim().trim_start_matches(',').trim().to_owned();
        let (value, next) = match after.strip_prefix('"') {
            Some(quoted) => quoted.split_once('"').unwrap_or((quoted, "")),
            None => after.split_once(',').unwrap_or((after, "")),
        };
        params.push((key, value.to_owned()));
        rest = next.trim_start_matches(',').trim();
    }
    params
}

fn next_page(link: &str) -> Option<&str> {
    let (target, rel) = link.split_once(';')?;
    rel.contains("rel=\"next\"")
        .then(|| target.trim().trim_start_matches('<').trim_end_matches('>'))
}

#[cfg(test)]
#[path = "../../tests/services/registry.rs"]
pub mod tests;
