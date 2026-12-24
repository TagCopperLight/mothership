use super::{applied, scan::Area};
use crate::{
    fleet::{Applying, Fleet, Manager, Member, Mode, Tool},
    home::{chezmoi, dconf, tools},
    package::{Archive, Distro},
    release::{self, apply::Change as Binary},
    services,
    system::systemd,
    util::cmd::{self, As},
    util::file,
    util::progress::{self, Task},
    util::style,
};
use anyhow::{Context, Result, bail};
use std::{
    ffi::OsStr,
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::Duration,
};

const CHECK_LIMIT: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Noun {
    EtcFile,
    ServiceFile,
    File,
    DconfKey,
}

impl Noun {
    pub fn one(self) -> &'static str {
        match self {
            Noun::EtcFile => "/etc file",
            Noun::ServiceFile => "service file",
            Noun::File => "file",
            Noun::DconfKey => "dconf key",
        }
    }

    pub fn many(self) -> &'static str {
        match self {
            Noun::EtcFile => "files in /etc",
            Noun::ServiceFile => "service files",
            Noun::File => "files",
            Noun::DconfKey => "dconf keys",
        }
    }
}

pub enum What {
    Named(String),
    Counted(Noun),
    Own(&'static str),
    Whole,
}

pub struct Done {
    pub verb: &'static str,
    pub what: What,
    pub detail: Option<String>,
}

pub enum Revert {
    Machine(Machine),
    User(User),
}

pub enum Machine {
    Install(String),
    Uninstall(String),
    Etc(Etc),
    Binary(Binary),
    Unit(Unit),
    CreateUser { name: String, shell: Option<String> },
    Container(services::Action),
    Applying(Applying),
}

pub enum Etc {
    Write(PathBuf),
    Restore { path: PathBuf, archive: Archive },
    Delete(PathBuf),
}

pub enum Unit {
    Enable(String),
    Disable(String),
}

pub enum User {
    Shell(String),
    Join(String),
    Leave(String),
    Linger(bool),
    Unit(Unit),
    InstallTool {
        manager: Manager,
        tool: Tool,
    },
    ReinstallTool {
        manager: Manager,
        tool: Tool,
    },
    UninstallTool {
        manager: Manager,
        name: String,
    },
    RunInstaller(String),
    InitChezmoi,
    ApplyFile {
        path: PathBuf,
        edited: bool,
    },
    WriteDconf {
        key: String,
        value: String,
        actual: Option<String>,
    },
    ResetDconf {
        key: String,
        actual: String,
    },
}

impl From<Machine> for Revert {
    fn from(change: Machine) -> Self {
        Revert::Machine(change)
    }
}

impl From<User> for Revert {
    fn from(change: User) -> Self {
        Revert::User(change)
    }
}

impl From<services::Action> for Revert {
    fn from(action: services::Action) -> Self {
        Revert::Machine(Machine::Container(action))
    }
}

impl From<Etc> for Revert {
    fn from(change: Etc) -> Self {
        Revert::Machine(Machine::Etc(change))
    }
}

impl Revert {
    pub fn describe(&self) -> String {
        match self {
            Revert::Machine(Machine::Install(_)) => "install".into(),
            Revert::Machine(Machine::Uninstall(_)) => "uninstall".into(),
            Revert::Machine(Machine::Etc(Etc::Restore { .. })) => {
                "restore the package's version".into()
            }
            Revert::Machine(Machine::Etc(Etc::Delete(_)) | Machine::Binary(Binary::Delete(_))) => {
                "delete".into()
            }
            Revert::Machine(Machine::Unit(unit)) | Revert::User(User::Unit(unit)) => {
                unit.describe().into()
            }
            Revert::Machine(Machine::CreateUser { .. }) => "create it".into(),
            Revert::Machine(Machine::Container(action)) => action.describe().into(),
            Revert::Machine(Machine::Applying(Applying::Automatic)) => {
                "install and start it".into()
            }
            Revert::Machine(Machine::Applying(Applying::Manual)) => "stop and remove it".into(),
            Revert::User(User::InitChezmoi) => "write its config".into(),
            Revert::User(User::WriteDconf { .. }) => "write the fleet's value".into(),
            Revert::User(User::ResetDconf { .. }) => "reset it to its defaults".into(),
            Revert::User(User::Linger(true)) => "turn it on".into(),
            Revert::User(User::Linger(false)) => "turn it off".into(),
            Revert::User(User::Shell(shell)) => format!("make {shell} the login shell"),
            Revert::User(User::Join(_)) => "join".into(),
            Revert::User(User::Leave(_)) => "leave".into(),
            Revert::User(User::RunInstaller(_)) => "run its installer".into(),
            Revert::User(User::InstallTool { .. }) => "install".into(),
            Revert::User(User::ReinstallTool { .. }) => "reinstall from the fleet's source".into(),
            Revert::User(User::UninstallTool { .. }) => "uninstall".into(),
            Revert::Machine(Machine::Etc(Etc::Write(_))) | Revert::User(User::ApplyFile { .. }) => {
                "write the fleet's version".into()
            }
            Revert::Machine(Machine::Binary(Binary::Write(_))) => {
                "download the fleet's version".into()
            }
        }
    }

