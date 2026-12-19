use crate::{
    system::user::User,
    util::{cmd, file, walk},
};
use anyhow::{Context, Result, bail};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

pub const SYSTEM_DIRS: [&str; 3] = [
    "/etc/systemd/system",
    "/run/systemd/system",
    "/usr/lib/systemd/system",
];
pub const USER_DIRS: [&str; 3] = [
    "/etc/systemd/user",
    "/run/systemd/user",
    "/usr/lib/systemd/user",
];
pub const HOME_UNITS: &str = ".config/systemd/user";
const DEPENDENCY_DIRS: [&str; 3] = [".wants", ".requires", ".upholds"];
const MAX_ALIASES: usize = 16;

pub fn paths(dirs: &[&str]) -> Vec<PathBuf> {
    dirs.iter().map(PathBuf::from).collect()
}

pub struct Enablement {
    pub link: PathBuf,
    pub unit: String,
}

pub fn enablements(dirs: &[&PathBuf]) -> Result<Vec<Enablement>> {
    let mut found = Vec::new();
    for dir in dirs {
        for path in walk::children(dir)? {
            if is_dependency_dir(&path) {
                for link in walk::children(&path)? {
                    if target(&link)?.is_some()
                        && let Some(unit) = name(&link)
                    {
                        found.push(Enablement { link, unit });
                    }
                }
            } else if let Some(unit) = alias(&path)? {
                found.push(Enablement { link: path, unit });
            }
        }
    }
    Ok(found)
}

pub fn enabled(dirs: &[&PathBuf], unit_dirs: &[PathBuf]) -> Result<BTreeSet<String>> {
    enablements(dirs)?
        .into_iter()
        .map(|enablement| real_name(&enablement.unit, unit_dirs))
        .collect()
}

fn target(link: &Path) -> Result<Option<String>> {
    let target = match fs::read_link(link) {
        Ok(target) => target,
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::InvalidInput | std::io::ErrorKind::NotFound
            ) =>
        {
            return Ok(None);
        }
        Err(e) => return Err(e).with_context(|| format!("reading {}", link.display())),
    };
    Ok(if is_mask(&target) {
        None
    } else {
        name(&target)
    })
}

fn alias(path: &Path) -> Result<Option<String>> {
    Ok(target(path)?.filter(|unit| name(path).as_ref() != Some(unit)))
}

fn is_mask(target: &Path) -> bool {
    target == Path::new("/dev/null")
}

fn name(path: &Path) -> Option<String> {
    Some(path.file_name()?.to_string_lossy().into_owned())
}

fn is_dependency_dir(path: &Path) -> bool {
    path.is_dir() && is_dependency_name(path)
}

fn is_dependency_name(path: &Path) -> bool {
    name(path).is_some_and(|name| DEPENDENCY_DIRS.iter().any(|s| name.ends_with(s)))
}

pub fn is_enablement(path: &Path) -> bool {
    let in_unit_dir = path
        .parent()
        .is_some_and(|dir| dir == Path::new(SYSTEM_DIRS[0]) || dir.ends_with(HOME_UNITS));
    if !in_unit_dir {
        return false;
    }
    if is_dependency_name(path) {
        return true;
    }
    fs::read_link(path).is_ok_and(|target| {
        !is_mask(&target)
            && target
                .file_name()
                .is_some_and(|t| Some(t) != path.file_name())
    })
}

pub fn changed_timers(changed: &[&Path]) -> Vec<String> {
    let timers: BTreeSet<String> = changed
        .iter()
        .filter_map(|path| path.strip_prefix(SYSTEM_DIRS[0]).ok())
        .filter_map(|rel| rel.components().next())
        .map(|first| first.as_os_str().to_string_lossy())
        .map(|name| name.strip_suffix(".d").unwrap_or(&name).to_owned())
        .filter(|name| name.ends_with(".timer"))
        .collect();
    timers.into_iter().collect()
}

pub fn unit_file(unit: &str, unit_dirs: &[PathBuf]) -> Option<PathBuf> {
    let template = instance(unit).map(|(template, _)| template);
    [Some(unit.to_owned()), template]
        .into_iter()
        .flatten()
        .flat_map(|name| unit_dirs.iter().map(move |d| d.join(&name)))
        .find(|p| p.exists())
}

pub fn real_name(unit: &str, unit_dirs: &[PathBuf]) -> Result<String> {
    let mut name = unit.to_owned();
    for _ in 0..MAX_ALIASES {
        let Some(path) = first_present(&name, unit_dirs)? else {
            return Ok(name);
        };
        match alias(&path)? {
            Some(next) => name = next,
            None => return Ok(name),
        }
    }
    bail!("{unit} is an alias of an alias, {MAX_ALIASES} times over")
}

