use crate::{
    home::{chezmoi, dconf},
    package::{self},
    secrets::{self, Keys, Recipient, Storage},
    services,
    sync::ignore::Ignore,
    sync::kind::Level,
    system::hardware::{self, Hardware},
    system::user::{self, User},
    util::file,
    util::style,
    util::walk,
};
use anyhow::{Context, Result, bail};
use serde::de;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    ops::Deref,
    os::unix::fs::PermissionsExt,
    path::{Component, Path, PathBuf},
};

pub mod checkout;
mod config;
pub mod credentials;
pub mod edit;
pub mod git;
pub mod homes;
mod logins;
pub mod machines;
mod manifest;
mod recipients;
pub mod stage;
pub mod sync;

pub use manifest::{Applying, MANIFEST, Manifest, Pin};

use config::Block;
pub use config::{
    GitTool, Here, Installer, MACHINE, Machine, Manager, Mode, System, Tool, Tools, UserConfig,
};
use homes::Reader;
use machines::Machines;

pub struct Repo {
    pub dir: PathBuf,
    pub type_name: String,
    pub type_dir: PathBuf,
    pub system: System,
    pub blocks: Vec<Table>,
    pub etc: BTreeSet<PathBuf>,
    pub etc_elsewhere: BTreeSet<PathBuf>,
    etc_layers: BTreeMap<PathBuf, String>,
    pub secret_etc: BTreeSet<PathBuf>,
    pub ignore: Ignore,
    pub profiles: Vec<Profile>,
    pub recovery: Option<Recipient>,
    pub services: Vec<services::Service>,
    pub probe_host: Option<String>,
    pub applying: Applying,
    pub machines: Machines,
}

pub struct Fleet {
    pub repo: Repo,
    pub name: String,
    pub machine: Machine,
    pub members: Vec<Member>,
    admin: User,
    keys: Keys,
    root_keys: Keys,
    etc_open: bool,
}

impl Deref for Fleet {
    type Target = Repo;

    fn deref(&self) -> &Repo {
        &self.repo
    }
}

#[derive(Clone)]
pub enum Table {
    Top,
    Hardware(String),
    Option(String),
}

impl Table {
    pub fn path(&self) -> Vec<&str> {
        match self {
            Table::Top => Vec::new(),
            Table::Hardware(name) => vec!["hardware", name],
            Table::Option(name) => vec!["options", name],
        }
    }
}

#[derive(Clone)]
pub struct Profile {
    pub name: String,
    pub dir: PathBuf,
    pub config: UserConfig,
    pub logins: Option<Vec<String>>,
    pub ignore: Ignore,
    pub dconf: dconf::Entries,
}

pub struct Member {
    pub profile: Profile,
    pub chezmoi: bool,
    pub open: bool,
    user: User,
}

impl Deref for Member {
    type Target = Profile;

    fn deref(&self) -> &Profile {
        &self.profile
    }
}

pub const TYPES: &str = "types";
pub const LAYERS: &str = "layers";
pub const SYSTEM_TOML: &str = "system.toml";
pub const USER_TOML: &str = "user.toml";
pub const ETC_DIR: &str = "etc";
const IGNORE: &str = "ignore.txt";
pub const USERS: &str = "users";

impl Fleet {
    pub fn load() -> Result<Self> {
        Fleet::load_at(Path::new(sync::CURRENT))
    }

    pub fn load_at(dir: &Path) -> Result<Self> {
        let here = Here::load()?;
        let machine = here.machine(&Machines::load(dir)?)?;
        let admin = checkout::admin()?;
        let repo = Repo::for_machine(dir.to_path_buf(), &machine)?;
        let mut keys = Keys::default();
        let mut root_keys = Keys::default();
        let etc_open = match secrets::root_key()? {
            Some(key) => {
                let open = repo.opens(&Reader::Root(repo.type_name.clone()), &key);
                root_keys.push(key.clone());
                keys.push(key);
                open
            }
            None => false,
        };
        let mut members = Vec::new();
        for profile in &repo.profiles {
            let Some(user) = user::by_name(&profile.name)? else {
                continue;
            };
            let open = match secrets::user_key(&user) {
                Ok(Some(key)) => {
                    let open = repo.opens(&repo.reader(profile), &key);
                    keys.push(key);
                    open
                }
                Ok(None) => false,
                Err(e) => {
                    eprintln!(
                        "{}'s secrets stay locked: {}",
                        profile.name,
                        style::clean(&format!("{e:#}"))
                    );
                    false
                }
            };
            let chezmoi = chezmoi::configured(&user, &chezmoi_config(&repo, profile, &user))?;
            members.push(Member {
                profile: profile.clone(),
                user,
                chezmoi,
                open,
            });
        }
        Ok(Fleet {
            repo,
            name: here.name,
            machine,
            admin,
            keys,
            root_keys,
            etc_open,
            members,
        })
    }