    pub fn fits_a_sign(&self) -> bool {
        !matches!(
            self,
            Revert::Machine(Machine::Etc(Etc::Restore { .. })) | Revert::User(User::Shell(_))
        )
    }

    pub fn done(&self) -> Done {
        match self {
            Revert::Machine(change) => change.done(),
            Revert::User(change) => change.done(),
        }
    }

    pub fn reported_separately(&self) -> bool {
        matches!(
            self,
            Revert::Machine(Machine::Container(
                services::Action::Deploy(_)
                    | services::Action::Remove(_)
                    | services::Action::Start(_)
            )) | Revert::Machine(Machine::Binary(Binary::Write(_)))
        )
    }

    pub fn writes_fleet_version(&self) -> bool {
        matches!(
            self,
            Revert::Machine(Machine::Etc(Etc::Write(_)))
                | Revert::Machine(Machine::Binary(Binary::Write(_)))
                | Revert::User(User::ApplyFile { .. } | User::WriteDconf { .. })
        )
    }
}

impl Machine {
    fn done(&self) -> Done {
        let named = |name: &str| What::Named(name.to_string());
        let path = |path: &Path| What::Named(path.display().to_string());
        let detail = |path: &Path| Some(path.display().to_string());
        let (verb, what, detail) = match self {
            Machine::Install(name) => ("installed", named(name), None),
            Machine::Uninstall(name) => ("uninstalled", named(name), None),
            Machine::Etc(Etc::Write(p)) => ("changed", What::Counted(Noun::EtcFile), detail(p)),
            Machine::Etc(Etc::Restore { path: p, .. }) => {
                ("restored", What::Counted(Noun::EtcFile), detail(p))
            }
            Machine::Etc(Etc::Delete(p)) => ("deleted", What::Counted(Noun::EtcFile), detail(p)),
            Machine::Binary(Binary::Write(file)) => ("downloaded", path(file), None),
            Machine::Binary(Binary::Delete(file)) => ("deleted", path(file), None),
            Machine::Unit(unit) => {
                let (verb, what) = unit.done();
                (verb, what, None)
            }
            Machine::CreateUser { name, .. } => ("created user", named(name), None),
            Machine::Container(action) => match action {
                services::Action::Setup => ("set up the services account", What::Whole, None),
                services::Action::Teardown => ("removed the services", What::Whole, None),
                services::Action::Deploy(name) => ("deployed", named(name), None),
                services::Action::Remove(name) => ("removed service", named(name), None),
                services::Action::Start(name) => ("started", named(name), None),
                services::Action::RemoveContainer(name) => ("removed container", named(name), None),
                services::Action::RemoveLink(name) => ("removed network", named(name), None),
                services::Action::Overwrite { service, file } => (
                    "changed",
                    What::Counted(Noun::ServiceFile),
                    Some(format!("{service}/{}", file.display())),
                ),
                services::Action::Probe => ("installed the probe", What::Whole, None),
                services::Action::Unprobe => ("removed the probe", What::Whole, None),
                services::Action::Login => ("wrote the registry login", What::Whole, None),
            },
            Machine::Applying(Applying::Automatic) => {
                ("turned automatic apply on", What::Whole, None)
            }
            Machine::Applying(Applying::Manual) => {
                ("turned automatic apply off", What::Whole, None)
            }
        };
        Done { verb, what, detail }
    }
}

impl User {
    fn done(&self) -> Done {
        let named = |name: &str| What::Named(name.to_string());
        let (verb, what, detail) = match self {
            User::Shell(shell) => ("set the login shell to", named(shell), None),
            User::Join(group) => ("joined", named(group), None),
            User::Leave(group) => ("left", named(group), None),
            User::Linger(true) => ("turned lingering on", What::Whole, None),
            User::Linger(false) => ("turned lingering off", What::Whole, None),
            User::Unit(unit) => {
                let (verb, what) = unit.done();
                (verb, what, None)
            }
            User::InstallTool { tool, .. } => ("installed", named(tool.name()), None),
            User::ReinstallTool { tool, .. } => ("reinstalled", named(tool.name()), None),
            User::UninstallTool { name, .. } => ("uninstalled", named(name), None),
            User::RunInstaller(name) => ("installed", named(name), None),
            User::InitChezmoi => ("changed", What::Own("chezmoi config"), None),
            User::ApplyFile { path, .. } => (
                "changed",
                What::Counted(Noun::File),
                Some(path.display().to_string()),
            ),
            User::WriteDconf { key, .. } => {
                ("set", What::Counted(Noun::DconfKey), Some(key.clone()))
            }
            User::ResetDconf { key, .. } => {
                ("reset", What::Counted(Noun::DconfKey), Some(key.clone()))
            }
        };
        Done { verb, what, detail }
    }

