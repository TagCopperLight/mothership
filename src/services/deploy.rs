use super::{
    COMPOSE, Check, Pin, Published, Rendered, SECRETS, Service, compose,
    confirm::Unconfirmed,
    docker::{Engine, Failure, Health, Project},
    link,
    owner::{self, Owners},
    port::{self, Bound},
    state::{Deployed, Pins, Problem, State, Step, Update, Waiting},
};
use crate::{
    fleet::Fleet,
    util::file,
    util::hash,
    util::log::{self, Level},
    util::progress::{self, Task},
    util::style,
    util::walk,
};
use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};

pub const PROJECTS: &str = "/var/lib/mothership/services";
pub const OVERRIDE: &str = "mothership.json";
pub const OWN: &str = "x-mothership";

pub type Lookup = fn(&str) -> Result<Vec<std::net::IpAddr>>;

pub struct Places {
    pub projects: PathBuf,
    pub data: PathBuf,
    pub owner: (u32, u32),
    pub lookup: Lookup,
}

impl Places {
    pub fn here() -> Result<Places> {
        let owner = super::account::user()?.map_or((0, 0), |user| (user.uid, user.gid));
        Ok(Places {
            projects: PathBuf::from(PROJECTS),
            data: PathBuf::from(super::DATA),
            owner,
            lookup: port::addresses,
        })
    }

    pub fn project(&self, name: &str) -> PathBuf {
        self.projects.join(name)
    }

    pub fn previous(&self, name: &str) -> PathBuf {
        self.projects.join(format!(".{name}.previous"))
    }

    pub fn data(&self, name: &str) -> PathBuf {
        self.data.join(name)
    }
}

#[derive(Debug, PartialEq)]
pub enum Outcome {
    Started,
    Updated,
    Unhealthy(Failure),
    RolledBack(Failure),
    Blocked(String),
    Refused(String),
    Waiting(String),
}

impl Outcome {
    fn level(&self) -> Level {
        match self {
            Outcome::Started | Outcome::Updated | Outcome::Waiting(_) => Level::Info,
            Outcome::Unhealthy(_)
            | Outcome::RolledBack(_)
            | Outcome::Blocked(_)
            | Outcome::Refused(_) => Level::Warn,
        }
    }

    fn said(&self, several: bool, changes: &[Changed]) -> String {
        match self {
            Outcome::Started => format!("Installed {}", running(several, changes)),
            Outcome::Updated => updated(several, changes),
            Outcome::Unhealthy(failure) => format!("Started, but {}", failure.said),
            Outcome::RolledBack(failure) => {
                format!("Update failed and rolled back: {}", failure.said)
            }
            Outcome::Blocked(pins) => {
                format!("Left alone: {pins} failed its health check here before")
            }
            Outcome::Refused(why) => format!("Left alone: {why}"),
            Outcome::Waiting(interface) => {
                format!("Waits for {interface} to have an address, and starts then")
            }
        }
    }

    fn failure(&self) -> Option<&Failure> {
        match self {
            Outcome::Unhealthy(failure) | Outcome::RolledBack(failure) => Some(failure),
            _ => None,
        }
    }
}

type Changed<'a> = (&'a str, Option<&'a Pin>, &'a Pin);

fn named(several: bool, image: &str, version: &str) -> String {
    match several {
        true => format!("{image} {version}"),
        false => version.to_owned(),
    }
}

fn running(several: bool, changes: &[Changed]) -> String {
    let versions: Vec<String> = changes
        .iter()
        .map(|(image, _, pin)| named(several, image, &pin.version))
        .collect();
    style::list(&versions)
}