    pub fn admin(&self) -> &User {
        &self.admin
    }

    pub fn keys(&self) -> &Keys {
        &self.keys
    }

    pub fn root_keys(&self) -> &Keys {
        &self.root_keys
    }

    pub fn etc_open(&self) -> bool {
        self.etc_open
    }

    pub fn missing(&self) -> impl Iterator<Item = &Profile> {
        self.profiles
            .iter()
            .filter(|profile| !self.members.iter().any(|m| m.name == profile.name))
    }

    pub fn etc_contents(&self, rel: &Path) -> Result<Vec<u8>> {
        let source = self.etc_source(rel);
        if self.secret_etc.contains(rel) {
            return self.root_keys.decrypt(&source);
        }
        fs::read(&source).with_context(|| format!("reading {}", source.display()))
    }

    pub fn aur(&self) -> package::Aur<'_> {
        package::Aur {
            helper: self.system.aur_helper,
            admin: &self.admin,
        }
    }
}

impl Repo {
    pub fn for_machine(dir: PathBuf, machine: &Machine) -> Result<Self> {
        let hardware = hardware::detect(Path::new("/"))?;
        Repo::new(dir, &machine.device_type, &machine.options, &hardware)
    }

    pub fn new(
        dir: PathBuf,
        device_type: &str,
        options: &[String],
        hardware: &Hardware,
    ) -> Result<Self> {
        homes::check(&dir)?;
        let manifest = Manifest::read(&dir)?;
        let recovery = manifest.recovery();
        let probe_host = manifest.probe_host().map(str::to_owned);
        let applying = manifest.applying().with_context(|| {
            format!(
                "{MANIFEST} must say whether machines apply a push on their own: \
                 apply = \"automatic\" or apply = \"manual\""
            )
        })?;
        let type_dir = type_dir(&dir, device_type);
        let system_path = type_dir.join(SYSTEM_TOML);
        let mut system: System = read_toml(&system_path)?;

        if let Some(name) = system
            .options
            .iter()
            .find_map(|(name, b)| b.detect.as_ref().map(|_| name))
        {
            bail!(
                "[options.{name}] of {} can't detect anything: a machine's file turns it on",
                system_path.display()
            );
        }
        let mut blocks = Vec::new();
        let mut active = Vec::new();
        for (name, block) in std::mem::take(&mut system.hardware) {
            let detect = block.detect.as_ref().with_context(|| {
                format!(
                    "[hardware.{name}] of {} says nothing to detect",
                    system_path.display()
                )
            })?;
            if detect.matches(hardware) {
                blocks.push(Table::Hardware(name));
                active.push(block);
            } else {
                system.hardware.insert(name, block);
            }
        }
        for option in options {
            let block = system.options.remove(option).with_context(|| {
                format!(
                    "the machine turns on {option}, and {} has no [options.{option}]",
                    system_path.display()
                )
            })?;
            blocks.push(Table::Option(option.clone()));
            active.push(block);
        }
        let inactive: Vec<&Block> = system
            .hardware
            .values()
            .chain(system.options.values())
            .collect();

        let (mut all, mut secret_etc) = (BTreeSet::new(), BTreeSet::new());
        for file in etc_files(&type_dir)? {
            if file.storage == Storage::Encrypted {
                secret_etc.insert(file.rel.clone());
            }
            if !all.insert(file.rel.clone()) {
                bail!("etc/{} is both in clear and encrypted", file.rel.display());
            }
        }
        check_etc_checks(&system, &all, &system_path)?;
        let mut owned = BTreeSet::new();
        for file in active
            .iter()
            .chain(inactive.iter().copied())
            .flat_map(|b| &b.etc)
        {
            if !all.contains(file) {
                bail!(
                    "{} names etc/{}, which isn't there",
                    system_path.display(),
                    file.display()
                );
            }
            if !owned.insert(file.clone()) {
                bail!(
                    "two blocks of {} own etc/{}",
                    system_path.display(),
                    file.display()
                );
            }
        }
        let etc_elsewhere: BTreeSet<PathBuf> = inactive
            .iter()
            .flat_map(|b| b.etc.iter().cloned())
            .collect();

        let mut etc_layers = BTreeMap::new();
        for name in system.include.clone() {
            let (layer, files) = load_layer(&dir, &name)
                .with_context(|| format!("{} includes the layer {name}", system_path.display()))?;
            for rel in files {
                if !all.insert(rel.clone()) {
                    let other = match etc_layers.get(&rel) {
                        Some(other) => format!("the {other} layer"),
                        None => format!("the {device_type} type"),
                    };
                    bail!(
                        "etc/{} is both in {other} and in the {name} layer",
                        rel.display()
                    );
                }
                etc_layers.insert(rel, name.clone());
            }
            system.absorb(layer, &name)?;
        }
        crate::release::check(&system.releases)
            .with_context(|| format!("reading {}", system_path.display()))?;
        let etc = all.difference(&etc_elsewhere).cloned().collect();

        for block in active {
            system.packages.extend(block.packages);
            system.built_packages.extend(block.built_packages);
            system.services.extend(block.services);
        }
        let ignore = Ignore::load(&type_dir.join(IGNORE), Level::Machine)?;
        let machines = Machines::load(&dir)?;
        machines.check(&dir)?;
        let profiles = profiles(&dir, &machines, &type_dir)?;
        let services = services::load(&type_dir)?;
        Ok(Repo {
            dir,
            type_name: device_type.to_owned(),
            type_dir,
            system,
            blocks,
            etc,
            etc_elsewhere,
            etc_layers,
            secret_etc,
            ignore,
            profiles,
            recovery,
            services,
            probe_host,
            applying,
            machines,
        })
    }

