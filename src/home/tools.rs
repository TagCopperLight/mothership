use crate::{
    fleet::{Installer, Manager, Tool},
    system::user::{self, User},
    util::cmd::{self, As},
};
use anyhow::Result;
use std::{fs, os::unix::fs::PermissionsExt, path::Path};

pub fn install(user: &User, manager: Manager, tool: &Tool) -> Result<()> {
    let spec = spec(manager, tool);
    let spec: Vec<&str> = spec.iter().map(String::as_str).collect();
    let who = As::User(user);
    match manager {
        Manager::Cargo => cmd::run(who, "cargo", &[&["install"], &spec[..]].concat()),
        Manager::Uv => cmd::run(who, "uv", &[&["tool", "install"], &spec[..]].concat()),
        Manager::Bun => cmd::run(who, &bun(user), &[&["add", "--global"], &spec[..]].concat()),
    }
}

pub fn uninstall(user: &User, manager: Manager, name: &str) -> Result<()> {
    let who = As::User(user);
    match manager {
        Manager::Cargo => cmd::run(who, "cargo", &["uninstall", name]),
        Manager::Uv => cmd::run(who, "uv", &["tool", "uninstall", name]),
        Manager::Bun => cmd::run(who, &bun(user), &["remove", "--global", name]),
    }
}

pub fn run_installer(user: &User, installer: &Installer) -> Result<()> {
    cmd::run(As::User(user), "sh", &["-c", &installer.run])
}

const BUN: &str = ".bun/bin/bun";
pub const BUN_GLOBALS: &str = ".bun/install/global/package.json";
const USER_BINS: [&str; 3] = [".cargo/bin", ".local/bin", ".bun/bin"];

fn executable(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

pub fn has(user: &User, manager: Manager) -> bool {
    match manager {
        Manager::Bun => user
            .with_rights(|| Ok(user.home.join(BUN).exists()))
            .unwrap_or(false),
        _ => {
            let name = manager.name();
            if user::SYSTEM_PATH
                .split(':')
                .any(|dir| executable(&Path::new(dir).join(name)))
            {
                return true;
            }
            user.with_rights(|| {
                Ok(USER_BINS
                    .iter()
                    .any(|bin| executable(&user.home.join(bin).join(name))))
            })
            .unwrap_or(false)
        }
    }
}

fn spec(manager: Manager, tool: &Tool) -> Vec<String> {
    let Tool::Git(tool) = tool else {
        return vec![tool.name().to_owned()];
    };
    let name = &tool.name;
    match (manager, &tool.branch) {
        (Manager::Cargo, None) => vec!["--git".into(), tool.git.clone(), name.clone()],
        (Manager::Cargo, Some(branch)) => vec![
            "--git".into(),
            tool.git.clone(),
            "--branch".into(),
            branch.clone(),
            name.clone(),
        ],
        (Manager::Uv, None) => vec![format!("{name} @ git+{}", tool.git)],
        (Manager::Uv, Some(branch)) => vec![format!("{name} @ git+{}@{branch}", tool.git)],
        (Manager::Bun, None) => vec![format!("git+{}", tool.git)],
        (Manager::Bun, Some(branch)) => vec![format!("git+{}#{branch}", tool.git)],
    }
}

fn bun(user: &User) -> String {
    user.home.join(BUN).to_string_lossy().into_owned()
}

#[cfg(test)]
#[path = "../../tests/home/tools.rs"]
mod tests;
