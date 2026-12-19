use crate::util::file;
use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::{
    collections::{BTreeMap, btree_map::Entry},
    fmt,
    path::{Path, PathBuf},
};

pub const PASSWD: &str = "/etc/passwd";
pub const GROUP: &str = "/etc/group";

pub type Owners = BTreeMap<PathBuf, Owner>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Owner {
    pub uid: u32,
    pub gid: u32,
}

impl fmt::Display for Owner {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}:{}", self.uid, self.gid)
    }
}

pub fn resolve(user: &str, mut read: impl FnMut(&str) -> Result<String>) -> Result<Option<Owner>> {
    let (name, group) = match user.split_once(':') {
        Some((name, group)) => (name, Some(group)),
        None => (user, None),
    };
    if matches!(name, "" | "0" | "root") {
        return Ok(None);
    }
    let (uid, primary) = match name.parse() {
        Ok(uid) => (uid, 0),
        Err(_) => {
            let passwd = read(PASSWD)?;
            (
                field(&passwd, name, 2, PASSWD)?,
                field(&passwd, name, 3, PASSWD)?,
            )
        }
    };
    let gid = match group {
        None => primary,
        Some(group) => match group.parse() {
            Ok(gid) => gid,
            Err(_) => field(&read(GROUP)?, group, 2, GROUP)?,
        },
    };
    Ok(Some(Owner { uid, gid }))
}

fn field(text: &str, name: &str, index: usize, path: &str) -> Result<u32> {
    let fields: Vec<&str> = text
        .lines()
        .map(|line| line.split(':').collect::<Vec<_>>())
        .find(|fields| fields[0] == name)
        .with_context(|| format!("the image's {path} has no {name}"))?;
    fields
        .get(index)
        .and_then(|f| f.parse().ok())
        .with_context(|| format!("the image's {path} gives {name} no id"))
}

pub fn wanted(
    config: &Value,
    data: &Path,
    image_user: impl Fn(&str) -> Result<String>,
    image_file: impl Fn(&str, &str) -> Result<String>,
) -> Result<Owners> {
    let mut owners: BTreeMap<PathBuf, (Owner, &str)> = BTreeMap::new();
    let mut user_cache: std::collections::HashMap<String, String> =
        std::collections::HashMap::new();
    let mut file_cache: std::collections::HashMap<(String, String), String> =
        std::collections::HashMap::new();
    for (name, service) in config["services"].as_object().into_iter().flatten() {
        let mounts: Vec<PathBuf> = service["volumes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|volume| volume["type"].as_str() == Some("bind"))
            .filter_map(|volume| file::plain_within(data, Path::new(volume["source"].as_str()?)))
            .map(Path::to_path_buf)
            .collect();
        if mounts.is_empty() {
            continue;
        }
        let image = service["image"]
            .as_str()
            .with_context(|| format!("{name} names no image"))?;
        let user = match service["user"].as_str() {
            Some(user) => user.to_owned(),
            None => match user_cache.get(image) {
                Some(cached) => cached.clone(),
                None => {
                    let fetched = image_user(image)?;
                    user_cache.insert(image.to_owned(), fetched.clone());
                    fetched
                }
            },
        };
        let Some(owner) = resolve(&user, |path| {
            let key = (image.to_owned(), path.to_owned());
            if let Some(cached) = file_cache.get(&key) {
                return Ok(cached.clone());
            }
            let fetched = image_file(image, path)?;
            file_cache.insert(key, fetched.clone());
            Ok(fetched)
        })
        .with_context(|| format!("finding the ids of {name}'s user {user}"))?
        else {
            continue;
        };
        for mount in mounts {
            match owners.entry(mount) {
                Entry::Vacant(entry) => {
                    entry.insert((owner, name));
                }
                Entry::Occupied(entry) if entry.get().0 != owner => bail!(
                    "{} and {name} run as different users and both mount {}",
                    entry.get().1,
                    data.join(entry.key()).display()
                ),
                Entry::Occupied(_) => {}
            }
        }
    }
    Ok(owners
        .into_iter()
        .map(|(mount, (owner, _))| (mount, owner))
        .collect())
}

#[cfg(test)]
#[path = "../../tests/services/owner.rs"]
mod tests;