fn updated(several: bool, changes: &[Changed]) -> String {
    let (mut moved, mut rebuilt, mut added) = (Vec::new(), Vec::new(), Vec::new());
    for (image, old, new) in changes {
        match old {
            Some(old) if old.version != new.version => moved.push(named(
                several,
                image,
                &format!("{} → {}", old.version, new.version),
            )),
            Some(_) => rebuilt.push(format!("{image} {} (new build, same version)", new.version)),
            None => added.push(format!("{image} {}", new.version)),
        }
    }
    let parts: Vec<String> = [("updated", moved), ("refreshed", rebuilt), ("added", added)]
        .into_iter()
        .filter(|(_, things)| !things.is_empty())
        .map(|(verb, things)| format!("{verb} {}", style::list(&things)))
        .collect();
    match parts.is_empty() {
        true => "Applied new settings".to_owned(),
        false => style::capitalize(&style::list(&parts)),
    }
}

fn topic(name: &str) -> String {
    format!("services/{name}")
}

fn short_digest(digest: &str) -> &str {
    let bare = digest.strip_prefix("sha256:").unwrap_or(digest);
    &bare[..bare.len().min(12)]
}

fn report_text(outcome: &Outcome, before: Option<&Deployed>, after: &Deployed) -> String {
    let prev = before.map(|b| &b.running);
    let mut changes: Vec<Changed> = Vec::new();
    for (image, pin) in &after.running {
        let old = prev.and_then(|running| running.get(image));
        if old != Some(pin) {
            changes.push((image.as_str(), old, pin));
        }
    }
    let title = style::clean(&outcome.said(after.running.len() > 1, &changes));
    let mut lines = Vec::new();
    match outcome {
        Outcome::Updated => {
            if changes.is_empty() {
                lines.push("Configuration updated".to_owned());
            } else {
                for (image, old, new) in &changes {
                    let detail = match old {
                        Some(old) if old.version != new.version => {
                            format!("{} → {}", old.version, new.version)
                        }
                        Some(_) => {
                            format!("{} (digest {})", new.version, short_digest(&new.digest))
                        }
                        None => format!("{} ({})", new.version, short_digest(&new.digest)),
                    };
                    lines.push(format!("{image}: {detail}"));
                }
            }
        }
        Outcome::Started => {
            for (image, pin) in &after.running {
                lines.push(format!(
                    "{image}: {} ({})",
                    pin.version,
                    short_digest(&pin.digest)
                ));
            }
        }
        _ => {
            for (image, pin) in &after.running {
                lines.push(format!(
                    "Running {image}: {} ({})",
                    pin.version,
                    short_digest(&pin.digest)
                ));
            }
        }
    }
    let mut body = Vec::new();
    if let Some(failure) = outcome.failure()
        && failure.said != failure.full
    {
        body.push(failure.full.clone());
    }
    if !lines.is_empty() {
        body.push(lines.join("\n"));
    }
    [vec![title], body].concat().join("\n\n")
}

pub fn removed(places: &Places, name: &str, task: Task) {
    let kept = places.data(name);
    task.done(format!("removed, keeping {}", kept.display()));
    log::journal(
        Level::Info,
        &topic(name),
        &format!("Removed, keeping {}", kept.display()),
    );
}

pub fn started(name: &str) {
    log::journal(Level::Info, &topic(name), "Started");
}

pub fn fingerprint(service: &Service, rendered: &Rendered) -> String {
    let mut fields = hash::Fields::new();
    for (name, image) in &service.images {
        for part in [name, &image.version, &image.digest] {
            fields.add(part.as_bytes());
        }
        for published in &image.ports {
            fields.add(published.to_string().as_bytes());
        }
        if let Some(health) = &image.health {
            for arg in health.command() {
                fields.add(arg.as_bytes());
            }
        }
    }
    for link in &service.links {
        fields.add(link.network().as_bytes());
    }
    for (rel, bytes) in &rendered.files {
        fields.add(rel.as_os_str().as_encoded_bytes());
        fields.add(bytes);
    }
    for (name, bytes) in &rendered.secrets {
        fields.add(name.as_bytes());
        fields.add(bytes);
    }
    fields.finish()
}

pub fn edited(places: &Places, name: &str, entry: &Deployed) -> Result<Vec<PathBuf>> {
    let dir = places.project(name);
    let mut edited = Vec::new();
    for (rel, written) in &entry.files {
        let path = dir.join(rel);
        let now = file::if_found(fs::read(&path))
            .with_context(|| format!("reading {}", path.display()))?;
        if let Some(bytes) = now
            && hash::md5(&bytes) != *written
        {
            edited.push(rel.clone());
        }
    }
    Ok(edited)
}

