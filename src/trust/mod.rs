pub mod commit;
pub mod github;
pub mod recovery;
pub mod sign;
pub mod ssh;
pub mod update;
pub mod verify;

use crate::{
    fleet::{
        self, Fleet, Machine, Repo, TYPES, checkout,
        credentials::{self, Host},
        git::{GIT_DIR, Git, short},
        homes::{self, Home, Reader},
        machines::{self, Entry, Machines, probe_name, same_key},
        stage::{About, Outcome, STAGING},
        sync::CHECKED,
    },
    home::chezmoi,
    probe,
    secrets::{
        AGE, Keys, ROOT_KEY, Recipient, Storage, encrypt_for, key_path, make_key, parse_key_bytes,
        public, root_key, user_key,
    },
    services,
    system::host,
    system::user::User,
    util::file,
    util::output::{self, Block, Row},
    util::prompt::{self, MenuLine, Prompt},
    util::style::{self, Paint, Style},
    util::walk,
};
use age::x25519;
use anyhow::{Context, Result, anyhow, bail};
use std::{
    collections::{HashMap, HashSet},
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Sort {
    Age,
    Ssh,
    Signing,
}

pub struct MachineKey {
    pub name: String,
    pub sort: Sort,
    pub public: String,
    pub target: String,
    pub trusted: bool,
}

pub const SIGNING: &str = "signing";
const PROBE: &str = "probe";
const PROBE_SSH: &str = "probe-ssh";
const ROOT: &str = "root";
const OPTION: &str = "--option";

fn owners(fleet: &Fleet) -> Vec<(String, Option<&User>, PathBuf)> {
    let mut owners = vec![(ROOT.to_owned(), None, fleet.type_dir.clone())];
    for member in &fleet.members {
        owners.push((member.name.clone(), Some(member.user()), member.dir.clone()));
    }
    owners
}

pub fn create_keys(fleet: &Fleet) -> Result<()> {
    if sign::machine_key()?.is_none() {
        sign::create_machine_key()?;
    }
    if probe::unit::runs_here(fleet) {
        for name in [probe::unit::SIGNING, probe::unit::SSH] {
            let path = probe::unit::key_path(name);
            if sign::read_key(&path)?.is_none() {
                sign::create_key(&path)?;
            }
        }
    }
    for (_, user, _) in owners(fleet) {
        match user {
            None if root_key()?.is_none() => drop(make_key(Path::new(ROOT_KEY))?),
            None => {}
            Some(user) => {
                if user_key(user)?.is_none() {
                    user.with_rights(|| make_key(&key_path(user)))?;
                }
                if ssh::user_key(user)?.is_none() {
                    ssh::create_key(user)?;
                }
            }
        }
    }
    Ok(())
}

pub fn machine_keys(fleet: &Fleet) -> Result<Vec<MachineKey>> {
    let entry = fleet.machines.get(&fleet.name);
    let listed = |user: Option<&User>, pick: fn(&machines::UserKeys) -> &Option<String>| {
        entry.and_then(|entry| match user {
            None => entry.keys.age.as_deref(),
            Some(user) => pick(entry.users.get(&user.name)?).as_deref(),
        })
    };
    let mut keys = Vec::new();
    for (name, user, _) in owners(fleet) {
        let target = format!("{}/{name}", fleet.type_name);
        let (age, ssh_pub) = match user {
            None => (root_key()?, None),
            Some(user) => {
                let age_path = key_path(user);
                let ssh_path = ssh::key_path(user);
                let (age_bytes, ssh_bytes) =
                    user.with_rights(|| Ok((file::read(&age_path)?, file::read(&ssh_path)?)))?;
                let age = age_bytes
                    .map(|bytes| parse_key_bytes(&bytes, &age_path))
                    .transpose()?;
                let ssh_pub = ssh_bytes
                    .map(|bytes| {
                        let key = ssh_key::PrivateKey::from_openssh(bytes)
                            .map_err(|e| anyhow!("{}: {e}", ssh_path.display()))?;
                        Ok::<_, anyhow::Error>(key.public_key().to_openssh()?)
                    })
                    .transpose()?;
                (age, ssh_pub)
            }
        };
        if let Some(key) = age {
            let public = public(&key);
            keys.push(MachineKey {
                name: name.clone(),
                sort: Sort::Age,
                trusted: same_key(listed(user, |keys| &keys.age), &public),
                public,
                target: target.clone(),
            });
        }
        if let Some(ssh_public) = ssh_pub {
            keys.push(MachineKey {
                name,
                sort: Sort::Ssh,
                trusted: same_key(listed(user, |keys| &keys.ssh), &ssh_public),
                public: ssh_public,
                target,
            });
        }
    }
    let file = machines::path(Path::new(""), &fleet.name)
        .display()
        .to_string();
    let root_key = |pick: fn(&machines::RootKeys) -> &Option<String>| {
        entry.and_then(|entry| pick(&entry.keys).as_deref())
    };
    if let Some(key) = sign::machine_key()? {
        let public = sign::public(&key)?;
        keys.push(MachineKey {
            name: SIGNING.to_owned(),
            sort: Sort::Signing,
            trusted: same_key(root_key(|keys| &keys.signing), &public),
            public,
            target: file.clone(),
        });
    }
    if probe::unit::runs_here(fleet)
        && let Some(signing) = sign::read_key(&probe::unit::key_path(probe::unit::SIGNING))?
        && let Some(ssh) = sign::read_key(&probe::unit::key_path(probe::unit::SSH))?
    {
        let signing_pub = sign::public(&signing)?;
        let ssh_pub = sign::public(&ssh)?;
        let trusted = same_key(root_key(|keys| &keys.probe), &signing_pub);
        for (name, sort, public, target) in [
            (PROBE, Sort::Signing, signing_pub, file.as_str()),
            (PROBE_SSH, Sort::Ssh, ssh_pub, "GitHub"),
        ] {
            keys.push(MachineKey {
                name: name.to_owned(),
                sort,
                public,
                target: target.to_owned(),
                trusted,
            });
        }
    }
    Ok(keys)
}

pub fn pending(fleet: &Fleet) -> Result<Vec<String>> {
    Ok(pending_from(&machine_keys(fleet)?))
}

pub fn pending_from(keys: &[MachineKey]) -> Vec<String> {
    keys.iter()
        .filter(|key| !key.trusted)
        .map(|key| format!("{}={}", key.name, key.public))
        .collect()
}

pub fn trust_command_from(fleet: &Fleet, keys: &[MachineKey]) -> Option<String> {
    let entries = pending_from(keys);
    let quoted: Vec<String> = entries
        .iter()
        .map(|entry| match entry.contains(' ') {
            true => format!("'{entry}'"),
            false => entry.clone(),
        })
        .collect();
    let options: String = fleet
        .machine
        .options
        .iter()
        .map(|option| format!(" {OPTION} {option}"))
        .collect();
    (!entries.is_empty()).then(|| {
        format!(
            "sudo mothership trust {} {}{options} {}",
            fleet.name,
            fleet.machine.device_type,
            quoted.join(" ")
        )
    })
}

pub fn trust_command(fleet: &Fleet) -> Result<Option<String>> {
    Ok(trust_command_from(fleet, &machine_keys(fleet)?))
}

pub fn options_and_keys(args: &[String]) -> Result<(Vec<String>, &[String])> {
    let mut options = Vec::new();
    let mut rest = args;
    while let [flag, option, after @ ..] = rest
        && flag == OPTION
    {
        if options.contains(option) {
            bail!("{OPTION} {option} is given twice");
        }
        options.push(option.clone());
        rest = after;
    }
    Ok((options, rest))
}

pub fn trust(host: &str, type_name: &str, options: Vec<String>, keys: &[String]) -> Result<()> {
    host::check(host)?;
    let machine = Machine {
        device_type: type_name.to_owned(),
        options,
    };
    let message = format!("Trust {host} as {type_name}");
    let mut uploads = Vec::new();
    let outcome = commit::edit_fleet(&message, |fleet, prompt| {
        let trusted = trust_host(fleet, fleet.keys(), host, &machine, keys, prompt)?;
        uploads = trusted.uploads;
        Ok(trusted.about)
    })?;
    let code = match outcome {
        Outcome::Declined => return Ok(()),
        Outcome::Pushed(commit) => {
            output::done("Pushed");
            commit
        }
        Outcome::Unchanged(commit) | Outcome::Kept(commit) => commit,
    };
    github::add(&checkout::admin()?, &uploads)?;
    let style = Style::stdout();
    println!(
        "{} On {host}, type the code {}",
        style.next(),
        style.paint(short(&code), &[Paint::Bold])
    );
    Ok(())
}

pub struct Trusted {
    pub uploads: Vec<github::Key>,
    pub about: About,
}

pub fn trust_host(
    fleet: &Fleet,
    keys: &Keys,
    host: &str,
    machine: &Machine,
    entries: &[String],
    prompt: &mut Prompt,
) -> Result<Trusted> {
    let file = machines::path(Path::new(""), host);
    let mut entry = match fleet.machines.get(host) {
        Some(known)
            if known.device_type != machine.device_type || known.options != machine.options =>
        {
            bail!(
                "{} says {host} is a {} with options [{}]: change it there",
                file.display(),
                known.device_type,
                known.options.join(", ")
            )
        }
        Some(known) => known.clone(),
        None => Entry::new(&machine.device_type, &machine.options),
    };
    let mut uploads = Vec::new();
    let mut rows = Vec::new();
    let mut logins = Vec::new();
    for pair in entries {
        let (name, key) = pair
            .split_once('=')
            .with_context(|| format!("{pair} isn't <name>=<key>"))?;
        let lists = |what: &str| format!("{} lists another {what} for {host}", file.display());
        match name {
            PROBE => {
                if set(&mut entry.keys.probe, ssh::normalize(key)?, || {
                    lists("probe key")
                })? {
                    rows.push(Row::new(
                        "probe",
                        "changes the versions of the fleet's images",
                    ));
                }
            }
            PROBE_SSH => uploads.push(github::Key {
                title: github::title(host, PROBE),
                public: ssh::normalize(key)?,
                kind: github::Use::Deploy,
            }),
            SIGNING => {
                let public = ssh::normalize(key)?;
                if set(&mut entry.keys.signing, public.clone(), || {
                    lists("signing key")
                })? {
                    let signs = ask_reach(fleet, host, &machine.device_type, prompt)?;
                    rows.push(Row::new("signs", signs.to_string()));
                    entry.signs = Some(signs);
                }
                uploads.push(github::Key {
                    title: host.to_owned(),
                    public,
                    kind: github::Use::Signing,
                });
            }
            ROOT if key.starts_with("ssh-") => {
                bail!("root has no SSH key in the fleet, only its users do")
            }
            ROOT => {
                age_key(key)?;
                set(&mut entry.keys.age, key.to_owned(), || {
                    lists("age key of root")
                })?;
            }
            user if key.starts_with("ssh-") => {
                let public = ssh::normalize(key)?;
                let slot = &mut entry.users.entry(user.to_owned()).or_default().ssh;
                if set(slot, public.clone(), || {
                    lists(&format!("SSH key of {user}"))
                })? {
                    logins.push(user);
                }
                uploads.push(github::Key {
                    title: github::title(host, user),
                    public,
                    kind: github::Use::Login,
                });
            }
            user => {
                age_key(key)?;
                let slot = &mut entry.users.entry(user.to_owned()).or_default().age;
                set(slot, key.to_owned(), || {
                    lists(&format!("age key of {user}"))
                })?;
            }
        }
    }
    let mut after = fleet.machines.clone();
    after.insert(host, entry.clone());
    after.check(&fleet.dir)?;
    Machines::check_options(&fleet.dir, &entry)?;
    let changed = changed_readers(fleet, &after)?;
    let counts = reseal(fleet, keys, &after, &changed, &mut Readers::new(prompt))?;
    after.write(&fleet.dir, host)?;
    let own = format!("{}/", machine.device_type);
    let opens = changed
        .iter()
        .zip(counts)
        .filter(|(_, count)| *count > 0)
        .map(|(reader, count)| {
            let reader = reader.to_string();
            (
                count,
                reader.strip_prefix(&own).unwrap_or(&reader).to_owned(),
            )
        })
        .enumerate()
        .map(|(i, (count, reader))| match i {
            0 => format!("{} of {reader}", style::count(count, "secret")),
            _ => format!("{count} of {reader}"),
        });
    let opens: Vec<String> = opens.collect();
    if !opens.is_empty() {
        rows.push(Row::new("opens", style::list(&opens)));
    }
    if !logins.is_empty() {
        rows.push(Row::new("ssh", style::list(&logins)));
    }
    let about = About {
        rows,
        ..About::default()
    };
    Ok(Trusted { uploads, about })
}

fn set(slot: &mut Option<String>, key: String, taken: impl Fn() -> String) -> Result<bool> {
    match slot {
        None => {
            *slot = Some(key);
            Ok(true)
        }
        Some(known) if same_key(Some(known), &key) => Ok(false),
        Some(_) => bail!("{}: retire it first", taken()),
    }
}

fn age_key(key: &str) -> Result<()> {
    key.parse::<x25519::Recipient>()
        .map(drop)
        .map_err(|e| anyhow!("{key}: {e}"))
}

fn ask_reach(
    fleet: &Fleet,
    host: &str,
    type_name: &str,
    prompt: &mut Prompt,
) -> Result<sign::Reach> {
    let own = format!("{}/{type_name}", fleet::TYPES);
    println!("What may {host} sign?");
    let lines = [
        MenuLine::new("Enter", &own, ""),
        MenuLine::new("*", "everything", ""),
    ];
    prompt::show_menu(&lines, &[]);
    let folders = Style::stdout().paint("or folders, separated by spaces", &[Paint::Dim]);
    println!("  {folders}");
    loop {
        let answer = prompt.line_or_empty("")?;
        let words: Vec<&str> = match answer.as_str() {
            "" => vec![own.as_str()],
            "*" => Vec::new(),
            folders => folders.split_whitespace().collect(),
        };
        match reach(fleet, &words) {
            Ok(reach) => {
                println!();
                return Ok(reach);
            }
            Err(e) => output::failed(format!("{e:#}")),
        }
    }
}

fn reach(fleet: &Fleet, folders: &[&str]) -> Result<sign::Reach> {
    let reach = sign::Reach::parse(folders)?;
    if let sign::Reach::Folders(folders) = &reach {
        for folder in folders {
            if !fleet.dir.join(folder).is_dir() {
                bail!("the fleet has no folder {}", folder.display());
            }
        }
    }
    if reach == sign::Reach::Versions {
        bail!("only the probe signs versions alone");
    }
    Ok(reach)
}

fn changed_readers(fleet: &Fleet, after: &Machines) -> Result<Vec<Reader>> {
    Ok(homes::readers(&fleet.dir)?
        .into_iter()
        .filter(|reader| fleet.machines.recipients(reader) != after.recipients(reader))
        .collect())
}

pub fn retire(host: &str) -> Result<()> {
    host::check(host)?;
    let outcome = commit::edit_fleet(&format!("Retire {host}"), |fleet, _| {
        retire_host(fleet, host)
    })?;
    match outcome {
        Outcome::Declined => Ok(()),
        Outcome::Unchanged(_) | Outcome::Kept(_) | Outcome::Pushed(_) => {
            outcome.say();
            github::remove(&checkout::admin()?, host)
        }
    }
}

fn retire_host(fleet: &Fleet, host: &str) -> Result<About> {
    let mut after = fleet.machines.clone();
    let entry = after
        .remove(host)
        .with_context(|| format!("the fleet has no machine {host}"))?;
    let changed = changed_readers(fleet, &after)?;
    after.write(&fleet.dir, host)?;
    let mut about = About::default();
    for (name, key) in [
        (host.to_owned(), &entry.keys.signing),
        (probe_name(host), &entry.keys.probe),
    ] {
        if key.is_some() {
            about.rows.push(Row::new(
                "signs",
                format!("{name} signs nothing from now on"),
            ));
        }
    }
    let mut readable = Vec::new();
    let cred_readers = credential_readers(&fleet.dir)?;
    for reader in &changed {
        let secrets = secrets_of(fleet, reader, &cred_readers)?;
        let rows = secrets
            .iter()
            .map(|secret| Row::new(reader.to_string(), &secret.shown));
        readable.extend(rows);
    }
    about.blocks.push(Block {
        title: "Change these secrets, since the machine can still open them",
        paint: Paint::Yellow,
        rows: readable,
    });
    fleet::check_logins(&fleet.dir).with_context(|| format!("{host} stays"))?;
    Ok(about)
}

pub fn reseal_everything(fleet: &Fleet, keys: &Keys, prompt: &mut Prompt) -> Result<()> {
    let all = homes::readers(&fleet.dir)?;
    reseal(
        fleet,
        keys,
        &fleet.machines,
        &all,
        &mut Readers::new(prompt),
    )?;
    Ok(())
}

fn reader(fleet: &Fleet, text: &str) -> Result<Reader> {
    let (type_name, user) = text
        .split_once('/')
        .with_context(|| format!("{text} is not <type>/root or <type>/<user>"))?;
    fleet::check_name(type_name)?;
    if !fleet::type_dir(&fleet.dir, type_name).is_dir() {
        bail!("the fleet has no type {type_name}");
    }
    if user == ROOT {
        return Ok(Reader::Root(type_name.to_owned()));
    }
    let home = Home {
        type_name: type_name.to_owned(),
        user: user.to_owned(),
    };
    fleet::check_name(user)?;
    if !home.dir(&fleet.dir).is_dir() {
        bail!("{type_name} has no user {user}");
    }
    Ok(Reader::Home(home))
}

pub fn guards_secrets(fleet: &Fleet, text: &str) -> Result<bool> {
    let cred_readers = credential_readers(&fleet.dir)?;
    Ok(!secrets_of(fleet, &reader(fleet, text)?, &cred_readers)?.is_empty())
}

pub struct Readers<'p> {
    pub prompt: &'p mut Prompt,
    approved: Vec<(PathBuf, Reader)>,
    checked_base: Option<String>,
    written_links: HashMap<String, HashMap<PathBuf, Vec<Reader>>>,
}

