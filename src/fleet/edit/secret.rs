use crate::{
    fleet::{self, Fleet, Here, homes, machines::Machines, sync},
    secrets::{self, AGE},
    services::{SECRETS, SERVICE_TOML, SERVICES},
    system::host,
    trust,
    util::file,
    util::prompt::Prompt,
};
use anyhow::{Context, Result, bail};
use std::{
    fs,
    path::{Path, PathBuf},
};

struct Wanted {
    type_name: String,
    service: String,
    name: String,
}

impl Wanted {
    fn parse(service: &str, name: &str, own_type: &str) -> Result<Wanted> {
        let (type_name, service) = service.split_once('/').unwrap_or((own_type, service));
        for part in [type_name, service, name] {
            host::check(part)?;
        }
        Ok(Wanted {
            type_name: type_name.to_owned(),
            service: service.to_owned(),
            name: name.to_owned(),
        })
    }

    fn parse_all(services: &[String], name: &str, own_type: &str) -> Result<Vec<Wanted>> {
        let mut all: Vec<Wanted> = Vec::new();
        for service in services {
            let wanted = Wanted::parse(service, name, own_type)?;
            if all.iter().any(|known| known.shown() == wanted.shown()) {
                bail!("{} is named twice", wanted.shown());
            }
            all.push(wanted);
        }
        Ok(all)
    }

    fn shown(&self) -> String {
        format!("{}/{}", self.type_name, self.service)
    }

    fn path(&self, fleet: &Fleet) -> Result<PathBuf> {
        let dir = fleet::type_dir(&fleet.dir, &self.type_name)
            .join(SERVICES)
            .join(&self.service);
        if !dir.join(SERVICE_TOML).is_file() {
            bail!("the fleet has no service {}", self.shown());
        }
        Ok(dir.join(SECRETS).join(format!("{}{AGE}", self.name)))
    }
}

pub fn run(services: &[String], name: &str) -> Result<()> {
    let dir = Path::new(sync::CURRENT);
    let machine = Here::load()?.machine(&Machines::load(dir)?)?;
    let wanted = Wanted::parse_all(services, name, &machine.device_type)?;
    let shown: Vec<String> = wanted.iter().map(Wanted::shown).collect();
    let message = format!("Set {name} of {}", shown.join(", "));
    trust::commit::edit_fleet(&message, |fleet, prompt| match &wanted[..] {
        [one] => set(fleet, one, prompt),
        several => share(fleet, several, name, prompt),
    })
    .map(drop)
}

fn read_value(name: &str, prompt: &mut Prompt) -> Result<String> {
    let value = prompt.hidden(&format!("{name}'s value"))?;
    if value.is_empty() {
        bail!("{name} stays as it was, since the value is empty");
    }
    Ok(value)
}

fn set(fleet: &Fleet, wanted: &Wanted, prompt: &mut Prompt) -> Result<()> {
    let path = wanted.path(fleet)?;
    let value = read_value(&wanted.name, prompt)?;
    let file: PathBuf = match is_link(&path) {
        true => {
            trust::Readers::new(prompt).approve(fleet, &path)?;
            homes::target(&fleet.dir, &path)?
        }
        false => path.clone(),
    };
    let sealed = secrets::encrypt_for(&trust::sealed_list(fleet, &path)?, value.as_bytes())?;
    file::write(&file, &sealed, 0o644)
}

fn share(fleet: &Fleet, wanted: &[Wanted], name: &str, prompt: &mut Prompt) -> Result<()> {
    let paths = wanted
        .iter()
        .map(|one| one.path(fleet))
        .collect::<Result<Vec<_>>>()?;
    let rel = Path::new(homes::SHARED)
        .join(homes::SECRETS)
        .join(format!("{name}{AGE}"));
    let shared = fleet.dir.join(&rel);
    let existed = shared.exists();
    if existed && !prompt.confirm(&format!("{} has a value. Replace it", rel.display()))? {
        bail!("{} stays as it was", rel.display());
    }
    let canonical = existed.then(|| shared.canonicalize()).transpose()?;
    let mut linked = Vec::new();
    for path in &paths {
        if is_link(path) && Some(homes::target(&fleet.dir, path)?) == canonical {
            continue;
        }
        let shown = path.strip_prefix(&fleet.dir).unwrap_or(path).display();
        let question = format!("Replace {shown} with a link to {}", rel.display());
        if fs::symlink_metadata(path).is_ok() && !prompt.confirm(&question)? {
            bail!("{shown} stays as it was");
        }
        linked.push(path);
    }
    let value = read_value(name, prompt)?;
    for path in linked {
        link(&fleet.dir, path, &rel)?;
    }
    let readers = match existed {
        true => {
            trust::Readers::new(prompt).approve(fleet, &paths[0])?;
            homes::owners(&fleet.dir, &paths[0])?
        }
        false => paths
            .iter()
            .map(|path| homes::owner(&fleet.dir, path))
            .collect::<Result<_>>()?,
    };
    let sealed = secrets::encrypt_for(&fleet.sealed(&readers)?, value.as_bytes())?;
    file::write(&shared, &sealed, 0o644)
}

fn link(fleet_dir: &Path, path: &Path, rel: &Path) -> Result<()> {
    let depth = path
        .parent()
        .and_then(|dir| dir.strip_prefix(fleet_dir).ok());
    let mut target: PathBuf = depth
        .into_iter()
        .flat_map(Path::iter)
        .map(|_| "..")
        .collect();
    target.push(rel);
    file::remove_if_found(path)?;
    fs::create_dir_all(path.parent().context("a secret without a folder")?)?;
    std::os::unix::fs::symlink(&target, path).with_context(|| format!("linking {}", path.display()))
}

fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_symlink())
}

#[cfg(test)]
#[path = "../../../tests/fleet/edit/secret.rs"]
mod tests;
