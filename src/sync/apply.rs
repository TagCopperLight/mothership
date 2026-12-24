use crate::{
    fleet::{Applying, Fleet, checkout::Unsaved},
    install::restore,
    package::Db,
    release, services,
    sync::applied::Applied,
    sync::item::Section,
    sync::record::{Record, Skipped},
    sync::revert::{self, Machine, Revert, Unit, User},
    sync::scan::{self, Checks},
    trust,
    trust::update::{self, Outcome},
    usage,
    util::file,
    util::output::{self, Next},
    util::parallel::join,
    util::prompt::Prompt,
    util::style::{self, Style},
    util::time,
};
use anyhow::{Result, anyhow};
use std::{
    collections::{BTreeSet, HashSet},
    fmt,
    path::Path,
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ServiceManager {
    Running,
    Missing,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Full,
    BeforeRestore,
}

#[derive(Debug)]
pub struct Told(String);

impl fmt::Display for Told {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Told {}

#[derive(Default)]
struct Run {
    applied: Applied,
    prepared: BTreeSet<String>,
    changes: usize,
    failed: Vec<String>,
    took: Duration,
    to_review: usize,
}

impl Run {
    fn tell(&self) {
        let changes = style::count(self.changes, "change");
        if self.changes == 0 {
            output::done("Nothing to apply");
        } else if self.failed.is_empty() {
            let took = match Style::stdout().terminal && self.took >= Duration::from_secs(1) {
                true => format!(" in {}", time::lasted(self.took)),
                false => String::new(),
            };
            output::done(format!("Applied {changes}{took}"));
        } else {
            let (failed, names) = (self.failed.len(), style::list(&self.failed));
            output::failed(format!("{failed} of {changes} failed: {names}"));
        }
    }
}

pub fn run() -> Result<()> {
    let mut prompt = Prompt::new();
    let Some((fleet, run)) = follow(
        &mut |question| prompt.confirm(question),
        ServiceManager::Running,
        Mode::Full,
    )?
    else {
        return Ok(());
    };
    run.tell();
    let unsaved = scan::unsaved(&fleet, Unsaved::Uncommitted)?;
    output::next(Next::review(run.to_review).into_iter().chain(unsaved));
    settled(&fleet, &run.failed)
}

pub fn unattended() -> Result<()> {
    match follow(&mut |_| Ok(true), ServiceManager::Running, Mode::Full)? {
        Some((fleet, run)) => {
            run.tell();
            output::next(Next::review(run.to_review));
            settled(&fleet, &run.failed)
        }
        None => Ok(()),
    }
}

pub fn unasked(service_manager: ServiceManager, mode: Mode) -> Result<()> {
    if let Some((_, run)) = follow(&mut |_| Ok(true), service_manager, mode)?
        && run.changes > 0
    {
        run.tell();
    }
    Ok(())
}

fn follow(
    ask: &mut dyn FnMut(&str) -> Result<bool>,
    service_manager: ServiceManager,
    mode: Mode,
) -> Result<Option<(Fleet, Run)>> {
    let mut run = Run::default();
    let mut update = |version: &str| ask(&format!("Update mothership to {version}"));
    match update::follow_fleet(&mut update)? {
        Outcome::Declined => {
            println!("Apply stops: the fleet's changes may need that version");
            return Ok(None);
        }
        Outcome::Updated(version) => run.applied.updated(version),
        Outcome::Current => {}
    }
    let fleet = loop {
        match round(&mut || ask("Apply"), service_manager, mode, &mut run)? {
            Round::Declined => return Ok(None),
            Round::Again => {}
            Round::Last(fleet) => break *fleet,
        }
    };
    run.applied.write();
    usage::keep_completion()?;
    trust::create_keys(&fleet)?;
    Ok(Some((fleet, run)))
}

fn settled(fleet: &Fleet, failed: &[String]) -> Result<()> {
    let services = services::problems()?;
    let releases = release::apply::problems(fleet)?;
    let (kind, problems) = match services.is_empty() {
        true => ("releases", releases),
        false => ("services", services),
    };
    if problems.is_empty() {
        return Ok(());
    }
    let why = format!("these {kind} need attention:\n{}", problems.join("\n"));
    let told = problems.iter().all(|problem| {
        failed
            .iter()
            .any(|name| problem.starts_with(&format!("{name}: ")))
    });
    match told {
        true => Err(Told(why).into()),
        false => Err(anyhow!(why)),
    }
}

enum Round {
    Declined,
    Again,
    Last(Box<Fleet>),
}

fn round(
    approve: &mut dyn FnMut() -> Result<bool>,
    service_manager: ServiceManager,
    mode: Mode,
    run: &mut Run,
) -> Result<Round> {
    let (fleet, db) = thread::scope(|s| {
        let fleet = s.spawn(Fleet::load);
        let db = s.spawn(Db::load);
        Ok::<_, anyhow::Error>((join(fleet)?, join(db)?))
    })?;
    let record = Record::load()?;
    let mut items = scan::checks(&fleet, &db, &record, Checks::Apply)?;
    scan::sort(&fleet, &mut items);

    let (mut todo, mut reverts, mut left) = (Vec::new(), Vec::new(), 0);
    let mut skipped = Skipped::default();
    let mut held = 0usize;
    let mut newly_prepared = Vec::new();
    for item in &items {
        match (&item.revert, item.member) {
            (Some(Revert::User(change)), Some(i))
                if item.section == Section::Fleet
                    && service_manager == ServiceManager::Missing
                    && change.needs_service_manager() =>
            {
                skipped.users.push((i, change))
            }
            (Some(Revert::Machine(Machine::Unit(Unit::Enable(unit)))), _)
                if item.section == Section::Fleet
                    && mode == Mode::BeforeRestore
                    && restore::is_bunker_timer(unit) =>
            {
                skipped.units.push(unit);
                held += 1;
            }
            (Some(Revert::Machine(Machine::Applying(Applying::Automatic))), _)
                if item.section == Section::Fleet && mode == Mode::BeforeRestore =>
            {
                held += 1;
            }
            (
                Some(Revert::Machine(Machine::Container(
                    services::Action::Start(_) | services::Action::Probe,
                ))),
                _,
            ) if item.section == Section::Fleet && mode == Mode::BeforeRestore => {
                held += 1;
            }
            (Some(Revert::Machine(Machine::Container(services::Action::Deploy(name)))), _)
                if item.section == Section::Fleet
                    && mode == Mode::BeforeRestore
                    && (service_manager == ServiceManager::Missing
                        || run.prepared.contains(name)) =>
            {
                held += 1;
            }
            (Some(revert), member) if item.section == Section::Fleet => {
                if mode == Mode::BeforeRestore
                    && let Revert::Machine(Machine::Container(services::Action::Deploy(name))) =
                        revert
                {
                    newly_prepared.push(name.clone());
                }
                todo.push(item);
                reverts.push((member, revert));
            }
            _ if scan::ignored(&fleet, item) => {}
            _ => left += 1,
        }
    }

    let plan = scan::block(&fleet, Section::Fleet, todo.iter().copied());
    if !todo.is_empty() {
        output::show(&[plan]);
        println!();
    }
    for (count, why) in [
        (
            skipped.users.len(),
            "left for the machine's first start, which runs a service manager",
        ),
        (held, "held back until bunker restores the machine's data"),
    ] {
        if count > 0 {
            println!("{count} {why}");
        }
    }
    run.to_review = left;
    let services_mode = match mode {
        Mode::Full => services::Mode::Full,
        Mode::BeforeRestore => services::Mode::Prepare,
    };
    if !todo.is_empty() {
        if !approve()? {
            return Ok(Round::Declined);
        }
        let started = Instant::now();
        let failed = revert::run_with(&fleet, &reverts, services_mode)?;
        println!();
        run.took += started.elapsed();
        run.changes += reverts.len();
        run.failed.extend(failed);
        run.prepared.extend(newly_prepared);
        run.applied.add(&fleet, &reverts);
    }
    let mutated_binaries = reverts
        .iter()
        .any(|(_, r)| matches!(r, Revert::Machine(Machine::Binary(_))));
    let mutated_dconf: HashSet<usize> = reverts
        .iter()
        .filter_map(|(m, r)| match (m, r) {
            (Some(i), Revert::User(User::WriteDconf { .. } | User::ResetDconf { .. })) => Some(*i),
            _ => None,
        })
        .collect();
    let scanned_binary_issues: HashSet<String> = items
        .iter()
        .filter(|i| i.kind == crate::sync::kind::Kind::Binary)
        .map(|i| i.subject.clone())
        .collect();
    let scanned_dconf_issues: HashSet<usize> = items
        .iter()
        .filter(|i| i.kind == crate::sync::kind::Kind::Dconf)
        .filter_map(|i| i.member)
        .collect();
    Record::after_with(
        &fleet,
        &record,
        Path::new(file::ETC),
        &skipped,
        mutated_binaries,
        &scanned_binary_issues,
        &mutated_dconf,
        &scanned_dconf_issues,
    )?
    .save()?;
    release::apply::forget_outdated(&fleet)?;
    let again = todo.iter().any(|item| {
        matches!(
            item.revert,
            Some(Revert::Machine(Machine::CreateUser { .. }) | Revert::User(User::InitChezmoi))
        )
    });
    Ok(match again {
        true => Round::Again,
        false => Round::Last(Box::new(fleet)),
    })
}