    pub fn needs_service_manager(&self) -> bool {
        matches!(
            self,
            User::Linger(_) | User::Unit(_) | User::WriteDconf { .. } | User::ResetDconf { .. }
        )
    }
}

impl Etc {
    pub fn path(&self) -> &Path {
        match self {
            Etc::Write(path) | Etc::Delete(path) | Etc::Restore { path, .. } => path,
        }
    }
}

impl Unit {
    fn done(&self) -> (&'static str, What) {
        match self {
            Unit::Enable(unit) => ("enabled", What::Named(unit.clone())),
            Unit::Disable(unit) => ("disabled", What::Named(unit.clone())),
        }
    }

    fn describe(&self) -> &'static str {
        match self {
            Unit::Enable(_) => "enable and start",
            Unit::Disable(_) => "disable and stop",
        }
    }
}

pub type Owned<'a> = (Option<usize>, &'a Revert);

pub fn run(fleet: &Fleet, reverts: &[Owned]) -> Result<()> {
    run_with(fleet, reverts, services::Mode::Full).map(drop)
}

pub fn run_with(
    fleet: &Fleet,
    reverts: &[Owned],
    services_mode: services::Mode,
) -> Result<Vec<String>> {
    let mut machine = Vec::new();
    let mut users: Vec<Vec<&User>> = fleet.members.iter().map(|_| Vec::new()).collect();
    for (owner, revert) in reverts {
        match (revert, owner) {
            (Revert::Machine(change), _) => machine.push(change),
            (Revert::User(change), Some(i)) => users[*i].push(change),
            (Revert::User(_), None) => bail!("a user's change came without its user"),
        }
    }
    let failed = run_machine(fleet, &machine, services_mode)?;
    for (member, mine) in fleet.members.iter().zip(&users) {
        if !mine.is_empty() {
            run_member(fleet, member, mine)?;
        }
    }
    Ok(failed)
}

fn step(area: Area, member: Option<&str>, doing: &str) -> Task {
    progress::start(area.label(member), doing)
}

fn writing(paths: &[&Path]) -> String {
    match paths {
        [path] => format!("writing {}", path.display()),
        paths => format!("writing {}", style::count(paths.len(), "file")),
    }
}

fn switching(units: &[&Unit]) -> String {
    let names: Vec<&str> = units
        .iter()
        .map(|unit| match unit {
            Unit::Enable(name) | Unit::Disable(name) => name.as_str(),
        })
        .collect();
    format!("switching {}", style::list(&names))
}

