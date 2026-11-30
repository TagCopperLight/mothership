use crate::{
    fleet::{self, MANIFEST, Manifest, Pin},
    release,
    util::{file, hash, http},
};
use anyhow::{Context, Result};
use std::{env, fs, os::unix::process::CommandExt, path::Path, process::Command};

pub const BINARY: &str = "/usr/local/bin/mothership";
const REPO: &str = "TagCopperLight/mothership";

fn sha256<'a>(pin: &Pin<'a>) -> Result<&'a str> {
    let arch = env::consts::ARCH;
    pin.sha256
        .get(arch)
        .map(String::as_str)
        .with_context(|| format!("the fleet's {MANIFEST} names no mothership binary for {arch}"))
}

pub enum Outcome {
    Current,
    Declined,
}

pub fn follow_fleet(approve: &mut dyn FnMut() -> Result<bool>) -> Result<Outcome> {
    let manifest = Manifest::read(Path::new(fleet::sync::CURRENT))?;
    let Some(pin) = manifest.pin() else {
        return Ok(Outcome::Current);
    };
    let installed =
        hash::sha256_file(Path::new(BINARY)).with_context(|| format!("reading {BINARY}"))?;
    let wanted = sha256(&pin)?;
    if installed.as_deref() == Some(wanted) {
        return Ok(Outcome::Current);
    }
    println!("The fleet runs mothership {}.", pin.version);
    if !approve()? {
        return Ok(Outcome::Declined);
    }
    let restart = running_installed()?;
    file::write(Path::new(BINARY), &download(pin.version, wanted)?, 0o755)?;
    if restart {
        let error = Command::new(BINARY).args(env::args_os().skip(1)).exec();
        return Err(error).with_context(|| format!("starting {BINARY}"));
    }
    Ok(Outcome::Current)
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
