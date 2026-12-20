use super::state::{Seen, State};
use crate::services::{Image, Pin, registry::Client, version::Version};
use anyhow::Result;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Mutex,
};

pub const PUBLIC_WAIT: u64 = 2 * 24 * 60 * 60;
pub const PUBLIC_EVERY: u64 = 60 * 60;

pub struct Watched {
    pub service: String,
    pub name: String,
    pub image: Image,
    pub dockerfile: Option<String>,
}

pub type Verify<'a> = &'a (dyn Fn(&Watched, &Pin) -> Result<()> + Sync);

impl Watched {
    pub fn mine(&self) -> bool {
        self.image.mine()
    }

    pub fn key(&self) -> String {
        key(&self.service, &self.name)
    }
}

pub fn key(service: &str, name: &str) -> String {
    format!("{service} {name}")
}

pub fn last(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

pub fn topic(key: &str) -> String {
    match key.split_once(' ') {
        Some(("release", release)) => format!("majors/{}", last(release)),
        Some((service, image)) => {
            let service = last(service);
            if image == service
                || service
                    .strip_suffix(image)
                    .is_some_and(|rest| rest.ends_with('-'))
            {
                format!("majors/{service}")
            } else {
                let image = image
                    .strip_prefix(service)
                    .and_then(|rest| rest.strip_prefix('-'))
                    .unwrap_or(image);
                format!("majors/{service}-{image}")
            }
        }
        None => format!("majors/{key}"),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Round {
    Mine,
    Everything,
}

impl Round {
    pub fn at(state: &State, now: u64) -> Round {
        match now.saturating_sub(state.public_checked) >= PUBLIC_EVERY {
            true => Round::Everything,
            false => Round::Mine,
        }
    }

    pub fn covers(self, mine: bool) -> bool {
        self == Round::Everything || mine
    }
}

#[derive(Debug, PartialEq)]
pub struct Update {
    pub service: String,
    pub name: String,
    pub from: Pin,
    pub to: Pin,
}

pub struct Found<U = Update> {
    pub updates: Vec<U>,
    pub majors: BTreeMap<String, String>,
    pub failures: Vec<String>,
}

impl<U> Default for Found<U> {
    fn default() -> Self {
        Found {
            updates: Vec::new(),
            majors: BTreeMap::new(),
            failures: Vec::new(),
        }
    }
}

struct WatchOutcome {
    current_major: u64,
    major: Option<(u64, String)>,
    seen: Vec<(String, String)>,
    update: Option<Update>,
    failures: Vec<String>,
}

type TagsEntry = (Vec<String>, Option<String>);
type TagsCache = Mutex<HashMap<(String, String), TagsEntry>>;
type DigestsCache = Mutex<HashMap<(String, String), String>>;

struct RoundCache {
    tags: TagsCache,
    digests: DigestsCache,
}

impl RoundCache {
    fn new() -> Self {
        RoundCache {
            tags: Mutex::new(HashMap::new()),
            digests: Mutex::new(HashMap::new()),
        }
    }

    fn tags_from(&self, registry: &Client, image: &str, pinned: &str) -> Result<Vec<String>> {
        let key = (image.to_owned(), pinned.to_owned());
        if let Some((tags, _)) = self.tags.lock().expect("tags cache lock").get(&key) {
            return Ok(tags.clone());
        }
        let (tags, pin_digest) = registry.tags_from_with_digest(image, pinned)?;
        if let Some(digest) = &pin_digest {
            self.digests
                .lock()
                .expect("digests cache lock")
                .insert((image.to_owned(), pinned.to_owned()), digest.clone());
        }
        self.tags
            .lock()
            .expect("tags cache lock")
            .insert(key, (tags.clone(), pin_digest));
        Ok(tags)
    }

    fn digest(&self, registry: &Client, image: &str, tag: &str) -> Result<String> {
        let key = (image.to_owned(), tag.to_owned());
        if let Some(digest) = self.digests.lock().expect("digests cache lock").get(&key) {
            return Ok(digest.clone());
        }
        let digest = registry.digest(image, tag)?;
        self.digests
            .lock()
            .expect("digests cache lock")
            .insert(key, digest.clone());
        Ok(digest)
    }
}

pub fn plan(
    watched: &[Watched],
    registry: &Client,
    state: &mut State,
    now: u64,
    round: Round,
    verify: Verify,
) -> Found {
    let mut found = Found::default();
    if round == Round::Everything {
        state.public_checked = now;
    }
    let active: Vec<&Watched> = watched
        .iter()
        .filter(|item| round.covers(item.mine()))
        .collect();
    if active.is_empty() {
        return found;
    }
    let cache = RoundCache::new();
    let initial_seen = &state.seen;
    let outcomes: Vec<Result<WatchOutcome>> = crate::util::parallel::map(&active, |item| {
        Ok(watch_item(
            item,
            registry,
            &cache,
            initial_seen,
            now,
            verify,
        ))
    })
    .expect("infallible wrapper");
    for (item, outcome) in active.into_iter().zip(outcomes) {
        match outcome {
            Ok(out) => {
                note_major(
                    state,
                    &mut found,
                    item.key(),
                    out.current_major,
                    out.major,
                    |tag| {
                        format!(
                            "{} {tag} is out, and {} follows {}: move it by hand",
                            item.image.image, item.service, out.current_major
                        )
                    },
                );
                for (key, digest) in out.seen {
                    ripe(state, key, &digest, now, item.mine());
                }
                found.failures.extend(out.failures);
                if let Some(update) = out.update {
                    found.updates.push(update);
                }
            }
            Err(e) => {
                found
                    .failures
                    .push(format!("{} in {}: {e:#}", item.image.image, item.service));
            }
        }
    }
    found
}

fn is_ripe_snapshot(
    seen_map: &BTreeMap<String, Seen>,
    key: &str,
    digest: &str,
    now: u64,
    mine: bool,
) -> bool {
    if mine {
        return true;
    }
    match seen_map.get(key) {
        Some(seen) if seen.digest == digest => now.saturating_sub(seen.since) >= PUBLIC_WAIT,
        _ => false,
    }
}

fn watch_item(
    item: &Watched,
    registry: &Client,
    cache: &RoundCache,
    initial_seen: &BTreeMap<String, Seen>,
    now: u64,
    verify: Verify,
) -> Result<WatchOutcome> {
    let image = &item.image;
    let current = Version::parse(&image.version)?;
    let (newer, major) = candidates(
        &current,
        cache.tags_from(registry, &image.image, &image.version)?,
    );
    let mut seen = Vec::new();
    let mut failures = Vec::new();
    let mut update = None;
    for tag in newer {
        let digest = cache.digest(registry, &image.image, &tag)?;
        let seen_key = format!("{}:{tag}", image.image);
        let is_ripe = is_ripe_snapshot(initial_seen, &seen_key, &digest, now, item.mine());
        seen.push((seen_key, digest.clone()));
        let to = Pin {
            version: tag,
            digest,
        };
        if to == image.pin() {
            break;
        }
        if is_ripe {
            if let Err(e) = verify(item, &to) {
                failures.push(format!(
                    "{}:{} in {}: {e:#}",
                    image.image, to.version, item.service
                ));
                continue;
            }
            update = Some(Update {
                service: item.service.clone(),
                name: item.name.clone(),
                from: image.pin(),
                to,
            });
            break;
        }
    }
    Ok(WatchOutcome {
        current_major: current.major(),
        major,
        seen,
        update,
        failures,
    })
}

pub fn candidates(current: &Version, tags: Vec<String>) -> (Vec<String>, Option<(u64, String)>) {
    let mut newer = Vec::new();
    let mut major = None::<(u64, String)>;
    for tag in tags {
        let Ok(version) = Version::parse(&tag) else {
            continue;
        };
        if !version.same_shape(current) {
            continue;
        }
        if version.major() > current.major() {
            if major.as_ref().is_none_or(|(m, _)| version.major() > *m) {
                major = Some((version.major(), tag));
            }
        } else if version.major() == current.major() && version >= *current {
            newer.push((version, tag));
        }
    }
    newer.sort_by(|a, b| b.0.partial_cmp(&a.0).expect("one shape compares"));
    (newer.into_iter().map(|(_, tag)| tag).collect(), major)
}

pub fn keep_notices(state: &mut State, keys: &[String]) {
    let set: HashSet<&str> = keys.iter().map(String::as_str).collect();
    state.notices.retain(|key, _| set.contains(key.as_str()));
}

pub fn note_major<U>(
    state: &mut State,
    found: &mut Found<U>,
    key: String,
    current: u64,
    major: Option<(u64, String)>,
    notice: impl FnOnce(&str) -> String,
) {
    match major {
        Some((number, tag)) => {
            found.majors.insert(
                key.clone(),
                format!("Major {number} is out, still on {current}: move it by hand"),
            );
            state.notices.insert(key, notice(&tag));
        }
        None => drop(state.notices.remove(&key)),
    }
}

pub fn ripe(state: &mut State, key: String, digest: &str, now: u64, mine: bool) -> bool {
    let seen = state
        .seen
        .entry(key)
        .and_modify(|seen| {
            if seen.digest != digest {
                *seen = Seen {
                    digest: digest.to_owned(),
                    since: now,
                };
            }
        })
        .or_insert(Seen {
            digest: digest.to_owned(),
            since: now,
        });
    mine || now.saturating_sub(seen.since) >= PUBLIC_WAIT
}

#[cfg(test)]
#[path = "../../tests/probe/plan.rs"]
mod tests;