fn run_machine(
    fleet: &Fleet,
    changes: &[&Machine],
    services_mode: services::Mode,
) -> Result<Vec<String>> {
    let mut failed = Vec::new();
    let said = |wanted: &dyn Fn(&Machine) -> bool| {
        let wanted = changes.iter().filter(|change| wanted(change));
        applied::said(wanted.map(|change| change.done()))
    };
    let (mut install, mut uninstall, mut etc, mut units, mut users, mut containers) = (
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
    );
    let (mut binaries, mut applying) = (Vec::new(), None);
    for change in changes.iter().copied() {
        match change {
            Machine::Install(name) => install.push(name.as_str()),
            Machine::Uninstall(name) => uninstall.push(name.as_str()),
            Machine::Etc(change) => etc.push(change),
            Machine::Binary(change) => binaries.push(change),
            Machine::Unit(unit) => units.push(unit),
            Machine::CreateUser { name, shell } => users.push((name, shell)),
            Machine::Container(action) => containers.push(action),
            Machine::Applying(wanted) => applying = Some(*wanted),
        }
    }
    let distro = Distro::here()?;
    let (sources, etc): (Vec<&Etc>, Vec<&Etc>) = etc
        .into_iter()
        .partition(|change| distro.configures(change.path()));
    let files = |changes: &[&Etc]| -> Result<()> {
        if changes.is_empty() {
            return Ok(());
        }
        let paths: Vec<&Path> = changes.iter().map(|change| change.path()).collect();
        let task = step(Area::Files, None, &writing(&paths));
        for change in changes {
            change_etc(fleet, change)?;
        }
        task.done(said(&|change| {
            matches!(change, Machine::Etc(etc) if changes.iter().any(|c| std::ptr::eq(*c, etc)))
        }));
        Ok(())
    };
    files(&sources)?;
    if !install.is_empty() {
        let doing = format!("installing {}", style::list(&install));
        let task = step(Area::Packages, None, &doing);
        distro.install(&fleet.aur(), &install)?;
        task.done(said(&|change| matches!(change, Machine::Install(_))));
    }
    let (removals, containers): (Vec<&services::Action>, Vec<&services::Action>) = containers
        .into_iter()
        .partition(|action| action.takes_away());
    if !removals.is_empty() {
        failed.extend(services::run(fleet, &removals, services_mode)?);
    }
    if !uninstall.is_empty() {
        let doing = format!("uninstalling {}", style::list(&uninstall));
        let task = step(Area::Packages, None, &doing);
        let stay = distro.uninstall(&fleet.listed_packages(), &uninstall)?;
        let kept = |name: &str| stay.iter().any(|(stays, _)| stays == name);
        match uninstall.iter().all(|name| kept(name)) {
            true => task.done("kept what others need"),
            false => task.done(said(
                &|change| matches!(change, Machine::Uninstall(name) if !kept(name)),
            )),
        }
        for (_, why) in &stay {
            progress::note(why);
        }
    }
    files(&etc)?;
    if !sources.is_empty() || !etc.is_empty() {
        cmd::root("systemctl", &["daemon-reload"])?;
    }
    let changed: Vec<&Path> = sources
        .iter()
        .chain(&etc)
        .map(|change| change.path())
        .collect();
    let restarted = match binaries.is_empty() {
        true => Vec::new(),
        false => {
            let paths: Vec<&Path> = binaries.iter().map(|change| change.path()).collect();
            let task = step(Area::Binaries, None, &writing(&paths));
            let swapped = release::apply::run(fleet, &binaries)?;
            let deleted = said(&|change| matches!(change, Machine::Binary(Binary::Delete(_))));
            let deleted = (!deleted.is_empty()).then_some(deleted);
            let said: Vec<String> = swapped.said.into_iter().chain(deleted).collect();
            match swapped.failed.is_empty() {
                true => task.done(said.join(", ")),
                false => task.failed(said.join(", "), ""),
            }
            failed.extend(swapped.failed);
            swapped.restarted
        }
    };
    let mut readers = fleet.readers(&changed);
    let timers = systemd::changed_timers(&changed);
    readers.extend(timers.iter().map(String::as_str));
    readers.retain(|unit| !restarted.iter().any(|done| done == unit));
    readers.sort_unstable();
    readers.dedup();
    if !readers.is_empty() {
        let doing = format!("restarting {}", readers.join(", "));
        let task = step(Area::Services, None, &doing);
        cmd::root(
            "systemctl",
            &[&["try-restart", "--"][..], &readers].concat(),
        )?;
        task.done(format!(
            "restarted {}, where running",
            style::list(&readers)
        ));
    }
    if !units.is_empty() {
        let task = step(Area::Services, None, &switching(&units));
        systemctl_batch(&[], &units)?;
        task.done(said(&|change| matches!(change, Machine::Unit(_))));
    }
    for (name, shell) in users {
        let task = step(Area::Users, None, &format!("creating {name}"));
        create_user(name, shell.as_deref())?;
        task.done(format!("created {name}"));
    }
    if !containers.is_empty() {
        failed.extend(services::run(fleet, &containers, services_mode)?);
    }
    if let Some(applying) = applying {
        let task = step(Area::Services, None, "setting automatic apply");
        super::automatic::set(applying)?;
        task.done(said(&|change| matches!(change, Machine::Applying(_))));
    }
    Ok(failed)
}

