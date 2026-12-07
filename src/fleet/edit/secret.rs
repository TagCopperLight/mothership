use crate::{
    fleet::{self, Fleet, Here, homes, machines::Machines, sync},
    secrets::{self, AGE},
    services::{SECRETS, SERVICE_TOML, SERVICES},
    system::host,
    trust,
    util::file,
    util::prompt::Prompt,
};
use anyhow::{Result, bail};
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

pub fn run(service: &str, name: &str) -> Result<()> {
    let dir = Path::new(sync::CURRENT);
    let machine = Here::load()?.machine(&Machines::load(dir)?)?;
    let wanted = Wanted::parse(service, name, &machine.device_type)?;
    let message = format!("Set {} of {}", wanted.name, wanted.shown());
    trust::commit::edit_fleet(&message, |fleet, prompt| set(fleet, &wanted, prompt)).map(drop)
}

fn set(fleet: &Fleet, wanted: &Wanted, prompt: &mut Prompt) -> Result<()> {
    let path = wanted.path(fleet)?;
    let value = prompt.hidden(&format!("{}'s value", wanted.name))?;
    if value.is_empty() {
        bail!("{} stays as it was, since the value is empty", wanted.name);
    }
    let file: PathBuf = match fs::symlink_metadata(&path).is_ok_and(|m| m.is_symlink()) {
        true => {
            trust::Readers::new(prompt).approve(fleet, &path)?;
            homes::target(&fleet.dir, &path)?
        }
        false => path.clone(),
    };
    let sealed = secrets::encrypt_for(&trust::sealed_list(fleet, &path)?, value.as_bytes())?;
    file::write(&file, &sealed, 0o644)
}

#[cfg(test)]
#[path = "../../../tests/fleet/edit/secret.rs"]
mod tests;
