use super::Release;
use crate::util::file;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path};

const PATH: &str = "/var/lib/mothership/releases.json";

#[derive(Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Failed {
    releases: BTreeMap<String, Release>,
}

impl Failed {
    pub fn load() -> Result<Self> {
        file::read_json(Path::new(PATH))
    }

    pub fn save(&self) -> Result<()> {
        file::write_json(Path::new(PATH), self)
    }

    pub fn holds(&self, name: &str, release: &Release) -> bool {
        self.releases.get(name) == Some(release)
    }

    pub fn add(&mut self, name: &str, release: &Release) {
        self.releases.insert(name.to_owned(), release.clone());
    }

    pub fn keep_current(&mut self, fleet: &BTreeMap<String, Release>) {
        self.releases
            .retain(|name, release| fleet.get(name) == Some(release));
    }
}