fn run_member(fleet: &Fleet, member: &Member, changes: &[&User]) -> Result<()> {
    let user = member.user();
    let name = &user.name;
    let shown = (fleet.members.len() > 1).then_some(name.as_str());
    let said = |wanted: &dyn Fn(&User) -> bool| {
        let wanted = changes.iter().filter(|change| wanted(change));
        applied::said(wanted.map(|change| change.done()))
    };
    let (mut account, mut linger, mut installers, mut tools) =
        (Vec::new(), None, Vec::new(), Vec::new());
    let (mut files, mut units, mut init) = (Vec::new(), Vec::new(), false);
    let (mut dconf_write, mut dconf_reset) = (dconf::Entries::new(), Vec::new());
    for change in changes.iter().copied() {
        match change {
            User::InitChezmoi => init = true,
            User::Shell(shell) => account.push(("usermod", vec!["--shell", shell, name])),
            User::Join(group) => account.push(("gpasswd", vec!["--add", name, "--", group])),
            User::Leave(group) => account.push(("gpasswd", vec!["--delete", name, "--", group])),
            User::Linger(on) => linger = Some(*on),
            User::Unit(unit) => units.push(unit),
            User::RunInstaller(name) => installers.push(name),
            User::InstallTool { .. } | User::ReinstallTool { .. } | User::UninstallTool { .. } => {
                tools.push(change)
            }
            User::ApplyFile { path, .. } => files.push(path.as_os_str()),
            User::WriteDconf { key, value, .. } => {
                dconf_write.insert(key.clone(), value.clone());
            }
            User::ResetDconf { key, .. } => dconf_reset.push(key.as_str()),
        }
    }
    if init {
        let task = step(Area::Files, shown, "writing chezmoi's config");
        chezmoi::init(member.user(), &member.chezmoi_config(fleet))?;
        task.done(said(&|change| matches!(change, User::InitChezmoi)));
    }
    if !account.is_empty() || linger.is_some() {
        let task = step(Area::Account, shown, &format!("changing {name}'s"));
        for (program, args) in account {
            cmd::root(program, &args)?;
        }
        match linger {
            Some(true) => cmd::root("loginctl", &["enable-linger", name])?,
            Some(false) => cmd::root("loginctl", &["disable-linger", name])?,
            None => {}
        }
        task.done(said(&|change| {
            matches!(
                change,
                User::Shell(_) | User::Join(_) | User::Leave(_) | User::Linger(_)
            )
        }));
    }
    let tooling = (!installers.is_empty() || !tools.is_empty()).then(|| {
        let tools = tools.iter().filter_map(|change| match change {
            User::InstallTool { tool, .. } | User::ReinstallTool { tool, .. } => Some(tool.name()),
            User::UninstallTool { name, .. } => Some(name.as_str()),
            _ => None,
        });
        let names: Vec<&str> = installers
            .iter()
            .map(|name| name.as_str())
            .chain(tools)
            .collect();
        step(
            Area::Tools,
            shown,
            &format!("changing {}", style::list(&names)),
        )
    });
    for name in installers {
        let installer = member
            .config
            .installers
            .iter()
            .find(|installer| &installer.name == name)
            .with_context(|| format!("{} has no installer {name}", member.path().display()))?;
        tools::run_installer(user, installer)?;
    }
    for change in tools {
        match change {
            User::InstallTool { manager, tool } => tools::install(user, *manager, tool)?,
            User::ReinstallTool { manager, tool } => {
                tools::uninstall(user, *manager, tool.name())?;
                tools::install(user, *manager, tool)?;
            }
            User::UninstallTool { manager, name } => tools::uninstall(user, *manager, name)?,
            _ => unreachable!("only tool changes are collected"),
        }
    }
    if let Some(task) = tooling {
        task.done(said(&|change| {
            matches!(
                change,
                User::RunInstaller(_)
                    | User::InstallTool { .. }
                    | User::ReinstallTool { .. }
                    | User::UninstallTool { .. }
            )
        }));
    }
    if !files.is_empty() {
        let paths: Vec<&Path> = files.iter().map(Path::new).collect();
        let task = step(Area::Files, shown, &writing(&paths));
        let args = [&[OsStr::new("apply"), OsStr::new("--force")], &files[..]].concat();
        cmd::run(As::User(user), "chezmoi", &args)?;
        task.done(said(&|change| matches!(change, User::ApplyFile { .. })));
    }
    let settings = (!dconf_write.is_empty() || !dconf_reset.is_empty())
        .then(|| step(Area::Settings, shown, "writing dconf's"));
    if !units.is_empty() || !dconf_write.is_empty() || !dconf_reset.is_empty() {
        cmd::root(
            "systemctl",
            &["start", &format!("user@{}.service", user.uid)],
        )?;
    }
    if !dconf_write.is_empty() {
        let data = dconf::format(&dconf_write);
        cmd::output_with_input(
            As::User(user).command("dconf", &["load", "/"]),
            "dconf",
            &["load", "/"],
            data.as_bytes(),
        )?;
    }
    match dconf_reset.as_slice() {
        [] => {}
        [key] => cmd::run(As::User(user), "dconf", &["reset", key])?,
        keys => {
            let args = [
                &["-c", "for k; do dconf reset \"$k\" || exit 1; done", "sh"][..],
                keys,
            ]
            .concat();
            cmd::run(As::User(user), "sh", &args)?;
        }
    }
    if let Some(task) = settings {
        task.done(said(&|change| {
            matches!(change, User::WriteDconf { .. } | User::ResetDconf { .. })
        }));
    }
    if !units.is_empty() {
        let task = step(Area::UserServices, shown, &switching(&units));
        let machine = format!("{name}@");
        let scope = ["--user", "--machine", &machine];
        cmd::root("systemctl", &[&scope[..], &["daemon-reload"]].concat())?;
        systemctl_batch(&scope, &units)?;
        task.done(said(&|change| matches!(change, User::Unit(_))));
    }
    Ok(())
}

