use crate::{
    fleet::{Applying, Fleet, checkout::Unsaved},
    install::restore,
    package::Db,
    release, services,
    sync::applied::Applied,
    sync::item::{Change, Secret, Section},
    sync::record::{Record, Skipped},
    sync::revert::{self, Machine, Revert, Unit, User},
    sync::scan::{self, Checks},
    trust,
    trust::update::{self, Outcome},
    usage,
    util::file,
    util::parallel::join,
    util::prompt::Prompt,
    util::style::Style,
};
use anyhow::Result;
use std::{
    collections::{BTreeSet, HashSet},
    path::Path,
    thread,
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

pub fn run() -> Result<()> {
    let mut prompt = Prompt::new();
    let Some(fleet) = follow(
        &mut |question| prompt.confirm(question),
        ServiceManager::Running,
        Mode::Full,
    )?
    else {
        return Ok(());
    };
    scan::print_unsaved(&fleet, Unsaved::Uncommitted, Style::stdout())?;
    settled(&fleet)
}

pub fn unattended() -> Result<()> {
    match follow(&mut |_| Ok(true), ServiceManager::Running, Mode::Full)? {
        Some(fleet) => settled(&fleet),
        None => Ok(()),
    }
}

pub fn unasked(service_manager: ServiceManager, mode: Mode) -> Result<()> {
    follow(&mut |_| Ok(true), service_manager, mode).map(drop)
}

fn follow(
    ask: &mut dyn FnMut(&str) -> Result<bool>,
    service_manager: ServiceManager,
    mode: Mode,
) -> Result<Option<Fleet>> {
    let mut applied = Applied::default();
    let mut prepared = BTreeSet::new();
    match update::follow_fleet(&mut || ask("Update"))? {
        Outcome::Declined => {
            println!("Apply stops: the fleet's changes may need that version.");
            return Ok(None);
        }
        Outcome::Updated(version) => applied.updated(version),
        Outcome::Current => {}
    }
    let fleet = loop {
        let (fleet, again) = round(
            &mut || ask("Apply"),
            service_manager,
            mode,
            &mut applied,
            &mut prepared,
        )?;
        if !again {
            break fleet;
        }
    };
    applied.write();
    usage::keep_completion()?;
    trust::create_keys(&fleet)?;
    Ok(Some(fleet))
}

fn settled(fleet: &Fleet) -> Result<()> {
    let problems = services::problems()?;
    if !problems.is_empty() {
        anyhow::bail!("these services need attention:\n{}", problems.join("\n"));
    }
    let problems = release::apply::problems(fleet)?;
    if !problems.is_empty() {
        anyhow::bail!("these releases need attention:\n{}", problems.join("\n"));
    }
    Ok(())
}

fn round(
    approve: &mut dyn FnMut() -> Result<bool>,
    service_manager: ServiceManager,
    mode: Mode,
    applied: &mut Applied,
    prepared: &mut BTreeSet<String>,
) -> Result<(Fleet, bool)> {
    let (fleet, db) = thread::scope(|s| {
        let fleet = s.spawn(Fleet::load);
        let db = s.spawn(Db::load);
        Ok::<_, anyhow::Error>((join(fleet)?, join(db)?))
    })?;
    let record = Record::load()?;
    let mut items = scan::checks(&fleet, &db, &record, Checks::Apply)?;
    scan::sort(&fleet, &mut items);

    let (mut todo, mut reverts, mut edited, mut locked, mut unread, mut left) = (
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        0,
    );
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
                    && (service_manager == ServiceManager::Missing || prepared.contains(name)) =>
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
            _ if item.secret == Secret::Locked => locked.push(item),
            _ if item.change == Change::Unreadable => unread.push(item),
            _ if item
                .reverts()
                .first()
                .is_some_and(|(_, revert)| revert.writes_fleet_version()) =>
            {
                edited.push(item)
            }
            _ => left += 1,
        }
    }

    let style = Style::stdout();
    scan::print_section(&fleet, Section::Fleet, &todo, style);
    if !skipped.users.is_empty() {
        println!(
            "{} left for the machine's first start, which runs a service manager",
            skipped.users.len()
        );
    }
    if held > 0 {
        println!("{held} held back until bunker restores the machine's data");
    }
    for (items, why) in [
        (&edited, "they were edited on this machine"),
        (&locked, "this machine's key can't open them"),
        (&unread, "mothership couldn't read them"),
    ] {
        if !items.is_empty() {
            println!("Left alone, since {why}:");
            scan::print_groups(&fleet, items, style);
        }
    }
    let review = left + edited.len() + locked.len() + unread.len();
    if review > 0 {
        println!(
            "{review} changed on this machine, for {}",
            style.command("review")
        );
    }
    let services_mode = match mode {
        Mode::Full => services::Mode::Full,
        Mode::BeforeRestore => services::Mode::Prepare,
    };
    if todo.is_empty() {
        println!("Nothing to apply.");
    } else if approve()? {
        revert::run_with(&fleet, &reverts, services_mode)?;
        prepared.extend(newly_prepared);
        applied.add(&fleet, &reverts);
    } else {
        return Ok((fleet, false));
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
    Ok((fleet, again))
}