    pub fn reader(&self, profile: &Profile) -> Reader {
        Reader::Home(homes::Home {
            type_name: self.type_name.clone(),
            user: profile.name.clone(),
        })
    }

    fn opens(&self, reader: &Reader, key: &age::x25519::Identity) -> bool {
        let public = secrets::public(key);
        self.machines
            .recipients(reader)
            .iter()
            .any(|r| r.key == public)
    }

    pub fn named_recovery(&self) -> Result<&Recipient> {
        self.recovery
            .as_ref()
            .with_context(|| format!("the fleet's {MANIFEST} names no recovery key"))
    }

    pub fn sealed(&self, readers: &[Reader]) -> Result<Vec<Recipient>> {
        Ok(self.machines.sealed(readers, Some(self.named_recovery()?)))
    }

    pub fn options(&self) -> Vec<String> {
        self.system.options.keys().cloned().collect()
    }

    pub fn ignore_path(&self) -> PathBuf {
        self.type_dir.join(IGNORE)
    }

    pub fn system_path(&self) -> PathBuf {
        self.type_dir.join(SYSTEM_TOML)
    }

    pub fn layer(&self, rel: &Path) -> Option<&str> {
        self.etc_layers.get(rel).map(String::as_str)
    }

    pub fn etc_folder(&self, rel: &Path) -> PathBuf {
        match self.layer(rel) {
            Some(name) => layer_dir(&self.dir, name),
            None => self.type_dir.clone(),
        }
    }

    pub fn etc_dir(&self, rel: &Path) -> PathBuf {
        self.etc_folder(rel).join(ETC_DIR)
    }

    pub fn etc_system_path(&self, rel: &Path) -> PathBuf {
        self.etc_folder(rel).join(SYSTEM_TOML)
    }

    pub fn layer_paths(&self) -> impl Iterator<Item = PathBuf> {
        self.system
            .include
            .iter()
            .map(|name| layer_dir(&self.dir, name).join(SYSTEM_TOML))
    }

    pub fn etc_source(&self, rel: &Path) -> PathBuf {
        let path = self.etc_dir(rel).join(rel);
        if !self.secret_etc.contains(rel) {
            return path;
        }
        let mut name = path.into_os_string();
        name.push(secrets::AGE);
        PathBuf::from(name)
    }

    pub fn etc_is_link(&self, rel: &Path) -> Result<bool> {
        if self.secret_etc.contains(rel) {
            return Ok(false);
        }
        Ok(fs::symlink_metadata(self.etc_source(rel))?.is_symlink())
    }

    pub fn etc_mode(&self, rel: &Path) -> Result<Mode> {
        if let Some(mode) = self.system.etc_modes.get(rel) {
            return Ok(*mode);
        }
        let path = self.etc_source(rel);
        let meta = fs::metadata(&path).with_context(|| format!("reading {}", path.display()))?;
        let storage = match self.secret_etc.contains(rel) {
            true => Storage::Encrypted,
            false => Storage::Clear,
        };
        Ok(Mode::default_for(
            meta.permissions().mode() & 0o111 != 0,
            storage,
        ))
    }