fn write_files(
    places: &Places,
    wanted: &Wanted,
    before: &Deployed,
) -> Result<BTreeMap<PathBuf, String>> {
    let (service, rendered) = (wanted.service, wanted.rendered);
    let dir = places.project(&service.name);
    private_dir(&dir, places.owner.1)?;
    let edited = edited(places, &service.name, before)?;
    let mut files: BTreeMap<PathBuf, &[u8]> = rendered
        .files
        .iter()
        .map(|(rel, bytes)| (rel.clone(), &bytes[..]))
        .collect();
    if files.contains_key(Path::new(OVERRIDE)) {
        bail!(
            "{}/{OVERRIDE} is mothership's own file",
            service.dir.display()
        );
    }
    for (name, bytes) in &rendered.secrets {
        files.insert(Path::new(SECRETS).join(name), bytes);
    }
    let mut written = BTreeMap::new();
    for (rel, bytes) in &files {
        if edited.contains(rel) && !wanted.overwrite.contains(rel) {
            written.insert(rel.clone(), before.files[rel].clone());
            continue;
        }
        let path = dir.join(rel);
        let md5 = hash::md5(bytes);
        if before.files.get(rel) == Some(&md5) && !edited.contains(rel) && path.is_file() {
            written.insert(rel.clone(), md5);
            continue;
        }
        file::write(&path, bytes, 0o644).with_context(|| format!("writing {}", path.display()))?;
        written.insert(rel.clone(), md5);
    }
    for rel in before.files.keys() {
        if !files.contains_key(rel) && !edited.contains(rel) {
            file::remove_if_found(&dir.join(rel))?;
        }
    }
    Ok(written)
}

fn private_dir(dir: &Path, gid: u32) -> Result<()> {
    fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    std::os::unix::fs::chown(dir, None, Some(gid))
        .with_context(|| format!("giving {} to the services account", dir.display()))?;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o750))?;
    Ok(())
}

#[derive(Clone, Copy)]
enum Stage<'a> {
    Checked,
    Published(&'a Value),
}

fn write_override(
    places: &Places,
    service: &Service,
    pins: &Pins,
    stage: Stage,
) -> Result<BTreeMap<String, String>> {
    let mut images = BTreeMap::new();
    let mut services = serde_json::Map::new();
    let (mut joined, declared) = match stage {
        Stage::Checked => Default::default(),
        Stage::Published(checked) => link::join(service, checked)?,
    };
    let mut published = serde_json::Map::new();
    let mut health = BTreeMap::new();
    for (name, pin) in pins {
        let image = service
            .images
            .get(name)
            .with_context(|| format!("{} no longer pins images.{name}", service.name))?;
        let mut entry = serde_json::json!({ "image": image.reference(pin) });
        if let Some(networks) = joined.remove(name) {
            entry["networks"] = networks;
        }
        if let Stage::Published(_) = stage {
            entry["ports"] = match port::bind(&image.ports, &places.lookup)? {
                Bound::Ready(entries) => entries.into(),
                Bound::Waiting(interface) => bail!(
                    "{} publishes on {interface}, which lost its address: apply again once it \
                     has one",
                    service.name
                ),
            };
        }
        images.insert(name.clone(), image.reference(pin));
        services.insert(name.clone(), entry);
        published.insert(name.clone(), serde_json::to_value(&image.ports)?);
        if let Some(check) = &image.health {
            health.insert(name.clone(), check.clone());
        }
    }
    let mut config = serde_json::json!({
        "services": services,
        OWN: { "ports": published, "health": health },
    });
    if !declared.is_empty() {
        config["networks"] = declared.into();
    }
    write_config(places, &service.name, &config)?;
    Ok(images)
}

