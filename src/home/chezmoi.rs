use crate::{
    home::snapshot::Snapshot,
    secrets,
    system::user::{self, User},
    util::cmd::{self, As},
    util::file,
};
use anyhow::{Context, Result, bail};
use std::{
    ffi::OsStr,
    fs,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::Command,
};
use tempfile::TempDir;

pub fn managed(user: &User, include: &str) -> Result<Vec<PathBuf>> {
    let args = ["managed", "--include", include, "--path-style", "absolute"];
    lines(&cmd::bytes(As::User(user), "chezmoi", &args)?)
        .map(|line| in_home(user, line))
        .collect()
}

pub fn manages(user: &User, target: &Path) -> Result<bool> {
    let args = [
        OsStr::new("managed"),
        OsStr::new("--path-style"),
        OsStr::new("absolute"),
        target.as_os_str(),
    ];
    let out = cmd::bytes(As::User(user), "chezmoi", &args)?;
    Ok(lines(&out).any(|line| line == target))
}

fn lines(out: &[u8]) -> impl Iterator<Item = &Path> {
    out.split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| Path::new(OsStr::from_bytes(line)))
}

pub fn in_home(user: &User, path: &Path) -> Result<PathBuf> {
    if file::plain_within(&user.home, path).is_none() {
        bail!(
            "chezmoi named {}, which isn't a plain path in {}",
            path.display(),
            user.home.display()
        );
    }
    Ok(path.to_path_buf())
}

#[derive(Clone)]
pub struct ChezmoiConfig {
    pub source: PathBuf,
    pub identity: PathBuf,
    pub recipients: PathBuf,
    pub machine: String,
    pub profile: String,
    pub user: String,
    pub hardware: Vec<String>,
    pub options: Vec<String>,
    pub logins: Option<Vec<String>>,
}

pub struct EtcTemplate<'a> {
    pub source: &'a Path,
    pub key: Option<&'a age::x25519::Identity>,
    pub machine: &'a str,
    pub profile: &'a str,
    pub hardware: &'a [String],
    pub options: &'a [String],
}

pub fn execute_template(ctx: &EtcTemplate, template: &str) -> Result<Vec<u8>> {
    let dir = TempDir::new()?;
    let mut table = serde_json::json!({
        "sourceDir": ctx.source,
        "data": {
            "machine": ctx.machine,
            "profile": ctx.profile,
            "hardware": ctx.hardware,
            "options": ctx.options,
        },
    });
    if let Some(key) = ctx.key {
        let identity = dir.path().join("key.txt");
        secrets::write_key(&identity, key)?;
        table["encryption"] = serde_json::json!("age");
        table["age"] = serde_json::json!({
            "useBuiltin": true,
            "identity": identity,
        });
    }
    let config_path = dir.path().join("chezmoi.toml");
    fs::write(&config_path, toml::to_string(&table)?)?;
    let template_path = dir.path().join("template.tmpl");
    fs::write(&template_path, template)?;
    let args = [
        OsStr::new("execute-template"),
        OsStr::new("--file"),
        template_path.as_os_str(),
    ];
    let mut command = Command::new("chezmoi");
    command
        .arg("--config")
        .arg(&config_path)
        .arg("--persistent-state")
        .arg(dir.path().join("state.boltdb"))
        .arg("--cache")
        .arg(dir.path().join("cache"))
        .args(args)
        .env_clear()
        .envs([
            ("PATH", user::SYSTEM_PATH),
            ("LANG", "C.UTF-8"),
            ("GIT_CONFIG_GLOBAL", "/dev/null"),
        ])
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path().join("config"))
        .env("XDG_CACHE_HOME", dir.path().join("cache"))
        .env("XDG_DATA_HOME", dir.path().join("data"))
        .env("XDG_STATE_HOME", dir.path().join("state"));
    let out = cmd::output(command, "chezmoi", &args)?;
    dir.close().context("removing chezmoi's temporary folder")?;
    Ok(out)
}

#[derive(Clone)]
pub struct Root {
    user: User,
    config: ChezmoiConfig,
}

impl Root {
    pub fn new(user: &User, config: ChezmoiConfig) -> Root {
        Root {
            user: user.clone(),
            config,
        }
    }

    pub fn user(&self) -> &User {
        &self.user
    }

    pub fn source_path(&self, target: &Path) -> Result<PathBuf> {
        let empty = Snapshot::take(&self.user, &[])?;
        let out = self.output(&empty, &[OsStr::new("source-path"), target.as_os_str()])?;
        let source = Path::new(OsStr::from_bytes(out.trim_ascii_end())).to_path_buf();
        if file::plain_within(&self.config.source, &source).is_none() {
            bail!(
                "chezmoi put {} outside {}",
                target.display(),
                self.config.source.display()
            );
        }
        Ok(source)
    }

    pub fn output<S: AsRef<OsStr>>(&self, snapshot: &Snapshot, args: &[S]) -> Result<Vec<u8>> {
        let (command, run) = self.command(None, snapshot, args)?;
        let out = cmd::output(command, "chezmoi", args)?;
        run.close()?;
        Ok(out)
    }

    pub fn run_plain<S: AsRef<OsStr>>(&self, snapshot: &Snapshot, args: &[S]) -> Result<()> {
        let (command, run) = self.command(None, snapshot, args)?;
        cmd::output(command, "chezmoi", args)?;
        run.finish(&self.user)
    }