fn first_present(unit: &str, unit_dirs: &[PathBuf]) -> Result<Option<PathBuf>> {
    for dir in unit_dirs {
        let path = dir.join(unit);
        let found = file::if_found(fs::symlink_metadata(&path))
            .with_context(|| format!("reading {}", path.display()))?;
        if found.is_some() {
            return Ok(Some(path));
        }
    }
    Ok(None)
}

pub fn instance(unit: &str) -> Option<(String, &str)> {
    let (name, rest) = unit.split_once('@')?;
    let (instance, suffix) = rest.rsplit_once('.')?;
    (!instance.is_empty()).then(|| (format!("{name}@.{suffix}"), instance))
}

pub fn install_values(unit: &str, unit_dirs: &[PathBuf], key: &str) -> Result<Vec<String>> {
    let Some(path) = unit_file(unit, unit_dirs) else {
        return Ok(Vec::new());
    };
    let bytes = file::read(&path)?.with_context(|| format!("{} vanished", path.display()))?;
    let text = String::from_utf8_lossy(&bytes);
    let mut install = false;
    let mut values = Vec::new();
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            install = line == "[Install]";
        } else if install
            && let Some((name, value)) = line.split_once('=')
            && name.trim() == key
        {
            values.push(value.trim().to_owned());
        }
    }
    Ok(values)
}

const EXEC: [&str; 3] = ["ExecStart", "ExecStartPre", "ExecStartPost"];

#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    pub unit: String,
    pub active: String,
    pub restarts: u64,
    pub programs: Vec<PathBuf>,
}

impl Shown {
    pub fn running(&self) -> bool {
        matches!(self.active.as_str(), "active" | "reloading" | "activating")
    }
}

pub fn show(units: &[&str]) -> Result<Vec<Shown>> {
    show_with(&[], units)
}

pub fn show_user(user: &User, units: &[&str]) -> Result<Vec<Shown>> {
    if units.is_empty() || !user_running(user)? {
        return Ok(Vec::new());
    }
    let machine = format!("{}@", user.name);
    show_with(&["--user", "--machine", &machine], units)
}

fn show_with(scope: &[&str], units: &[&str]) -> Result<Vec<Shown>> {
    if units.is_empty() {
        return Ok(Vec::new());
    }
    let properties = format!("--property=Id,ActiveState,NRestarts,{}", EXEC.join(","));
    let args = [scope, &["show", &properties, "--"][..], units].concat();
    parse_show(&cmd::stdout(cmd::As::Root, "systemctl", &args)?)
}

fn user_running(user: &User) -> Result<bool> {
    let unit = format!("user@{}.service", user.uid);
    let out = cmd::stdout(
        cmd::As::Root,
        "systemctl",
        &["show", "--property=ActiveState", "--", unit.as_str()],
    )?;
    Ok(out.lines().any(|line| line == "ActiveState=active"))
}

pub fn restart(units: &[&str]) -> Result<()> {
    cmd::root("systemctl", &[&["restart", "--"][..], units].concat())
}

pub fn restart_user(user: &str, units: &[&str]) -> Result<()> {
    let machine = format!("{user}@");
    cmd::root(
        "systemctl",
        &[
            &["--user", "--machine", &machine, "restart", "--"][..],
            units,
        ]
        .concat(),
    )
}

pub fn parse_show(text: &str) -> Result<Vec<Shown>> {
    let mut found = Vec::new();
    for block in text.split("\n\n").filter(|block| !block.trim().is_empty()) {
        let mut shown = Shown {
            unit: String::new(),
            active: String::new(),
            restarts: 0,
            programs: Vec::new(),
        };
        for line in block.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            match key {
                "Id" => shown.unit = value.to_owned(),
                "ActiveState" => shown.active = value.to_owned(),
                "NRestarts" => {
                    shown.restarts = value
                        .parse()
                        .with_context(|| format!("NRestarts={value} isn't a count"))?
                }
                _ if EXEC.contains(&key) => shown.programs.extend(
                    value
                        .split("path=")
                        .skip(1)
                        .filter_map(|rest| rest.split([' ', ';']).next())
                        .map(PathBuf::from),
                ),
                _ => {}
            }
        }
        found.push(shown);
    }
    Ok(found)
}

#[cfg(test)]
#[path = "../../tests/system/systemd.rs"]
mod tests;