pub fn write_config(places: &Places, name: &str, config: &serde_json::Value) -> Result<()> {
    let text = serde_json::to_string_pretty(config)?;
    file::write(&places.project(name).join(OVERRIDE), text.as_bytes(), 0o644)
}

pub enum Binding {
    Current,
    Stale(Value),
    Waiting(String),
}

pub struct Bindings {
    pub binding: Binding,
    pub interfaces: BTreeSet<String>,
}

fn read_override(places: &Places, name: &str) -> Result<(PathBuf, Value)> {
    let path = places.project(name).join(OVERRIDE);
    let text = fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
    let config =
        serde_json::from_slice(&text).with_context(|| format!("reading {}", path.display()))?;
    Ok((path, config))
}

fn checks(places: &Places, name: &str) -> Result<BTreeMap<String, Check>> {
    let (path, config) = read_override(places, name)?;
    let health: Option<BTreeMap<String, Check>> =
        serde_json::from_value(config[OWN]["health"].clone())
            .with_context(|| format!("reading {OWN} in {}", path.display()))?;
    Ok(health.unwrap_or_default())
}

pub fn binding(places: &Places, name: &str) -> Result<Bindings> {
    binding_with(places, name, &places.lookup)
}

pub fn binding_with(
    places: &Places,
    name: &str,
    lookup: &dyn Fn(&str) -> Result<Vec<std::net::IpAddr>>,
) -> Result<Bindings> {
    let (path, mut config) = read_override(places, name)?;
    let own = config
        .get(OWN)
        .with_context(|| format!("{} has no {OWN}", path.display()))?;
    let declared: BTreeMap<String, Vec<Published>> =
        serde_json::from_value(own["ports"].clone())
            .with_context(|| format!("reading {OWN} in {}", path.display()))?;
    let interfaces = declared
        .values()
        .flatten()
        .filter_map(|p| p.network.interface().map(str::to_owned))
        .collect();
    let mut stale = false;
    for (service, ports) in &declared {
        let entries = match port::bind(ports, lookup)? {
            Bound::Ready(entries) => Value::from(entries),
            Bound::Waiting(interface) => {
                return Ok(Bindings {
                    binding: Binding::Waiting(interface),
                    interfaces,
                });
            }
        };
        let current = &mut config["services"][service]["ports"];
        let current_entries = current.as_array().map_or(&[][..], Vec::as_slice);
        if current_entries != entries.as_array().expect("built as an array").as_slice() {
            *current = entries;
            stale = true;
        }
    }
    Ok(Bindings {
        binding: match stale {
            true => Binding::Stale(config),
            false => Binding::Current,
        },
        interfaces,
    })
}

fn data_dir(places: &Places, name: &str, first: bool) -> Result<PathBuf> {
    let data = places.data(name);
    match fs::symlink_metadata(&data) {
        Err(_) => {
            fs::create_dir_all(&places.data)?;
            fs::create_dir(&data).with_context(|| format!("creating {}", data.display()))?;
        }
        Ok(meta) if meta.is_symlink() => bail!("{} is a link", data.display()),
        Ok(_) if first => give_tree(&data, places.owner)?,
        Ok(_) => return Ok(data),
    }
    std::os::unix::fs::lchown(&data, Some(places.owner.0), Some(places.owner.1))
        .with_context(|| format!("giving {} to the services account", data.display()))?;
    fs::set_permissions(&data, fs::Permissions::from_mode(0o700))?;
    Ok(data)
}

fn give_tree(dir: &Path, (uid, gid): (u32, u32)) -> Result<()> {
    for entry in fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
        let entry = entry?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)?;
        if meta.uid() != uid || meta.gid() != gid {
            std::os::unix::fs::lchown(&path, Some(uid), Some(gid))
                .with_context(|| format!("giving {} to the services account", path.display()))?;
        }
        if meta.is_dir() {
            give_tree(&path, (uid, gid))?;
        }
    }
    Ok(())
}

pub fn env(rendered: &Rendered) -> Vec<(String, String)> {
    variables(
        rendered
            .secrets
            .iter()
            .map(|(name, bytes)| (name.clone(), &bytes[..])),
    )
}