    pub fn readers(&self, changed: &[&Path]) -> Vec<&str> {
        let readers: BTreeSet<&str> = self
            .system
            .etc_readers
            .iter()
            .filter(|(read, _)| {
                let read = Path::new(file::ETC).join(read);
                changed
                    .iter()
                    .any(|path| path.starts_with(&read) || read.starts_with(path))
            })
            .flat_map(|(_, units)| units.iter().map(String::as_str))
            .collect();
        readers.into_iter().collect()
    }

    pub fn packages(&self) -> BTreeSet<String> {
        self.system.packages.iter().cloned().collect()
    }

    pub fn listed_packages(&self) -> BTreeSet<String> {
        self.system
            .packages
            .iter()
            .chain(&self.system.built_packages)
            .cloned()
            .collect()
    }
}

pub fn check_name(name: &str) -> Result<()> {
    let plain = matches!(
        Path::new(name).components().collect::<Vec<_>>()[..],
        [Component::Normal(part)] if part == name
    );
    if !plain {
        bail!("\"{name}\" isn't a plain name: use one folder name, without / or ..");
    }
    Ok(())
}

pub fn users(type_dir: &Path) -> Result<Vec<String>> {
    let mut names = Vec::new();
    for path in walk::children(&type_dir.join(USERS))? {
        if !path.is_dir() {
            bail!(
                "{} isn't a folder: {USERS}/ holds one folder per user",
                path.display()
            );
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .with_context(|| format!("{} is not a user name", path.display()))?;
        names.push(name.to_owned());
    }
    Ok(names)
}

pub fn type_dir(fleet_dir: &Path, name: &str) -> PathBuf {
    fleet_dir.join(TYPES).join(name)
}

pub fn layer_dir(fleet_dir: &Path, name: &str) -> PathBuf {
    fleet_dir.join(LAYERS).join(name)
}

fn load_layer(fleet_dir: &Path, name: &str) -> Result<(System, BTreeSet<PathBuf>)> {
    check_name(name)?;
    let dir = layer_dir(fleet_dir, name);
    let path = dir.join(SYSTEM_TOML);
    let system: System = read_toml(&path)?;
    if !system.include.is_empty()
        || system.aur_helper.is_some()
        || !system.hardware.is_empty()
        || !system.options.is_empty()
    {
        bail!(
            "{} sets include, aur_helper, hardware or options, which only a type sets",
            path.display()
        );
    }
    let mut files = BTreeSet::new();
    for file in etc_files(&dir)? {
        if file.storage == Storage::Encrypted {
            bail!(
                "{} is a secret, which a layer can't hold: keep it in each type's etc/",
                file.source.display()
            );
        }
        files.insert(file.rel);
    }
    check_etc_checks(&system, &files, &path)?;
    Ok((system, files))
}

fn check_etc_checks(system: &System, files: &BTreeSet<PathBuf>, path: &Path) -> Result<()> {
    for (file, check) in &system.etc_checks {
        if !files.contains(file) {
            bail!(
                "[etc_checks] of {} names etc/{}, which isn't there",
                path.display(),
                file.display()
            );
        }
        if check.is_empty() {
            bail!(
                "[etc_checks] of {} gives etc/{} no command",
                path.display(),
                file.display()
            );
        }
    }
    Ok(())
}

pub struct EtcFile {
    pub rel: PathBuf,
    pub source: PathBuf,
    pub storage: Storage,
}

pub fn etc_files(type_dir: &Path) -> Result<Vec<EtcFile>> {
    let dir = type_dir.join(ETC_DIR);
    Ok(walk::files(&dir)?
        .into_iter()
        .map(|file| {
            let source = dir.join(&file);
            match file.to_str().and_then(|f| f.strip_suffix(secrets::AGE)) {
                Some(rel) => EtcFile {
                    rel: PathBuf::from(rel),
                    source,
                    storage: Storage::Encrypted,
                },
                None => EtcFile {
                    rel: file,
                    source,
                    storage: Storage::Clear,
                },
            }
        })
        .collect())
}

pub fn types(dir: &Path) -> Result<Vec<String>> {
    let types = dir.join(TYPES);
    let mut names = Vec::new();
    for entry in fs::read_dir(&types).with_context(|| format!("reading {}", types.display()))? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            names.push(entry.file_name().to_string_lossy().into_owned());
        }
    }
    names.sort();
    Ok(names)
}

impl Profile {
    pub fn path(&self) -> PathBuf {
        self.dir.join(USER_TOML)
    }

    pub fn ignore_path(&self) -> PathBuf {
        self.dir.join(IGNORE)
    }

    pub fn home(&self) -> PathBuf {
        self.dir.join(homes::HOME)
    }

