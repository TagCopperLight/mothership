use super::{plan::Watched, state::State};
use crate::{
    release::{GITHUB_API as API, github_headers},
    services::registry::Client,
    util::http::{Http, Request},
};
use anyhow::{Context, Result, bail};
const EVENT: &str = "rebuild";
const DEFAULT_DOCKERFILE: &str = "Dockerfile";

pub struct GitHub<'a> {
    pub http: &'a dyn Http,
    pub token: String,
}

impl GitHub<'_> {
    fn headers(&self, accept: &str) -> Vec<String> {
        github_headers(Some(&self.token), accept)
    }

    fn dockerfile(&self, repo: &str, path: &str, version: &str) -> Result<String> {
        let number = version.strip_prefix('v').unwrap_or(version);
        for tag in [format!("v{number}"), number.to_owned()] {
            let url = format!("{API}/repos/{repo}/contents/{path}?ref={tag}");
            let response = self.http.send(&Request {
                method: "GET",
                url: &url,
                headers: self.headers("application/vnd.github.raw+json"),
                body: None,
            })?;
            if response.status == 404 {
                continue;
            }
            let response = response.ok(&format!("{repo}'s {path} at {tag}"))?;
            return String::from_utf8(response.body).context("a Dockerfile that isn't text");
        }
        bail!("{repo} has no {path} at a tag v{number} or {number}")
    }

    fn dispatch(&self, repo: &str, payload: serde_json::Value) -> Result<()> {
        let url = format!("{API}/repos/{repo}/dispatches");
        let body = serde_json::json!({ "event_type": EVENT, "client_payload": payload });
        self.http
            .send(&Request {
                method: "POST",
                url: &url,
                headers: self.headers("application/vnd.github+json"),
                body: Some(body.to_string().as_bytes()),
            })?
            .ok(&format!("{repo}'s rebuild event"))
            .map(drop)
    }
}

pub fn bases(dockerfile: &str) -> Vec<(String, String)> {
    let mut stages = Vec::new();
    let mut bases = Vec::new();
    for line in dockerfile.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        let Some((first, rest)) = words.split_first() else {
            continue;
        };
        if !first.eq_ignore_ascii_case("FROM") {
            continue;
        }
        let rest: Vec<&str> = rest
            .iter()
            .copied()
            .filter(|w| !w.starts_with("--"))
            .collect();
        let Some(reference) = rest.first() else {
            continue;
        };
        let known = stages.contains(&reference.to_lowercase());
        if let [_, as_word, name] = rest[..]
            && as_word.eq_ignore_ascii_case("AS")
        {
            stages.push(name.to_lowercase());
        }
        if known || *reference == "scratch" || reference.contains('$') || reference.contains('@') {
            continue;
        }
        let tail = reference.rsplit('/').next().unwrap_or(reference);
        let (image, tag) = match tail.split_once(':') {
            Some((_, tag)) => (&reference[..reference.len() - tag.len() - 1], tag),
            None => (*reference, "latest"),
        };
        bases.push((image.to_owned(), tag.to_owned()));
    }
    bases.sort();
    bases.dedup();
    bases
}

pub struct Asked {
    pub asked: Vec<String>,
    pub failures: Vec<String>,
}

struct Rebuild<'a> {
    repo: &'a str,
    key: String,
    shown: String,
    payload: serde_json::Value,
}

pub fn ask(
    github: &GitHub,
    registry: &Client,
    watched: &[Watched],
    fleet_repo: Option<&str>,
    state: &mut State,
) -> Asked {
    type Job<'a> = (
        Rebuild<'a>,
        Option<&'a str>,
        Option<(&'a str, &'a str, &'a str)>,
    );
    let mut jobs: Vec<Job<'_>> = Vec::new();
    for item in watched {
        let version = &item.image.version;
        match (&item.dockerfile, &item.image.repo, fleet_repo) {
            (Some(dockerfile), _, Some(fleet)) => jobs.push((
                Rebuild {
                    repo: fleet,
                    key: format!(
                        "{fleet}:{}@{}",
                        item.service,
                        crate::util::hash::sha256(dockerfile.as_bytes())
                    ),
                    shown: format!("the fleet's recipe {}", item.service),
                    payload: serde_json::json!({ "service": item.service }),
                },
                Some(dockerfile.as_str()),
                None,
            )),
            (None, Some(repo), _) => {
                let path = item
                    .image
                    .dockerfile
                    .as_deref()
                    .unwrap_or(DEFAULT_DOCKERFILE);
                let (key, shown) = match path == DEFAULT_DOCKERFILE {
                    true => (format!("{repo}@{version}"), format!("{repo} {version}")),
                    false => (
                        format!("{repo}:{path}@{version}"),
                        format!("{repo} ({path}) {version}"),
                    ),
                };
                jobs.push((
                    Rebuild {
                        repo,
                        key,
                        shown,
                        payload: serde_json::json!({ "version": version }),
                    },
                    None,
                    Some((repo.as_str(), path, version.as_str())),
                ));
            }
            _ => continue,
        }
    }
    let digest_cache: std::sync::Mutex<std::collections::HashMap<(String, String), String>> =
        std::sync::Mutex::new(std::collections::HashMap::new());
    let checked: Vec<Result<std::collections::BTreeMap<String, String>>> =
        crate::util::parallel::map(&jobs, |(_, inline, remote)| {
            let outcome = (|| {
                let text = match (inline, remote) {
                    (Some(text), _) => (*text).to_owned(),
                    (None, Some((repo, path, version))) => {
                        github.dockerfile(repo, path, version)?
                    }
                    (None, None) => unreachable!(),
                };
                let mut now = std::collections::BTreeMap::new();
                for (image, tag) in bases(&text) {
                    let key = (image.clone(), tag.clone());
                    let digest =
                        if let Some(d) = digest_cache.lock().expect("digest cache").get(&key) {
                            d.clone()
                        } else {
                            let d = registry.digest(&image, &tag)?;
                            digest_cache
                                .lock()
                                .expect("digest cache")
                                .insert(key, d.clone());
                            d
                        };
                    now.insert(format!("{image}:{tag}"), digest);
                }
                Ok(now)
            })();
            Ok(outcome)
        })
        .expect("infallible wrapper");
    let mut done = Asked {
        asked: Vec::new(),
        failures: Vec::new(),
    };
    let active_keys: std::collections::HashSet<&str> =
        jobs.iter().map(|(r, _, _)| r.key.as_str()).collect();
    state.bases.retain(|k, _| active_keys.contains(k.as_str()));
    for ((rebuild, _, _), res) in jobs.into_iter().zip(checked) {
        match res {
            Ok(now) => {
                let changed = state
                    .bases
                    .get(&rebuild.key)
                    .is_some_and(|before| *before != now);
                if changed && let Err(e) = github.dispatch(rebuild.repo, rebuild.payload.clone()) {
                    done.failures.push(format!("{}: {e:#}", rebuild.shown));
                    continue;
                }
                state.bases.insert(rebuild.key, now);
                if changed {
                    done.asked.push(rebuild.shown);
                }
            }
            Err(e) => done.failures.push(format!("{}: {e:#}", rebuild.shown)),
        }
    }
    done
}

#[cfg(test)]
#[path = "../../tests/probe/rebuild.rs"]
mod tests;
