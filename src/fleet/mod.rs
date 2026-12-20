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
    collections::{BTreeMap, BTreeSet, HashMap},
    fs,
    ops::Deref,
    os::unix::fs::PermissionsExt,
    path::{Component, Path, PathBuf},
    sync::Mutex,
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
    pub template_etc: BTreeSet<PathBuf>,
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
    etc_cache: Mutex<HashMap<PathBuf, Vec<u8>>>,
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
        let machines = Machines::load(dir)?;
        let machine = here.machine(&machines)?;
        let admin = checkout::admin()?;
        let repo = Repo::for_machine_with(dir.to_path_buf(), &machine, machines)?;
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
            let config = chezmoi_config(&repo, &here.name, profile, &user);
            let expected_chezmoi = chezmoi::config_text_for(&config)?;
            let key_path = secrets::key_path(&user);
            let cfg_path = user.home.join(".config/chezmoi/chezmoi.toml");
            let (key_res, cfg_bytes) =
                user.with_rights(|| Ok((file::read(&key_path), file::read(&cfg_path)?)))?;
            let open = match key_res.and_then(|bytes| {
                bytes
                    .map(|bytes| secrets::parse_key_bytes(&bytes, &key_path))
                    .transpose()
            }) {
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
            let chezmoi =
                cfg_bytes.is_some_and(|bytes| String::from_utf8_lossy(&bytes) == expected_chezmoi);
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
            etc_cache: Mutex::new(HashMap::new()),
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
        let cached = self.template_etc.contains(rel) || self.secret_etc.contains(rel);
        if cached
            && let Some(bytes) = self
                .etc_cache
                .lock()
                .expect("etc_cache lock not poisoned")
                .get(rel)
        {
            return Ok(bytes.clone());
        }
        let source = self.etc_source(rel);
        let bytes = if self.template_etc.contains(rel) {
            let text = fs::read_to_string(&source)
                .with_context(|| format!("reading {}", source.display()))?;
            self.render_etc_template(&text)
                .with_context(|| format!("rendering {}", source.display()))?
        } else if self.secret_etc.contains(rel) {
            self.root_keys.decrypt(&source)?
        } else {
            return fs::read(&source).with_context(|| format!("reading {}", source.display()));
        };
        if cached {
            self.etc_cache
                .lock()
                .expect("etc_cache lock not poisoned")
                .insert(rel.to_path_buf(), bytes.clone());
        }
        Ok(bytes)
    }

    pub fn render_etc_template(&self, template: &str) -> Result<Vec<u8>> {
        let (hardware, options) = block_names(&self.blocks);
        let source = self.type_dir.join(ETC_DIR);
        let key = self.etc_open.then(|| self.root_keys.first()).flatten();
        chezmoi::execute_template(
            &chezmoi::EtcTemplate {
                source: &source,
                key,
                machine: &self.name,
                profile: &self.type_name,
                hardware: &hardware,
                options: &options,
            },
            template,
        )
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
        let machines = Machines::load(&dir)?;
        Repo::for_machine_with(dir, machine, machines)
    }

    fn for_machine_with(dir: PathBuf, machine: &Machine, machines: Machines) -> Result<Self> {
        let hardware = hardware::detect(Path::new("/"))?;
        let manifest = Manifest::read(&dir)?;
        homes::check(&dir)?;
        machines.check(&dir)?;
        Repo::load_type(
            dir,
            &machine.device_type,
            &machine.options,
            &hardware,
            &manifest,
            machines,
        )
    }

    #[cfg(test)]
    pub fn new(
        dir: PathBuf,
        device_type: &str,
        options: &[String],
        hardware: &Hardware,
    ) -> Result<Self> {
        homes::check(&dir)?;
        let manifest = Manifest::read(&dir)?;
        let machines = Machines::load(&dir)?;
        machines.check(&dir)?;
        Repo::load_type(dir, device_type, options, hardware, &manifest, machines)
    }

    fn load_type(
        dir: PathBuf,
        device_type: &str,
        options: &[String],
        hardware: &Hardware,
        manifest: &Manifest,
        machines: Machines,
    ) -> Result<Self> {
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

        let (mut all, mut secret_etc, mut template_etc) =
            (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
        for file in etc_files(&type_dir)? {
            if file.storage == Storage::Encrypted {
                secret_etc.insert(file.rel.clone());
            }
            if file.template {
                template_etc.insert(file.rel.clone());
            }
            if !all.insert(file.rel.clone()) {
                bail!("etc/{} is declared more than once", file.rel.display());
            }
        }
        etc_secrets(&type_dir)?;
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
            for file in files {
                if !all.insert(file.rel.clone()) {
                    let other = match etc_layers.get(&file.rel) {
                        Some(other) => format!("the {other} layer"),
                        None => format!("the {device_type} type"),
                    };
                    bail!(
                        "etc/{} is both in {other} and in the {name} layer",
                        file.rel.display()
                    );
                }
                if file.storage == Storage::Encrypted {
                    secret_etc.insert(file.rel.clone());
                }
                if file.template {
                    template_etc.insert(file.rel.clone());
                }
                etc_layers.insert(file.rel, name.clone());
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
            template_etc,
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
        let suffix = if self.template_etc.contains(rel) {
            chezmoi::TEMPLATE
        } else if self.secret_etc.contains(rel) {
            secrets::AGE
        } else {
            return path;
        };
        let mut name = path.into_os_string();
        name.push(suffix);
        PathBuf::from(name)
    }

    pub fn etc_is_link(&self, rel: &Path) -> Result<bool> {
        if self.template_etc.contains(rel) || self.secret_etc.contains(rel) {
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

fn load_layer(fleet_dir: &Path, name: &str) -> Result<(System, Vec<EtcFile>)> {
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
    if dir.join(ETC_DIR).join(homes::SECRETS).exists() {
        bail!(
            "{} holds secrets, which a layer can't hold: keep them in each type's etc/",
            dir.join(ETC_DIR).join(homes::SECRETS).display()
        );
    }
    let mut files = Vec::new();
    let mut rels = BTreeSet::new();
    for file in etc_files(&dir)? {
        if !file.template && file.storage == Storage::Encrypted {
            bail!(
                "{} is a secret, which a layer can't hold: keep it in each type's etc/",
                file.source.display()
            );
        }
        if !rels.insert(file.rel.clone()) {
            bail!("etc/{} is declared more than once", file.rel.display());
        }
        files.push(file);
    }
    check_etc_checks(&system, &rels, &path)?;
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
    pub template: bool,
}

pub fn etc_files(type_dir: &Path) -> Result<Vec<EtcFile>> {
    let dir = type_dir.join(ETC_DIR);
    let secret_marker = format!("{}/", homes::SECRETS);
    let mut rels = Vec::new();
    let mut stack = vec![dir.clone()];
    while let Some(current) = stack.pop() {
        let Some(entries) = file::if_found(fs::read_dir(&current))
            .with_context(|| format!("reading {}", current.display()))?
        else {
            continue;
        };
        for entry in entries {
            let entry = entry?;
            let path = entry.path();
            let rel = path.strip_prefix(&dir)?.to_path_buf();
            if rel == Path::new(homes::SECRETS) {
                continue;
            }
            let meta = entry.metadata()?;
            if meta.is_dir() {
                stack.push(path);
            } else if meta.is_file() || meta.is_symlink() {
                rels.push(rel);
            }
        }
    }
    rels.sort();
    let mut out = Vec::with_capacity(rels.len());
    for file in rels {
        let source = dir.join(&file);
        let item = if let Some(rel) = file.to_str().and_then(|f| f.strip_suffix(secrets::AGE)) {
            EtcFile {
                rel: PathBuf::from(rel),
                source,
                storage: Storage::Encrypted,
                template: false,
            }
        } else if let Some(rel) = file
            .to_str()
            .and_then(|f| f.strip_suffix(chezmoi::TEMPLATE))
        {
            let text =
                fs::read(&source).with_context(|| format!("reading {}", source.display()))?;
            let storage = match String::from_utf8_lossy(&text).contains(&secret_marker) {
                true => Storage::Encrypted,
                false => Storage::Clear,
            };
            EtcFile {
                rel: PathBuf::from(rel),
                source,
                storage,
                template: true,
            }
        } else {
            EtcFile {
                rel: file,
                source,
                storage: Storage::Clear,
                template: false,
            }
        };
        out.push(item);
    }
    Ok(out)
}

pub fn etc_secrets(type_dir: &Path) -> Result<Vec<PathBuf>> {
    let dir = type_dir.join(ETC_DIR).join(homes::SECRETS);
    let mut out = Vec::new();
    for rel in walk::files(&dir)? {
        let path = dir.join(&rel);
        if !rel.to_string_lossy().ends_with(secrets::AGE) {
            bail!(
                "{} isn't encrypted: etc/{}/ holds only {} files",
                path.display(),
                homes::SECRETS,
                secrets::AGE
            );
        }
        out.push(path);
    }
    Ok(out)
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
    let type_names = types(fleet_dir)?;
    let mut known_options: HashMap<String, BTreeSet<String>> = HashMap::new();
    let machines = if let Some(first) = type_names.first() {
        let context = || format!("loading the {first} type");
        homes::check(fleet_dir).with_context(context)?;
        let manifest = Manifest::read(fleet_dir).with_context(context)?;
        let machines = Machines::load(fleet_dir).with_context(context)?;
        machines.check(fleet_dir).with_context(context)?;
        for type_name in &type_names {
            let repo = Repo::load_type(
                fleet_dir.to_path_buf(),
                type_name,
                &[],
                &Hardware::default(),
                &manifest,
                machines.clone(),
            )
            .with_context(|| format!("loading the {type_name} type"))?;
            known_options.insert(type_name.clone(), repo.system.options.into_keys().collect());
        }
        machines
    } else {
        Machines::load(fleet_dir)?
    };
    for (name, entry) in machines.entries() {
        if let Some(options) = known_options.get(&entry.device_type) {
            if let Some(option) = entry.options.iter().find(|o| !options.contains(*o)) {
                return Err(
                    anyhow::anyhow!("{} has no option {option}", entry.device_type)
                        .context(format!("loading {name}")),
                );
            }
        } else {
            Machines::check_options(fleet_dir, entry).with_context(|| format!("loading {name}"))?;
        }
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
        chezmoi_config(fleet, &fleet.name, &self.profile, &self.user)
    }

    pub fn chezmoi_root(&self, fleet: &Fleet) -> chezmoi::Root {
        let config = chezmoi::ChezmoiConfig {
            source: self.home(),
            ..self.chezmoi_config(fleet)
        };
        chezmoi::Root::new(&self.user, config)
    }
}

fn block_names(blocks: &[Table]) -> (Vec<String>, Vec<String>) {
    let (mut hardware, mut options) = (Vec::new(), Vec::new());
    for block in blocks {
        match block {
            Table::Hardware(name) => hardware.push(name.clone()),
            Table::Option(name) => options.push(name.clone()),
            Table::Top => {}
        }
    }
    (hardware, options)
}

fn chezmoi_config(
    repo: &Repo,
    machine: &str,
    profile: &Profile,
    user: &User,
) -> chezmoi::ChezmoiConfig {
    let published = |path: PathBuf| {
        let rel = path
            .strip_prefix(&repo.dir)
            .expect("a profile lives in its fleet");
        Path::new(sync::CURRENT).join(rel)
    };
    let (hardware, options) = block_names(&repo.blocks);
    chezmoi::ChezmoiConfig {
        source: published(profile.home()),
        identity: secrets::key_path(user),
        recipients: recipients::list_path(&repo.type_name, &profile.name),
        machine: machine.to_owned(),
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
            etc_cache: Mutex::new(HashMap::new()),
            members,
        }
    }
}

#[cfg(test)]
#[path = "../../tests/fleet/mod.rs"]
mod tests;