pub fn written_env(places: &Places, name: &str) -> Result<Vec<(String, String)>> {
    let dir = places.project(name).join(SECRETS);
    let mut secrets = Vec::new();
    for rel in walk::files(&dir)? {
        let path = dir.join(&rel);
        let bytes = fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
        secrets.push((rel.to_string_lossy().into_owned(), bytes));
    }
    Ok(variables(
        secrets
            .iter()
            .map(|(name, bytes)| (name.clone(), &bytes[..])),
    ))
}

fn variables<'a>(secrets: impl Iterator<Item = (String, &'a [u8])>) -> Vec<(String, String)> {
    secrets
        .filter_map(|(name, bytes)| {
            let value = std::str::from_utf8(bytes).ok()?.trim_end_matches('\n');
            Some((
                format!("SECRET_{}", name.to_uppercase().replace('-', "_")),
                value.to_owned(),
            ))
        })
        .collect()
}

pub struct Wanted<'a> {
    pub service: &'a Service,
    pub key: String,
    pub rendered: &'a Rendered,
    pub fleet: String,
    pub overwrite: Vec<PathBuf>,
}

pub type Save<'a> = &'a mut dyn FnMut(&Deployed) -> Result<()>;

pub fn deploy(
    engine: &dyn Engine,
    places: &Places,
    wanted: &Wanted,
    before: Option<&Deployed>,
    unconfirmed: &mut Unconfirmed,
    save: Save,
) -> Result<(Deployed, Outcome)> {
    let service = wanted.service;
    let name = &service.name;
    let mut entry = before.cloned().unwrap_or_default();
    if entry.update.is_some() {
        let why = Failure::plain("its last update didn't finish");
        let after = roll_back(engine, places, name, &mut entry, save).with_context(|| {
            format!("{name}'s last update didn't finish, and putting it back failed")
        })?;
        return Ok((
            rolled_back(entry, &why.full, after),
            Outcome::RolledBack(why),
        ));
    }
    if service.unbuilt() {
        bail!("{name} waits for the fleet's CI to build its recipe");
    }
    let pins = service.pins();
    let blocked = describe(&entry.failed_in(&pins));
    if !blocked.is_empty() {
        entry.fleet = wanted.fleet.clone();
        entry.problem = Some(Problem {
            fleet: wanted.fleet.clone(),
            why: format!("{blocked} failed its health check here before"),
        });
        return Ok((entry, Outcome::Blocked(blocked)));
    }
    for (image_name, image) in &service.images {
        if !unconfirmed.waits(&wanted.key, image_name, &image.pin()) {
            continue;
        }
        progress::now(&format!("checking where its {image_name} image comes from"));
        if let Some(why) = engine.confirm(&wanted.key, image, &image.pin())? {
            entry.fleet = wanted.fleet.clone();
            entry.problem = Some(Problem {
                fleet: wanted.fleet.clone(),
                why: why.clone(),
            });
            return Ok((entry, Outcome::Refused(why)));
        }
        unconfirmed.confirm(&wanted.key, image_name);
    }
    if let Some(interface) = unbound(places, service)? {
        entry.waiting = Some(Waiting {
            interface: interface.clone(),
            fleet: wanted.fleet.clone(),
            to: pins,
        });
        return Ok((entry, Outcome::Waiting(interface)));
    }
    entry.waiting = None;

    let dir = places.project(name);
    let previous = places.previous(name);
    let update = !entry.running.is_empty();
    if update {
        keep_copy(&dir, &previous)?;
        entry.update = Some(Update {
            fleet: wanted.fleet.clone(),
            to: pins.clone(),
            parts: covering(&entry.snapshot, &service.snapshot),
            step: Step::Started,
        });
        save(&entry)?;
    }
    let project = Project {
        name,
        dir: dir.clone(),
        env: env(wanted.rendered),
    };
    let (files, data, owners) = match prepare(engine, places, wanted, &entry, &project) {
        Ok(prepared) => prepared,
        Err(e) if update => {
            put_back(&dir, &previous)?;
            entry.update = None;
            save(&entry)?;
            return Err(e);
        }
        Err(e) => return Err(e),
    };
    let started = (|| -> Result<Option<Failure>> {
        if let Some(update) = &mut entry.update {
            progress::now("stopping it and copying its data");
            engine.stop(name)?;
            engine.snapshot(name, &data, &update.parts)?;
            update.step = Step::Snapshotted;
            save(&entry)?;
        }
        if !owners.is_empty() {
            engine.give(&data, &owners)?;
        }
        join_links(engine, places, name)?;
        progress::now("starting it");
        if let Err(e) = engine.up(&project) {
            return Ok(Some(Failure::compose(&e)));
        }
        progress::now("checking that it stays healthy");
        Ok(match engine.health(name, &checks(places, name)?)? {
            Health::Healthy => None,
            Health::Unhealthy(failure) => Some(failure),
        })
    })();
    let failure = started.unwrap_or_else(|e| Some(Failure::plain(format!("{e:#}"))));
    let outcome = match failure {
        Some(why) if update => {
            let after = roll_back(engine, places, name, &mut entry, save).with_context(|| {
                format!(
                    "{name} failed ({}), and putting it back failed too",
                    why.full
                )
            })?;
            return Ok((
                rolled_back(entry, &why.full, after),
                Outcome::RolledBack(why),
            ));
        }
        Some(why) => Outcome::Unhealthy(why),
        None if update => Outcome::Updated,
        None => Outcome::Started,
    };
    entry.fleet = wanted.fleet.clone();
    entry.files = files;
    entry.running = pins;
    entry.snapshot = service.snapshot.clone();
    entry.update = None;
    entry.problem = match &outcome {
        Outcome::Unhealthy(why) => Some(Problem {
            fleet: wanted.fleet.clone(),
            why: format!("it isn't healthy: {}", why.full),
        }),
        _ => None,
    };
    if update {
        save(&entry)?;
        engine.drop_snapshot(name)?;
        fs::remove_dir_all(&previous)
            .with_context(|| format!("removing {}", previous.display()))?;
    }
    Ok((entry, outcome))
}