impl<'p> Readers<'p> {
    pub fn new(prompt: &'p mut Prompt) -> Self {
        Readers {
            prompt,
            approved: Vec::new(),
            checked_base: None,
            written_links: HashMap::new(),
        }
    }

    pub fn approve(&mut self, fleet: &Fleet, source: &Path) -> Result<()> {
        self.approve_with(fleet, source, None)
    }

    fn approve_with(
        &mut self,
        fleet: &Fleet,
        source: &Path,
        index: Option<&homes::SharedIndex>,
    ) -> Result<()> {
        if !fs::symlink_metadata(source)?.is_symlink() {
            return Ok(());
        }
        let shared = homes::target(&fleet.dir, source)?;
        let Some(before) = self.linked_when_written(&fleet.dir, &shared)? else {
            return Ok(());
        };
        let shown = shared.strip_prefix(&fleet.dir).unwrap_or(&shared).display();
        let current_owners = match index {
            Some(index) => index.owners(&fleet.dir, source)?,
            None => homes::owners(&fleet.dir, source)?,
        };
        for reader in current_owners {
            let known = before.contains(&reader)
                || self.approved.contains(&(shared.clone(), reader.clone()));
            if known {
                continue;
            }
            let question = format!(
                "{reader} links {shown}, which was never encrypted for it. Let {reader} open it"
            );
            if !self.prompt.confirm(&question)? {
                bail!("{shown} stays closed to {reader}: remove its link from {reader} first");
            }
            self.approved.push((shared.clone(), reader));
        }
        Ok(())
    }

