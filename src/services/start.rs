use super::{
    confirm::Unconfirmed,
    deploy::{self, Binding, Bindings, Places, Wanted, binding},
    docker::{Docker, Engine, Project},
    port, registry,
    state::State,
};
use crate::{fleet::Fleet, util::http::Curl, util::progress};
use anyhow::{Result, bail};
use std::{thread, time::Duration};

#[derive(Default)]
pub struct Started {
    pub names: Vec<String>,
    pub failed: Vec<String>,
}

pub fn services(
    engine: &dyn Engine,
    places: &Places,
    state: &State,
    facing: Option<&str>,
    wanted: &dyn Fn(&str) -> bool,
) -> Started {
    let mut started = Started::default();
    for (name, entry) in &state.services {
        if entry.running.is_empty() || entry.update.is_some() || !wanted(name) {
            continue;
        }
        match one(engine, places, name, facing) {
            Ok(true) => started.names.push(name.clone()),
            Ok(false) => {}
            Err(e) => started.failed.push(format!("{name} didn't start: {e:#}")),
        }
    }
    started
}

fn one(engine: &dyn Engine, places: &Places, name: &str, facing: Option<&str>) -> Result<bool> {
    let Bindings {
        binding,
        interfaces,
    } = binding(places, name)?;
    if facing.is_some_and(|interface| !interfaces.contains(interface)) {
        return Ok(false);
    }
    let stale = match binding {
        Binding::Waiting(_) => return Ok(false),
        Binding::Current => None,
        Binding::Stale(config) => Some(config),
    };
    deploy::join_links(engine, places, name)?;
    progress::now(&format!("starting {name}"));
    match stale {
        None => engine.start(name),
        Some(config) => {
            let env = deploy::written_env(places, name)?;
            deploy::write_config(places, name, &config)?;
            engine.up(&Project {
                name,
                dir: places.project(name),
                env,
            })
        }
    }
    .map(|()| true)
}

fn waiting(
    engine: &dyn Engine,
    places: &Places,
    state: &mut State,
    facing: Option<&str>,
) -> Result<Vec<String>> {
    let ready: Vec<(String, String)> = state
        .services
        .iter()
        .filter_map(|(name, entry)| {
            let waiting = entry.waiting.as_ref()?;
            facing
                .is_none_or(|interface| interface == waiting.interface)
                .then(|| (name.clone(), waiting.fleet.clone()))
        })
        .collect();
    if ready.is_empty() {
        return Ok(Vec::new());
    }
    let fleet = Fleet::load()?;
    let mut unconfirmed = Unconfirmed::load()?;
    let mut failed = Vec::new();
    for (name, applied) in ready {
        let mut one = || -> Result<()> {
            let service = super::find(&fleet.services, &name)?;
            let rendered = service.render(fleet.root_keys())?;
            let wanted = Wanted::of(&fleet, service, &rendered);
            if wanted.fleet != applied {
                println!("Left {name} alone: the fleet changed since apply, so apply starts it");
                return Ok(());
            }
            deploy::record(engine, places, &wanted, state, &mut unconfirmed).map(drop)
        };
        if let Err(e) = one() {
            failed.push(format!("{name} didn't start: {e:#}"));
        }
    }
    Ok(failed)
}

pub fn wait_for_address(interface: &str) -> Result<()> {
    while port::addresses(interface)?.is_empty() {
        thread::sleep(Duration::from_secs(1));
    }
    Ok(())
}

pub fn command(interface: Option<&str>) -> Result<()> {
    let places = Places::here()?;
    let client = registry::Client::new(Box::new(Curl), None)?;
    let Some(docker) = Docker::find(client)? else {
        return Ok(());
    };
    if !docker.answers() {
        return Ok(());
    }
    let mut state = State::load()?;
    let mut failed = services(&docker, &places, &state, interface, &|_| true).failed;
    failed.extend(waiting(&docker, &places, &mut state, interface)?);
    if !failed.is_empty() {
        bail!("{}", failed.join("\n"));
    }
    Ok(())
}
