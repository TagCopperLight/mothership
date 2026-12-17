use super::Release;
use crate::util::file;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path};

const PATH: &str = "/var/lib/mothership/releases.json";

#[derive(Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct State {
    #[serde(rename = "releases")]
    failed: BTreeMap<String, Release>,
    versions: BTreeMap<String, String>,
}

impl State {
    pub fn load() -> Result<Self> {
        file::read_json(Path::new(PATH))
    }

    pub fn save(&self) -> Result<()> {
        file::write_json(Path::new(PATH), self)
    }

    pub fn holds(&self, name: &str, release: &Release) -> bool {
        self.failed.get(name) == Some(release)
    }

    pub fn add(&mut self, name: &str, release: &Release) {
        self.failed.insert(name.to_owned(), release.clone());
    }

    pub fn version(&self, name: &str) -> Option<&str> {
        self.versions.get(name).map(String::as_str)
    }

    pub fn installed(&mut self, name: &str, version: &str) {
        self.versions.insert(name.to_owned(), version.to_owned());
    }

    pub fn keep_current(&mut self, fleet: &BTreeMap<String, Release>) {
        self.failed
            .retain(|name, release| fleet.get(name) == Some(release));
        self.versions.retain(|name, _| fleet.contains_key(name));
    }
}