    fn linked_when_written(&mut self, dir: &Path, file: &Path) -> Result<Option<Vec<Reader>>> {
        if dir != Path::new(STAGING) {
            return Ok(None);
        }
        let git = Git::at(GIT_DIR);
        let base = match &self.checked_base {
            Some(base) => base.clone(),
            None => {
                let base = git
                    .rev(CHECKED)?
                    .context("this machine has checked no commit")?;
                self.checked_base = Some(base.clone());
                base
            }
        };
        let rel = file.strip_prefix(dir)?;
        let rel_text = rel
            .to_str()
            .context("a shared file whose name isn't UTF-8")?;
        let written = git.out(&["log", "-1", "--format=%H", &base, "--", rel_text])?;
        if written.is_empty() {
            return Ok(None);
        }
        if !self.written_links.contains_key(&written) {
            let links = symlink_readers_at(&git, &written)?;
            self.written_links.insert(written.clone(), links);
        }
        Ok(Some(
            self.written_links[&written]
                .get(rel)
                .cloned()
                .unwrap_or_default(),
        ))
    }
}

fn symlink_readers_at(git: &Git, commit: &str) -> Result<HashMap<PathBuf, Vec<Reader>>> {
    let listing = git.out(&["ls-tree", "-r", "-z", commit, "--", TYPES])?;
    let mut symlinks = Vec::new();
    let mut oids = Vec::new();
    for entry in listing.split('\0').filter(|entry| !entry.is_empty()) {
        let Some((meta, path)) = entry.split_once('\t') else {
            bail!("git ls-tree printed {entry}");
        };
        let [mode, _, blob] = meta.split(' ').collect::<Vec<_>>()[..] else {
            bail!("git ls-tree printed {entry}");
        };
        if mode != "120000" {
            continue;
        }
        let path = Path::new(path);
        let Ok(reader) = homes::owner(Path::new(""), path) else {
            continue;
        };
        symlinks.push((path.to_path_buf(), reader));
        oids.push(blob.to_owned());
    }
    let targets = git.objects_batch(&oids)?;
    let mut by_target: HashMap<PathBuf, Vec<Reader>> = HashMap::new();
    for ((path, reader), target_bytes) in symlinks.into_iter().zip(targets) {
        let Some(bytes) = target_bytes else {
            continue;
        };
        let target = String::from_utf8(bytes)?.trim_end().to_owned();
        let mut resolved = PathBuf::new();
        for part in path.parent().unwrap_or(&path).join(target).components() {
            match part {
                std::path::Component::ParentDir => drop(resolved.pop()),
                std::path::Component::Normal(name) => resolved.push(name),
                _ => {}
            }
        }
        by_target.entry(resolved).or_default().push(reader);
    }
    Ok(by_target)
}

