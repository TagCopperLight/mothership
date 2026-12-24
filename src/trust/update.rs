use crate::{
    fleet::{self, MANIFEST, Manifest, Pin},
    release,
    util::{file, hash, http, progress},
};
use anyhow::{Context, Result};
use std::{env, fs, os::unix::process::CommandExt, path::Path, process::Command};

pub const BINARY: &str = "/usr/local/bin/mothership";
const REPO: &str = "TagCopperLight/mothership";
const UPDATED: &str = "MOTHERSHIP_UPDATED";

fn sha256<'a>(pin: &Pin<'a>) -> Result<&'a str> {
    let arch = env::consts::ARCH;
    pin.sha256
        .get(arch)
        .map(String::as_str)
        .with_context(|| format!("the fleet's {MANIFEST} names no mothership binary for {arch}"))
}

pub enum Outcome {
    Current,
    Updated(String),
    Declined,
}

pub fn follow_fleet(approve: &mut dyn FnMut(&str) -> Result<bool>) -> Result<Outcome> {
    let manifest = Manifest::read(Path::new(fleet::sync::CURRENT))?;
    let Some(pin) = manifest.pin() else {
        return Ok(Outcome::Current);
    };
    let installed =
        hash::sha256_file(Path::new(BINARY)).with_context(|| format!("reading {BINARY}"))?;
    let wanted = sha256(&pin)?;
    if installed.as_deref() == Some(wanted) {
        return Ok(match env::var(UPDATED) {
            Ok(version) => Outcome::Updated(version),
            Err(_) => Outcome::Current,
        });
    }
    if !approve(pin.version)? {
        return Ok(Outcome::Declined);
    }
    let restart = running_installed()?;
    let task = progress::start("mothership", format!("downloading {}", pin.version));
    file::write(Path::new(BINARY), &download(pin.version, wanted)?, 0o755)?;
    task.done(format!("updated to {}", pin.version));
    if restart {
        let error = Command::new(BINARY)
            .args(env::args_os().skip(1))
            .env(UPDATED, pin.version)
            .exec();
        return Err(error).with_context(|| format!("starting {BINARY}"));
    }
    Ok(Outcome::Updated(pin.version.to_string()))
}

fn download(version: &str, sha256: &str) -> Result<Vec<u8>> {
    let asset = format!("mothership-{}", env::consts::ARCH);
    release::fetch(
        &http::download,
        &release::url(REPO, version, &asset),
        sha256,
    )
}

fn running_installed() -> Result<bool> {
    let installed =
        file::if_found(fs::canonicalize(BINARY)).with_context(|| format!("reading {BINARY}"))?;
    Ok(installed == Some(env::current_exe()?))
}

#[cfg(test)]
#[path = "../../tests/trust/update.rs"]
mod tests;