pub fn unbound(places: &Places, service: &Service) -> Result<Option<String>> {
    for image in service.images.values() {
        if let Bound::Waiting(interface) = port::bind(&image.ports, &places.lookup)? {
            return Ok(Some(interface));
        }
    }
    Ok(None)
}

pub fn prepare_only(
    engine: &dyn Engine,
    places: &Places,
    wanted: &Wanted,
    unconfirmed: &mut Unconfirmed,
) -> Result<()> {
    let service = wanted.service;
    let name = &service.name;
    if service.unbuilt() {
        bail!("{name} waits for the fleet's CI to build its recipe");
    }
    for (image_name, image) in &service.images {
        if !unconfirmed.waits(&wanted.key, image_name, &image.pin()) {
            continue;
        }
        progress::now(&format!("checking where its {image_name} image comes from"));
        if let Some(why) = engine.confirm(&wanted.key, image, &image.pin())? {
            bail!("{why}");
        }
        unconfirmed.confirm(&wanted.key, image_name);
    }
    let project = Project {
        name,
        dir: places.project(name),
        env: env(wanted.rendered),
    };
    let publish = unbound(places, service)?.is_none();
    let (_, data, owners) = prepare_with(
        engine,
        places,
        wanted,
        &Deployed::default(),
        &project,
        publish,
    )?;
    if !owners.is_empty() {
        engine.give(&data, &owners)?;
    }
    Ok(())
}

pub fn record_prepared(
    engine: &dyn Engine,
    places: &Places,
    wanted: &Wanted,
    unconfirmed: &mut Unconfirmed,
) -> Result<()> {
    let task = progress::start(&wanted.service.name, "preparing it");
    let outcome = prepare_only(engine, places, wanted, unconfirmed);
    unconfirmed.save()?;
    outcome?;
    task.done("ready, and starts after the restore");
    Ok(())
}

