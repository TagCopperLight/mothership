use super::{
    account,
    confirm::Unconfirmed,
    deploy::{self, Places, Wanted},
    docker::Docker,
    docker_config, registry, start,
    state::State,
};
use crate::{fleet::Fleet, probe, util::file, util::http::Curl, util::style};
use anyhow::{Context, Result, bail};
use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Full,
    Prepare,
}

pub enum Action {
    Setup,
    Teardown,
    Deploy(String),
    Remove(String),
    Start(String),
    RemoveContainer(String),
    RemoveLink(String),
    Overwrite { service: String, file: PathBuf },
    Probe,
    Unprobe,
    Login,
}

impl Action {
    pub fn takes_away(&self) -> bool {
        matches!(
            self,
            Action::Teardown
                | Action::Remove(_)
                | Action::RemoveContainer(_)
                | Action::RemoveLink(_)
        )
    }

    pub fn describe(&self) -> &'static str {
        match self {
            Action::Setup => "set it up",
            Action::Teardown => "remove it and everything it runs",
            Action::Deploy(_) => "start the fleet's versions",
            Action::Remove(_) => "stop it and remove its containers, keeping its data",
            Action::Start(_) => "start it",
            Action::RemoveContainer(_) => "remove it",
            Action::RemoveLink(_) => "disconnect its containers and remove it",
            Action::Overwrite { .. } => "write the fleet's version",
            Action::Probe => "install and start it",
            Action::Unprobe => "stop and remove it",
            Action::Login => "write the fleet's login",
        }
    }
}

pub fn run(fleet: &Fleet, actions: &[&Action], mode: Mode) -> Result<()> {
    for action in actions {
        match action {
            Action::Setup => {
                style::step("Setting up the services account");
                account::setup(&fleet.services)?
            }
            Action::Probe => probe::unit::install(fleet)?,
            Action::Unprobe => probe::unit::remove()?,
            _ => {}
        }
    }
    if actions.iter().any(|a| matches!(a, Action::Teardown)) {
        return teardown(fleet);
    }
    let set_up = actions.iter().any(|a| matches!(a, Action::Setup));
    if !set_up
        && actions
            .iter()
            .all(|a| matches!(a, Action::Probe | Action::Unprobe))
    {
        return Ok(());
    }
    let logins = docker_config(fleet)?;
    let client = registry::Client::new(Box::new(Curl), logins.as_deref())?;
    let docker = Docker::find(client)?.context("the services account is missing")?;
    let config = account::logins(&docker.user);
    docker.user.with_rights(|| match &logins {
        Some(bytes) => file::write(&config, bytes, 0o600),
        None => file::remove_if_found(&config).map(drop),
    })?;
    let places = Places::here()?;
    let mut state = State::load()?;
    let mut unconfirmed = Unconfirmed::load()?;
    let mut failed = Vec::new();
    let busy: Vec<&str> = actions
        .iter()
        .filter_map(|action| match action {
            Action::Deploy(name) | Action::Remove(name) => Some(name.as_str()),
            Action::Overwrite { service, .. } => Some(service.as_str()),
            _ => None,
        })
        .collect();
    let bind: Vec<&str> = actions
        .iter()
        .filter_map(|action| match action {
            Action::Start(name) => Some(name.as_str()),
            _ => None,
        })
        .collect();
    let wanted = |name: &str| !busy.contains(&name) && (set_up || bind.contains(&name));
    if mode == Mode::Full {
        let started = start::services(&docker, &places, &state, None, &wanted);
        for name in started
            .names
            .iter()
            .filter(|name| bind.contains(&name.as_str()))
        {
            deploy::started(name);
        }
        failed.extend(started.failed);
    }
    let mut deploys: Vec<&str> = Vec::new();
    let mut overwrite: Vec<(&str, PathBuf)> = Vec::new();
    for action in actions {
        match action {
            Action::Setup
            | Action::Teardown
            | Action::Probe
            | Action::Unprobe
            | Action::Login
            | Action::Start(_) => {}
            Action::RemoveContainer(id) => docker.remove_container(id)?,
            Action::RemoveLink(network) => docker.remove_link(network)?,
            Action::Remove(name) => {
                let entry = state
                    .services
                    .get(name)
                    .with_context(|| format!("this machine runs no service {name}"))?;
                deploy::remove(&docker, &places, name, entry)?;
                state.services.remove(name);
                state.save()?;
                deploy::removed(&places, name);
            }
            Action::Overwrite { service, file } => {
                overwrite.push((service, file.clone()));
                deploys.push(service);
            }
            Action::Deploy(name) => deploys.push(name),
        }
    }
    deploys.sort();
    deploys.dedup();
    let replaced = !deploys.is_empty() || actions.iter().any(|a| matches!(a, Action::Remove(_)));
    for name in deploys {
        let service = super::find(&fleet.services, name)?;
        let rendered = service.render(fleet.root_keys())?;
        let wanted = Wanted {
            overwrite: overwrite
                .iter()
                .filter(|(owner, _)| *owner == name)
                .map(|(_, file)| file.clone())
                .collect(),
            ..Wanted::of(fleet, service, &rendered)
        };
        let outcome = match mode {
            Mode::Full => deploy::record(&docker, &places, &wanted, &mut state, &mut unconfirmed),
            Mode::Prepare => deploy::record_prepared(&docker, &places, &wanted, &mut unconfirmed),
        };
        if let Err(e) = outcome {
            failed.push(format!("{name}: {e:#}"));
        }
    }
    if mode == Mode::Full && replaced && state.services.values().all(|e| e.update.is_none()) {
        style::step("Removing images no container uses");
        if let Err(e) = docker.prune_images() {
            failed.push(format!("removing unused images: {e:#}"));
        }
    }
    if !failed.is_empty() {
        bail!("couldn't apply {}", failed.join("\n"));
    }
    Ok(())
}

fn teardown(fleet: &Fleet) -> Result<()> {
    let client = registry::Client::new(Box::new(Curl), None)?;
    let mut state = State::load()?;
    if let Some(docker) = Docker::find(client)? {
        let places = Places::here()?;
        for (name, entry) in state.services.clone() {
            deploy::remove(&docker, &places, &name, &entry)?;
            state.services.remove(&name);
            state.save()?;
            deploy::removed(&places, &name);
        }
    }
    account::teardown()?;
    println!(
        "Removed the {} account: {} runs no service",
        account::USER,
        fleet.type_name
    );
    Ok(())
}

pub fn problems() -> Result<Vec<String>> {
    let places = Places::here()?;
    let mut problems = Vec::new();
    for (name, entry) in &State::load()?.services {
        if let Some(why) = entry.problem_for(&entry.fleet) {
            problems.push(format!("{name}: {why}"));
        }
        let interface = match &entry.waiting {
            Some(waiting) => Some(waiting.interface.clone()),
            None if entry.running.is_empty() => None,
            None => match deploy::binding(&places, name)?.binding {
                deploy::Binding::Waiting(interface) => Some(interface),
                _ => None,
            },
        };
        if let Some(interface) = interface {
            problems.push(format!(
                "{name}: it waits for {interface} to have an address"
            ));
        }
    }
    Ok(problems)
}