pub fn readers_list(repo: &Repo, source: &Path) -> Result<Vec<String>> {
    keys_of(repo, &homes::owners(&repo.dir, source)?)
}

pub fn keys_of(repo: &Repo, readers: &[Reader]) -> Result<Vec<String>> {
    Ok(repo
        .sealed(readers)?
        .into_iter()
        .map(|recipient| recipient.key)
        .collect())
}

pub fn sealed_list(repo: &Repo, source: &Path) -> Result<Vec<Recipient>> {
    let readers = homes::owners(&repo.dir, source)?;
    repo.sealed(&readers)
}

fn reseal(
    fleet: &Fleet,
    keys: &Keys,
    machines: &Machines,
    readers: &[Reader],
    approvals: &mut Readers,
) -> Result<Vec<usize>> {
    let index = homes::SharedIndex::load(&fleet.dir)?;
    let cred_readers = credential_readers(&fleet.dir)?;
    let mut all: Vec<(PathBuf, Secret)> = Vec::new();
    let mut seen_files: HashSet<PathBuf> = HashSet::new();
    let mut counts = Vec::with_capacity(readers.len());
    for reader in readers {
        let found = secrets_of(fleet, reader, &cred_readers)?;
        counts.push(found.len());
        for secret in found {
            let file = match fs::symlink_metadata(&secret.path)?.is_symlink() {
                true => homes::target(&fleet.dir, &secret.path)?,
                false => secret.path.clone(),
            };
            if seen_files.insert(file.clone()) {
                all.push((file, secret));
            }
        }
    }
    if all.is_empty() {
        return Ok(counts);
    }
    let recovery = Some(fleet.named_recovery()?);
    let mut jobs = Vec::with_capacity(all.len());
    for (file, secret) in &all {
        approvals.approve_with(fleet, &secret.path, Some(&index))?;
        let owners = owners_cached(fleet, &secret.path, &index, &cred_readers)?;
        let recipients = machines.sealed(&owners, recovery);
        jobs.push((file.as_path(), recipients));
    }
    let sealed = crate::util::parallel::map(&jobs, |(file, recipients)| {
        Ok((*file, encrypt_for(recipients, &keys.decrypt(file)?)?))
    })?;
    for (file, bytes) in sealed {
        let mode = fs::metadata(file)?.permissions().mode() & 0o7777;
        file::write(file, &bytes, mode).with_context(|| format!("writing {}", file.display()))?;
    }
    Ok(counts)
}