pub fn record(
    engine: &dyn Engine,
    places: &Places,
    wanted: &Wanted,
    state: &mut State,
    unconfirmed: &mut Unconfirmed,
) -> Result<bool> {
    let name = &wanted.service.name;
    let task = progress::start(name, "checking it");
    let mut failed = false;
    let before = state.services.get(name).cloned();
    let mut save = |entry: &Deployed| {
        state.services.insert(name.clone(), entry.clone());
        state.save()
    };
    let deployed = deploy(
        engine,
        places,
        wanted,
        before.as_ref(),
        unconfirmed,
        &mut save,
    );
    if let Ok((entry, outcome)) = &deployed {
        let report = report_text(outcome, before.as_ref(), entry);
        log::journal(outcome.level(), &topic(name), &report);
        let title = style::lower(report.lines().next().unwrap_or_default());
        match outcome.level() {
            Level::Info => task.done(title),
            Level::Warn | Level::Error => {
                task.failed(title, outcome.failure().map_or("", |failure| &failure.full));
                failed = true;
            }
        }
        state.services.insert(name.clone(), entry.clone());
    }
    state.save()?;
    unconfirmed.save()?;
    deployed.map(|_| failed)
}

impl<'a> Wanted<'a> {
    pub fn of(fleet: &Fleet, service: &'a Service, rendered: &'a Rendered) -> Wanted<'a> {
        Wanted {
            service,
            key: super::key(&fleet.type_name, service),
            fleet: fingerprint(service, rendered),
            rendered,
            overwrite: Vec::new(),
        }
    }
}

fn rolled_back(mut entry: Deployed, why: &str, after: Health) -> Deployed {
    let update = entry.update.take().expect("only an update rolls back");
    let failed: Vec<(&String, &super::Pin)> = update
        .to
        .iter()
        .filter(|(image, pin)| entry.running.get(*image) != Some(pin))
        .collect();
    let what = match failed.is_empty() {
        true => "its new files".to_owned(),
        false => describe(&failed),
    };
    let mut problem = format!(
        "{what} failed ({why}), so it runs {} again",
        describe(&entry.running.iter().collect::<Vec<_>>())
    );
    if let Health::Unhealthy(again) = after {
        problem.push_str(&format!(", which isn't healthy either: {}", again.full));
    }
    let failed: Vec<(String, super::Pin)> = failed
        .into_iter()
        .map(|(image, pin)| (image.clone(), pin.clone()))
        .collect();
    entry.failed.extend(failed);
    entry.fleet = update.fleet.clone();
    entry.problem = Some(Problem {
        fleet: update.fleet,
        why: problem,
    });
    entry
}

fn covering(old: &[PathBuf], new: &[PathBuf]) -> Vec<PathBuf> {
    if old.is_empty() || new.is_empty() {
        return Vec::new();
    }
    let parts: BTreeSet<&PathBuf> = old.iter().chain(new).collect();
    parts.into_iter().cloned().collect()
}

fn prepare(
    engine: &dyn Engine,
    places: &Places,
    wanted: &Wanted,
    entry: &Deployed,
    project: &Project,
) -> Result<(BTreeMap<PathBuf, String>, PathBuf, Owners)> {
    prepare_with(engine, places, wanted, entry, project, true)
}

fn prepare_with(
    engine: &dyn Engine,
    places: &Places,
    wanted: &Wanted,
    entry: &Deployed,
    project: &Project,
    publish: bool,
) -> Result<(BTreeMap<PathBuf, String>, PathBuf, Owners)> {
    let service = wanted.service;
    let files = write_files(places, wanted, entry)?;
    let images = write_override(places, service, &service.pins(), Stage::Checked)?;
    let data = data_dir(places, &service.name, entry.running.is_empty())?;
    let shown = || format!("checking {}/{COMPOSE}", service.dir.display());
    let written = project.dir.join(COMPOSE);
    let text =
        fs::read_to_string(&written).with_context(|| format!("reading {}", written.display()))?;
    compose::check_written(&text, &project.dir).with_context(shown)?;
    let checked = engine.config(project)?;
    compose::check(&checked, &service.name, &project.dir, &data, &images).with_context(shown)?;
    if publish {
        write_override(places, service, &service.pins(), Stage::Published(&checked))?;
    }
    progress::now("pulling its images");
    engine.pull(project)?;
    let owners = owner::wanted(
        &checked,
        &data,
        |image| engine.image_user(image),
        |image, path| engine.image_file(image, path),
    )
    .with_context(shown)?;
    Ok((files, data, owners))
}