    pub fn dconf_path(&self) -> PathBuf {
        self.dir.join(dconf::FILE)
    }
}

fn profiles(fleet_dir: &Path, machines: &Machines, type_dir: &Path) -> Result<Vec<Profile>> {
    let mut profiles = Vec::new();
    for name in users(type_dir)? {
        let dir = type_dir.join(USERS).join(&name);
        let path = dir.join(USER_TOML);
        let config: UserConfig = read_toml(&path)?;
        let dconf_path = dir.join(dconf::FILE);
        let dconf = match file::read_if_any(&dconf_path)? {
            Some(text) => {
                dconf::parse(&text).with_context(|| format!("parsing {}", dconf_path.display()))?
            }
            None => dconf::Entries::new(),
        };
        profiles.push(Profile {
            logins: logins::resolve(fleet_dir, machines, &path, &config.ssh_from)?,
            config,
            ignore: Ignore::load(&dir.join(IGNORE), Level::User)?,
            dconf,
            name,
            dir,
        });
    }
    profiles.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(profiles)
}

pub fn check_loads(fleet_dir: &Path) -> Result<()> {
    for type_name in types(fleet_dir)? {
        Repo::new(
            fleet_dir.to_path_buf(),
            &type_name,
            &[],
            &Hardware::default(),
        )
        .with_context(|| format!("loading the {type_name} type"))?;
    }
    for (name, entry) in Machines::load(fleet_dir)?.entries() {
        Machines::check_options(fleet_dir, entry).with_context(|| format!("loading {name}"))?;
    }
    Ok(())
}

pub fn check_logins(fleet_dir: &Path) -> Result<()> {
    let machines = Machines::load(fleet_dir)?;
    for type_name in types(fleet_dir)? {
        let type_dir = type_dir(fleet_dir, &type_name);
        for user in users(&type_dir)? {
            let path = type_dir.join(USERS).join(user).join(USER_TOML);
            let config: UserConfig = read_toml(&path)?;
            let shown = path.strip_prefix(fleet_dir).unwrap_or(&path);
            logins::resolve(fleet_dir, &machines, shown, &config.ssh_from)?;
        }
    }
    Ok(())
}

pub(super) fn read_toml<T: de::DeserializeOwned>(path: &Path) -> Result<T> {
    toml::from_str(
        &fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?,
    )
    .with_context(|| format!("parsing {}", path.display()))
}

impl Member {
    pub fn user(&self) -> &User {
        &self.user
    }

    pub fn chezmoi_config(&self, fleet: &Fleet) -> chezmoi::ChezmoiConfig {
        chezmoi_config(fleet, &self.profile, &self.user)
    }

    pub fn chezmoi_root(&self, fleet: &Fleet) -> chezmoi::Root {
        let config = chezmoi::ChezmoiConfig {
            source: self.home(),
            ..self.chezmoi_config(fleet)
        };
        chezmoi::Root::new(&self.user, config)
    }
}

fn chezmoi_config(repo: &Repo, profile: &Profile, user: &User) -> chezmoi::ChezmoiConfig {
    let published = |path: PathBuf| {
        let rel = path
            .strip_prefix(&repo.dir)
            .expect("a profile lives in its fleet");
        Path::new(sync::CURRENT).join(rel)
    };
    let (mut hardware, mut options) = (Vec::new(), Vec::new());
    for block in &repo.blocks {
        match block {
            Table::Hardware(name) => hardware.push(name.clone()),
            Table::Option(name) => options.push(name.clone()),
            Table::Top => {}
        }
    }
    chezmoi::ChezmoiConfig {
        source: published(profile.home()),
        identity: secrets::key_path(user),
        recipients: recipients::list_path(&repo.type_name, &profile.name),
        profile: repo.type_name.clone(),
        user: profile.name.clone(),
        hardware,
        options,
        logins: profile.logins.clone(),
    }
}

#[cfg(test)]
impl Fleet {
    pub fn of(repo: Repo, user: &User) -> Fleet {
        let members = repo
            .profiles
            .iter()
            .map(|profile| Member {
                profile: profile.clone(),
                user: user.clone(),
                chezmoi: false,
                open: false,
            })
            .collect();
        Fleet {
            name: "machine".to_owned(),
            machine: Machine {
                device_type: repo.type_name.clone(),
                options: Vec::new(),
            },
            repo,
            admin: user.clone(),
            keys: Keys::default(),
            root_keys: Keys::default(),
            etc_open: false,
            members,
        }
    }
}

#[cfg(test)]
#[path = "../../tests/fleet/mod.rs"]
mod tests;