    pub fn run<S: AsRef<OsStr>>(
        &self,
        recipients: &[String],
        snapshot: &Snapshot,
        args: &[S],
    ) -> Result<()> {
        let (command, run) = self.command(Some(recipients), snapshot, args)?;
        cmd::status(command, "chezmoi", args)?;
        run.finish(&self.user)
    }

    fn command<S: AsRef<OsStr>>(
        &self,
        recipients: Option<&[String]>,
        snapshot: &Snapshot,
        args: &[S],
    ) -> Result<(Command, Run)> {
        let dir = TempDir::new()?;
        let mut config = ChezmoiConfig {
            identity: dir.path().join("key.txt"),
            ..self.config.clone()
        };
        if let Some(key) = secrets::user_key(&self.user)? {
            secrets::write_key(&config.identity, &key)?;
        }
        if let Some(list) = recipients {
            config.recipients = dir.path().join("recipients.txt");
            fs::write(&config.recipients, secrets::list_text(list))?;
        }
        let config_path = dir.path().join("chezmoi.toml");
        fs::write(&config_path, config_text(&config)?)?;
        let state = dir.path().join("state.boltdb");
        if let Some(bytes) = self.user.read(&self.user.home.join(STATE))? {
            fs::write(&state, bytes)?;
        }
        let home = self.user.home.to_string_lossy().into_owned();
        let mut command = Command::new("unshare");
        command
            .args(["--mount", "--propagation", "private", "--", "sh", "-c"])
            .arg("mount --bind \"$1\" \"$2\" && shift 2 && exec \"$@\"")
            .arg("sh")
            .arg(snapshot.home())
            .args([&home, "chezmoi", "--config"])
            .arg(&config_path)
            .arg("--persistent-state")
            .arg(&state)
            .arg("--cache")
            .arg(dir.path().join("cache"))
            .args(["--destination", &home])
            .args(args)
            .env_clear()
            .envs([
                ("HOME", home.as_str()),
                ("PATH", user::SYSTEM_PATH),
                ("LANG", "C.UTF-8"),
                ("GIT_CONFIG_GLOBAL", "/dev/null"),
            ])
            .env("XDG_CONFIG_HOME", dir.path().join("config"))
            .env("XDG_CACHE_HOME", dir.path().join("cache"))
            .env("XDG_DATA_HOME", dir.path().join("data"))
            .env("XDG_STATE_HOME", dir.path().join("state"));
        Ok((command, Run { dir, state }))
    }
}

struct Run {
    dir: TempDir,
    state: PathBuf,
}

impl Run {
    fn close(self) -> Result<()> {
        self.dir
            .close()
            .context("removing chezmoi's temporary folder")
    }

    fn finish(self, user: &User) -> Result<()> {
        if self.state.exists() {
            user.write(&user.home.join(STATE), &fs::read(&self.state)?)?;
        }
        self.close()
    }
}

pub fn init(user: &User, config: &ChezmoiConfig) -> Result<()> {
    user.write(&user.home.join(CONFIG), config_text(config)?.as_bytes())
}

pub fn config_text_for(config: &ChezmoiConfig) -> Result<String> {
    config_text(config)
}

fn config_text(config: &ChezmoiConfig) -> Result<String> {
    let mut data = serde_json::json!({
        "machine": config.machine,
        "profile": config.profile,
        "user": config.user,
        "hardware": config.hardware,
        "options": config.options,
    });
    if let Some(keys) = &config.logins {
        data["authorized_keys"] = serde_json::json!(keys);
    }
    Ok(toml::to_string(&serde_json::json!({
        "sourceDir": config.source,
        "encryption": "age",
        "age": {
            "useBuiltin": true,
            "identity": config.identity,
            "recipientsFile": config.recipients,
        },
        "data": data,
    }))?)
}

const ATTRIBUTES: [&str; 11] = [
    "create_",
    "modify_",
    "remove_",
    ENCRYPTED,
    PRIVATE,
    "readonly_",
    "empty_",
    "executable_",
    "exact_",
    "external_",
    "symlink_",
];

#[derive(Debug, PartialEq)]
pub struct Target {
    pub path: PathBuf,
    pub encrypted: bool,
    pub private: bool,
}

pub fn target_of(source: &Path) -> Target {
    let mut path = PathBuf::new();
    let mut encrypted = false;
    let mut private = false;
    let mut iter = source.iter().peekable();
    while let Some(part) = iter.next() {
        let lossy = part.to_string_lossy();
        let mut name = lossy.as_ref();
        private = false;
        while let Some(rest) = ATTRIBUTES.iter().find_map(|a| name.strip_prefix(a)) {
            encrypted |= name.starts_with(ENCRYPTED);
            private |= name.starts_with(PRIVATE);
            name = rest;
        }
        let is_last = iter.peek().is_none();
        if is_last {
            while let Some(rest) = name
                .strip_suffix(secrets::AGE)
                .or_else(|| name.strip_suffix(TEMPLATE))
            {
                name = rest;
            }
        }
        match name.strip_prefix("dot_") {
            Some(rest) => path.push(format!(".{rest}")),
            None => path.push(name),
        }
    }
    Target {
        path,
        encrypted,
        private,
    }
}

const CONFIG: &str = ".config/chezmoi/chezmoi.toml";
const STATE: &str = ".config/chezmoi/chezmoistate.boltdb";
pub const ENCRYPTED: &str = "encrypted_";
const PRIVATE: &str = "private_";
pub const TEMPLATE: &str = ".tmpl";

#[cfg(test)]
#[path = "../../tests/home/chezmoi.rs"]
mod tests;
