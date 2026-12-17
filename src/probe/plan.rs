use super::state::{Seen, State};
use crate::services::{Image, Pin, registry::Client, version::Version};
use anyhow::Result;
use std::collections::BTreeMap;

pub const PUBLIC_WAIT: u64 = 2 * 24 * 60 * 60;
pub const PUBLIC_EVERY: u64 = 60 * 60;

pub struct Watched {
    pub service: String,
    pub name: String,
    pub image: Image,
    pub dockerfile: Option<String>,
}

pub type Verify<'a> = &'a dyn Fn(&Watched, &Pin) -> Result<()>;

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
        Some((service, image)) => format!("majors/{}-{image}", last(service)),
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
    for item in watched.iter().filter(|item| round.covers(item.mine())) {
        if let Err(e) = watch(item, registry, state, now, verify, &mut found) {
            found
                .failures
                .push(format!("{} in {}: {e:#}", item.image.image, item.service));
        }
    }
    found
}

fn watch(
    item: &Watched,
    registry: &Client,
    state: &mut State,
    now: u64,
    verify: Verify,
    found: &mut Found,
) -> Result<()> {
    let image = &item.image;
    let current = Version::parse(&image.version)?;
    let (newer, major) = candidates(&current, registry.tags_from(&image.image, &image.version)?);
    note_major(state, found, item.key(), current.major(), major, |tag| {
        format!(
            "{} {tag} is out, and {} follows {}: move it by hand",
            image.image,
            item.service,
            current.major()
        )
    });
    for tag in newer {
        let digest = registry.digest(&image.image, &tag)?;
        let ripe = ripe(
            state,
            format!("{}:{tag}", image.image),
            &digest,
            now,
            item.mine(),
        );
        let to = Pin {
            version: tag,
            digest,
        };
        if to == image.pin() {
            break;
        }
        if ripe {
            if let Err(e) = verify(item, &to) {
                found.failures.push(format!(
                    "{}:{} in {}: {e:#}",
                    image.image, to.version, item.service
                ));
                continue;
            }
            found.updates.push(Update {
                service: item.service.clone(),
                name: item.name.clone(),
                from: image.pin(),
                to,
            });
            break;
        }
    }
    Ok(())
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
    state.notices.retain(|key, _| keys.contains(key));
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