fn keep_copy(dir: &Path, copy: &Path) -> Result<()> {
    if copy.exists() {
        fs::remove_dir_all(copy).with_context(|| format!("removing {}", copy.display()))?;
    }
    let status = std::process::Command::new("cp")
        .arg("-a")
        .arg("--")
        .arg(dir)
        .arg(copy)
        .status()
        .context("running cp")?;
    if !status.success() {
        bail!("couldn't copy {} to {}", dir.display(), copy.display());
    }
    Ok(())
}

fn put_back(dir: &Path, copy: &Path) -> Result<()> {
    fs::remove_dir_all(dir).with_context(|| format!("removing {}", dir.display()))?;
    fs::rename(copy, dir).with_context(|| format!("putting back {}", dir.display()))
}

fn roll_back(
    engine: &dyn Engine,
    places: &Places,
    name: &str,
    entry: &mut Deployed,
    save: Save,
) -> Result<Health> {
    progress::now("putting it back as it was");
    engine.stop(name)?;
    let update = entry.update.as_mut().expect("only an update rolls back");
    if update.step != Step::PutBack {
        if update.step == Step::Snapshotted {
            engine.restore(name, &places.data(name), &update.parts)?;
        }
        put_back(&places.project(name), &places.previous(name))?;
        update.step = Step::PutBack;
        save(entry)?;
    }
    if let Binding::Stale(config) = binding(places, name)?.binding {
        write_config(places, name, &config)?;
    }
    join_links(engine, places, name)?;
    engine.up(&Project {
        name,
        dir: places.project(name),
        env: written_env(places, name)?,
    })?;
    progress::now("checking that it stays healthy");
    let health = engine.health(name, &checks(places, name)?)?;
    engine.drop_snapshot(name)?;
    Ok(health)
}

pub fn join_links(engine: &dyn Engine, places: &Places, name: &str) -> Result<()> {
    let (_, config) = read_override(places, name)?;
    for network in config["networks"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(n, _)| n)
    {
        engine.link(network)?;
    }
    Ok(())
}

pub fn describe(pins: &[(&String, &super::Pin)]) -> String {
    pins.iter()
        .map(|(image, pin)| format!("images.{image} {}", pin.version))
        .collect::<Vec<_>>()
        .join(", ")
}

pub fn remove(engine: &dyn Engine, places: &Places, name: &str, entry: &Deployed) -> Result<()> {
    engine.down(name)?;
    engine.drop_snapshot(name)?;
    let dir = places.project(name);
    let edited = edited(places, name, entry)?;
    for rel in entry.files.keys().filter(|rel| !edited.contains(rel)) {
        file::remove_if_found(&dir.join(rel))?;
    }
    file::remove_if_found(&dir.join(OVERRIDE))?;
    let previous = places.previous(name);
    if previous.exists() {
        fs::remove_dir_all(&previous)?;
    }
    let mut dirs: Vec<PathBuf> = entry
        .files
        .keys()
        .flat_map(|rel| rel.ancestors().skip(1))
        .map(|ancestor| dir.join(ancestor))
        .collect();
    dirs.push(dir.clone());
    dirs.sort_by_key(|path| std::cmp::Reverse(path.components().count()));
    dirs.dedup();
    for path in dirs {
        if fs::read_dir(&path).is_ok_and(|mut entries| entries.next().is_none()) {
            fs::remove_dir(&path).with_context(|| format!("removing {}", path.display()))?;
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "../../tests/services/deploy.rs"]
mod tests;