struct Secret {
    shown: String,
    path: PathBuf,
}

fn credential_readers(fleet_dir: &Path) -> Result<HashMap<Host, Vec<Reader>>> {
    let mut map = HashMap::new();
    for host in Host::ALL {
        let path = credentials::path(fleet_dir, host);
        if fs::symlink_metadata(&path).is_ok() {
            map.insert(host, credentials::readers(fleet_dir, host)?);
        }
    }
    Ok(map)
}

fn owners_cached(
    fleet: &Fleet,
    path: &Path,
    index: &homes::SharedIndex,
    cred_readers: &HashMap<Host, Vec<Reader>>,
) -> Result<Vec<Reader>> {
    if let Some(host) = credentials::host_of(&fleet.dir, path) {
        return match cred_readers.get(&host) {
            Some(list) => Ok(list.clone()),
            None => credentials::readers(&fleet.dir, host),
        };
    }
    index.owners(&fleet.dir, path)
}

fn secrets_of(
    fleet: &Fleet,
    reader: &Reader,
    cred_readers: &HashMap<Host, Vec<Reader>>,
) -> Result<Vec<Secret>> {
    let mut all = Vec::new();
    match reader {
        Reader::Root(type_name) => {
            let type_dir = fleet::type_dir(&fleet.dir, type_name);
            for file in fleet::etc_files(&type_dir)? {
                if !file.template && file.storage == Storage::Encrypted {
                    let shown = Path::new(file::ETC).join(&file.rel).display().to_string();
                    all.push(Secret {
                        shown,
                        path: file.source,
                    });
                }
            }
            for path in fleet::etc_secrets(&type_dir)? {
                let shown = path.strip_prefix(&fleet.dir)?.display().to_string();
                all.push(Secret { shown, path });
            }
            for path in services::sealed(&type_dir)? {
                let shown = path.strip_prefix(&fleet.dir)?.display().to_string();
                all.push(Secret { shown, path });
            }
            all.extend(credentials_of(fleet, reader, cred_readers)?);
        }
        Reader::Machine(_) => all.extend(credentials_of(fleet, reader, cred_readers)?),
        Reader::Home(home) => {
            let source = home.source(&fleet.dir);
            for rel in walk::files(&source)? {
                if let Some(shown) = home_secret(&rel) {
                    all.push(Secret {
                        shown,
                        path: source.join(&rel),
                    });
                }
            }
        }
    }
    all.sort_by(|a, b| a.shown.cmp(&b.shown));
    Ok(all)
}

fn credentials_of(
    fleet: &Fleet,
    reader: &Reader,
    cred_readers: &HashMap<Host, Vec<Reader>>,
) -> Result<Vec<Secret>> {
    let mut all = Vec::new();
    for host in Host::ALL {
        let path = credentials::path(&fleet.dir, host);
        if cred_readers
            .get(&host)
            .is_some_and(|readers| readers.contains(reader))
        {
            let shown = path.strip_prefix(&fleet.dir)?.display().to_string();
            all.push(Secret { shown, path });
        }
    }
    Ok(all)
}

fn home_secret(rel: &Path) -> Option<String> {
    let secret = match rel.starts_with(homes::SECRETS) {
        true => rel.to_string_lossy().ends_with(AGE),
        false => chezmoi::target_of(rel).encrypted,
    };
    secret.then(|| homes::shown(rel))
}

#[cfg(test)]
#[path = "../../tests/trust/mod.rs"]
mod tests;
