use super::machines::{self, Machines};
use crate::{package::aur, secrets::Storage, system::hardware::Detect, util::file};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Deserializer, Serialize, de};
use std::{
    collections::BTreeMap,
    fmt::Debug,
    fs,
    path::{Path, PathBuf},
};
use strum::{EnumIter, IntoStaticStr};

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub struct System {
    pub include: Vec<String>,
    pub packages: Vec<String>,
    pub built_packages: Vec<String>,
    pub aur_helper: Option<aur::Helper>,
    pub services: Vec<String>,
    pub releases: BTreeMap<String, crate::release::Release>,
    pub etc_modes: BTreeMap<PathBuf, Mode>,
    pub etc_readers: BTreeMap<PathBuf, Vec<String>>,
    pub etc_checks: BTreeMap<PathBuf, Vec<String>>,
    pub(super) hardware: BTreeMap<String, Block>,
    pub(super) options: BTreeMap<String, Block>,
}

impl System {
    pub(super) fn absorb(&mut self, layer: System, name: &str) -> Result<()> {
        self.packages.extend(layer.packages);
        self.built_packages.extend(layer.built_packages);
        self.services.extend(layer.services);
        merge(&mut self.releases, layer.releases, "releases", name)?;
        merge(&mut self.etc_modes, layer.etc_modes, "etc_modes", name)?;
        merge(
            &mut self.etc_readers,
            layer.etc_readers,
            "etc_readers",
            name,
        )?;
        merge(&mut self.etc_checks, layer.etc_checks, "etc_checks", name)
    }
}

fn merge<K: Ord + Debug, V>(
    into: &mut BTreeMap<K, V>,
    from: BTreeMap<K, V>,
    table: &str,
    layer: &str,
) -> Result<()> {
    for (key, value) in from {
        if into.contains_key(&key) {
            bail!(
                "the {layer} layer sets [{table}] {key:?}, which the type or another layer sets too"
            );
        }
        into.insert(key, value);
    }
    Ok(())
}

#[derive(Deserialize, Default, Clone)]
#[serde(deny_unknown_fields, default)]
pub struct UserConfig {
    pub shell: Option<String>,
    pub groups: Vec<String>,
    pub user_services: Vec<String>,
    pub linger: bool,
    pub installers: Vec<Installer>,
    pub tools: Tools,
    pub ssh_from: Vec<String>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub(super) struct Block {
    pub(super) detect: Option<Detect>,
    pub(super) packages: Vec<String>,
    pub(super) built_packages: Vec<String>,
    pub(super) services: Vec<String>,
    pub(super) etc: Vec<PathBuf>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(deny_unknown_fields)]
pub struct Machine {
    #[serde(rename = "type")]
    pub device_type: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Here {
    pub name: String,
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    device_type: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    options: Vec<String>,
}

impl Here {
    pub fn joining(name: &str, machine: Machine) -> Here {
        Here {
            name: name.to_owned(),
            device_type: Some(machine.device_type),
            options: machine.options,
        }
    }

    pub fn load() -> Result<Here> {
        toml::from_str(&fs::read_to_string(MACHINE).with_context(|| format!("reading {MACHINE}"))?)
            .with_context(|| format!("parsing {MACHINE}"))
    }

    pub fn save(&self, root: &Path) -> Result<()> {
        let path = file::under(root, MACHINE);
        file::write(&path, toml::to_string(self)?.as_bytes(), 0o644)
            .with_context(|| format!("writing {}", path.display()))
    }

    pub fn machine(&self, machines: &Machines) -> Result<Machine> {
        if let Some(entry) = machines.get(&self.name) {
            return Ok(Machine {
                device_type: entry.device_type.clone(),
                options: entry.options.clone(),
            });
        }
        let device_type = self.device_type.clone().with_context(|| {
            format!(
                "the fleet has no {}, and {MACHINE} names no type",
                machines::path(Path::new(""), &self.name).display()
            )
        })?;
        Ok(Machine {
            device_type,
            options: self.options.clone(),
        })
    }

    pub fn settle(self, machines: &Machines) -> Result<()> {
        if self.device_type.is_none() || machines.get(&self.name).is_none() {
            return Ok(());
        }
        Here {
            name: self.name,
            device_type: None,
            options: Vec::new(),
        }
        .save(Path::new("/"))
    }
}

pub const MACHINE: &str = "/etc/mothership/machine.toml";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Mode(pub u32);

impl Mode {
    pub fn default_for(executable: bool, storage: Storage) -> Mode {
        let mode = if executable { 0o755 } else { 0o644 };
        Mode(match storage {
            Storage::Clear => mode,
            Storage::Encrypted => mode & 0o700,
        })
    }
}

impl<'de> Deserialize<'de> for Mode {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        u32::from_str_radix(&text, 8)
            .ok()
            .filter(|mode| *mode <= 0o7777)
            .map(Mode)
            .ok_or_else(|| de::Error::custom(format!("{text} is not a mode like \"440\"")))
    }
}

#[derive(Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Installer {
    pub name: String,
    pub run: String,
    pub creates: String,
}

#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(deny_unknown_fields, default)]
pub struct Tools {
    cargo: Vec<Tool>,
    uv: Vec<Tool>,
    bun: Vec<Tool>,
}

impl Tools {
    pub fn of(&self, manager: Manager) -> &[Tool] {
        match manager {
            Manager::Cargo => &self.cargo,
            Manager::Uv => &self.uv,
            Manager::Bun => &self.bun,
        }
    }

    pub fn find(&self, manager: Manager, name: &str) -> Option<&Tool> {
        self.of(manager).iter().find(|tool| tool.name() == name)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, IntoStaticStr, EnumIter)]
#[strum(serialize_all = "lowercase")]
pub enum Manager {
    Cargo,
    Uv,
    Bun,
}

impl Manager {
    pub fn name(self) -> &'static str {
        self.into()
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
#[serde(untagged)]
pub enum Tool {
    Name(String),
    Git(GitTool),
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
#[serde(deny_unknown_fields)]
pub struct GitTool {
    pub name: String,
    pub git: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
}

impl Tool {
    pub fn name(&self) -> &str {
        match self {
            Tool::Name(name) => name,
            Tool::Git(tool) => &tool.name,
        }
    }
}
