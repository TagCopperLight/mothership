use crate::{
    fleet::Fleet,
    util::{cmd, file, progress},
};
use anyhow::{Context, Result, bail};
use std::{fs, path::Path};

const PENDING: &str = "/var/lib/mothership/restore-pending";
const CONFIG: &str = "/etc/bunker/config.toml";
const FLEET_CONFIG: &str = "bunker/config.toml";
const BINARIES: [&str; 2] = ["/usr/local/bin/bunker", "/usr/bin/bunker"];

pub fn mark_pending() -> Result<()> {
    mark_pending_at(Path::new(PENDING))
}

pub fn is_pending() -> bool {
    Path::new(PENDING).exists()
}

pub fn clear_pending() -> Result<()> {
    clear_pending_at(Path::new(PENDING))
}

fn mark_pending_at(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
    }
    file::write(path, b"", 0o600)
}

fn clear_pending_at(path: &Path) -> Result<()> {
    file::remove_if_found(path).map(drop)
}

pub fn configured(fleet: &Fleet) -> bool {
    fleet.etc.contains(Path::new(FLEET_CONFIG)) || Path::new(CONFIG).is_file()
}

pub fn is_bunker_timer(unit: &str) -> bool {
    unit.starts_with("bunker") && unit.ends_with(".timer")
}

fn binary() -> Option<&'static Path> {
    BINARIES.iter().map(Path::new).find(|path| path.is_file())
}

pub fn run() -> Result<()> {
    if !Path::new(CONFIG).is_file() {
        return Ok(());
    }
    let Some(bunker) = binary() else {
        bail!(
            "{CONFIG} is present, and bunker isn't installed in /usr/local/bin or /usr/bin: \
             install bunker or run `sudo mothership install --skip-restore`"
        );
    };
    progress::now("restoring data with bunker");
    cmd::root(
        bunker.to_str().expect("static path is utf-8"),
        &["restore", "--all"],
    )
    .context(
        "bunker restore --all failed: services are still stopped so nothing starts empty. Fix the \
         error above and run `sudo mothership install` again, or pass --skip-restore to start \
         without restoring",
    )
}

#[cfg(test)]
#[path = "../../tests/install/restore.rs"]
mod tests;