pub fn create_user(name: &str, shell: Option<&str>) -> Result<()> {
    let mut args = vec!["--create-home"];
    if let Some(shell) = shell {
        args.extend(["--shell", shell]);
    }
    args.extend(["--", name]);
    cmd::root("useradd", &args)
}

fn systemctl_batch(scope: &[&str], units: &[&Unit]) -> Result<()> {
    let mut enable = Vec::new();
    let mut disable = Vec::new();
    for unit in units {
        match unit {
            Unit::Enable(u) => enable.push(u.as_str()),
            Unit::Disable(u) => disable.push(u.as_str()),
        }
    }
    if !enable.is_empty() {
        cmd::root(
            "systemctl",
            &[scope, &["enable", "--now", "--"], &enable[..]].concat(),
        )?;
    }
    if !disable.is_empty() {
        cmd::root(
            "systemctl",
            &[scope, &["disable", "--now", "--"], &disable[..]].concat(),
        )?;
    }
    Ok(())
}

fn change_etc(fleet: &Fleet, change: &Etc) -> Result<()> {
    let path = change.path();
    let run = || match change {
        Etc::Write(_) => {
            let rel = path.strip_prefix(file::ETC)?;
            let source = fleet.etc_source(rel);
            let check = |new: &Path| match fleet.system.etc_checks.get(rel) {
                Some(check) => run_check(check, new).context("the fleet's version fails its check"),
                None => Ok(()),
            };
            if fleet.etc_is_link(rel)? {
                file::link_checked(path, &fs::read_link(&source)?, check)
            } else {
                let mode = fleet.etc_mode(rel)?.0;
                file::write_checked(path, &fleet.etc_contents(rel)?, mode, check)
            }
        }
        Etc::Restore { archive, .. } => {
            let mode = Mode(fs::metadata(path)?.permissions().mode() & 0o7777);
            file::write(path, &archive.shipped(path)?, mode.0)
        }
        Etc::Delete(_) if path.is_dir() => Ok(fs::remove_dir_all(path)?),
        Etc::Delete(_) => Ok(fs::remove_file(path)?),
    };
    run().with_context(|| match change {
        Etc::Write(_) | Etc::Restore { .. } => format!("{} stays as it was", path.display()),
        Etc::Delete(_) => format!("deleting {}", path.display()),
    })
}

fn run_check(check: &[String], new: &Path) -> Result<()> {
    let (program, args) = check
        .split_first()
        .expect("the fleet refuses a check without a command");
    let args: Vec<&OsStr> = args
        .iter()
        .map(OsStr::new)
        .chain([new.as_os_str()])
        .collect();
    cmd::output_within(
        As::Root.command(program, &args),
        program,
        &args,
        CHECK_LIMIT,
    )?;
    Ok(())
}
