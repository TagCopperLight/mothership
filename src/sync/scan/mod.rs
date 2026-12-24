mod account;
mod binaries;
mod commits;
mod etc;
pub mod files;
mod folder;
mod home;
pub mod json;
mod keys;
mod packages;
mod print;
mod secret;
mod services;
mod settings;
mod shared;
pub mod tools;

pub use print::{Area, block, label, print_refused, print_trust, row};

use crate::{
    fleet::{
        Fleet, Member,
        checkout::{self, Unsaved},
        sync::{CURRENT, exported},
    },
    home::chezmoi,
    package::{Db, Package},
    sync::item::{Change, Item, Section},
    sync::kind::Kind,
    sync::record::Record,
    sync::revert,
    trust::verify::Refused,
    util::file,
    util::output::{self, Next},
    util::parallel::join,
};
use anyhow::{Context, Result};
use print::owner;
use secret::finish_all;
use std::{collections::HashSet, fs, path::Path, thread};

pub fn ignored(fleet: &Fleet, item: &Item) -> bool {
    item.reviewed()
        && match item.member {
            None => fleet.ignore.matches(item.kind, &item.subject),
            Some(i) => fleet.members[i].ignore.matches(item.kind, &item.subject),
        }
}

pub struct Report {
    pub fleet: Fleet,
    pub shown: Vec<Item>,
}

pub fn collect(dir: &Path) -> Result<Report> {
    let (fleet, db) = thread::scope(|s| {
        let fleet = s.spawn(|| Fleet::load_at(dir));
        let db = s.spawn(Db::load);
        Ok::<_, anyhow::Error>((join(fleet)?, join(db)?))
    })?;
    let record = Record::load()?;
    let items = checks(&fleet, &db, &record, Checks::All)?;
    let items = items.into_iter().filter(|item| !ignored(&fleet, item));
    let mut shown = finish_all(&fleet, items.collect())?;
    home::offer_sharing(&fleet, &mut shown)?;
    sort(&fleet, &mut shown);
    Ok(Report { fleet, shown })
}

pub fn sort(fleet: &Fleet, items: &mut [Item]) {
    items.sort_by(|a, b| {
        let key = |item: &Item| {
            (
                item.section,
                item.kind.area(),
                owner(fleet, item),
                item.change,
            )
        };
        key(a).cmp(&key(b)).then_with(|| a.subject.cmp(&b.subject))
    });
}

#[derive(Clone, Copy, PartialEq)]
pub enum Checks {
    All,
    Apply,
}

pub fn checks(fleet: &Fleet, db: &Db, record: &Record, which: Checks) -> Result<Vec<Item>> {
    let ships = Ships::new(fleet, db);
    let mut items = thread::scope(|s| {
        let ships = &ships;
        let mut handles = vec![
            s.spawn(move || packages::scan(fleet, db)),
            s.spawn(move || etc::scan(fleet, db)),
            s.spawn(move || binaries::scan(fleet, ships)),
            s.spawn(move || services::scan(fleet, ships)),
            s.spawn(move || containers(fleet, ships)),
            s.spawn(move || account::users(fleet)),
            s.spawn(move || shared::unlinked(fleet)),
            s.spawn(move || keys::untrusted(fleet)),
            s.spawn(move || crate::sync::automatic::items(fleet)),
        ];
        for i in 0..fleet.members.len() {
            handles.push(s.spawn(move || member(fleet, ships, i, which)));
        }
        let items = handles.into_iter().map(join).collect::<Result<Vec<_>>>()?;
        Ok::<_, anyhow::Error>(items.into_iter().flatten().collect::<Vec<_>>())
    })?;
    for item in &mut items {
        let user = item.member.map(|i| fleet.members[i].name.as_str());
        if item.section == Section::Machine
            && let Some(revert) = &item.revert
            && record.fleet_changed(revert, user, db)?
        {
            item.section = Section::Fleet;
        }
    }
    etc::collapse_deleted(fleet, &mut items)?;
    settings::collapse_dconf(fleet, &mut items);
    Ok(items)
}

fn containers(fleet: &Fleet, ships: &Ships) -> Result<Vec<Item>> {
    let registry = crate::services::registry::Client::new(Box::new(crate::util::http::Curl), None)?;
    let docker = crate::services::docker::Docker::find(registry)?;
    crate::services::scan::scan(fleet, docker.as_ref(), &|dir| ships.holds_dir(dir))
}

fn member(fleet: &Fleet, ships: &Ships, i: usize, which: Checks) -> Result<Vec<Item>> {
    let member = &fleet.members[i];
    let mut items = Vec::new();
    thread::scope(|s| {
        let parts = [
            (Kind::Account, s.spawn(|| account::scan(member, ships))),
            (
                Kind::UserService,
                s.spawn(|| services::scan_user(member, ships)),
            ),
            (Kind::Tool, s.spawn(|| tools::scan(member))),
            (Kind::Dconf, s.spawn(|| settings::scan_dconf(member))),
            (Kind::File, s.spawn(|| tracked(fleet, member, which))),
        ];
        for (kind, part) in parts {
            match join(part) {
                Ok(found) => items.extend(found),
                Err(e) => items.push(
                    Item::new(kind, Change::Unreadable, kind.area().title(), "not scanned")
                        .noting(format!("{e:#}")),
                ),
            }
        }
    });
    for item in &mut items {
        item.member = Some(i);
        if let Some(folder) = &mut item.folder {
            for file in &mut folder.files {
                file.member = Some(i);
            }
        }
    }
    Ok(items)
}

fn tracked(fleet: &Fleet, member: &Member, which: Checks) -> Result<Vec<Item>> {
    if !member.chezmoi {
        return Ok(vec![
            Item::new(Kind::File, Change::Removed, "chezmoi", "not set up")
                .noting("its config isn't the one mothership writes")
                .reverting(revert::User::InitChezmoi),
        ]);
    }
    let chezmoi = files::Chezmoi::load(member, which)?;
    let mut items = files::scan(fleet, member, &chezmoi)?;
    if which == Checks::All {
        let managed = &chezmoi.managed;
        thread::scope(|s| {
            let home = s.spawn(|| home::scan(member, managed));
            items.extend(settings::scan_prefs(member, managed)?);
            items.extend(join(home)?);
            Ok::<_, anyhow::Error>(())
        })?;
    }
    Ok(items)
}

pub struct Ships<'a> {
    fleet: &'a Fleet,
    db: &'a Db,
    pub packages: Vec<&'a Package>,
    files: HashSet<&'a str>,
}

impl<'a> Ships<'a> {
    pub fn new(fleet: &'a Fleet, db: &'a Db) -> Self {
        let listed = db.with_depends(&fleet.listed_packages());
        let packages: Vec<&Package> = db
            .packages
            .iter()
            .filter(|package| listed.contains(&package.name))
            .collect();
        let files = packages
            .iter()
            .flat_map(|package| &package.files)
            .map(String::as_str)
            .collect();
        Ships {
            fleet,
            db,
            packages,
            files,
        }
    }

    pub fn holds_dir(&self, dir: &Path) -> bool {
        let dir = dir.to_string_lossy();
        self.files.contains(dir.as_ref()) || self.files.contains(format!("{dir}/").as_str())
    }

    pub fn path(&self, path: &Path, member: Option<&Member>) -> Result<bool> {
        let resolved = match (path.parent(), path.file_name()) {
            (Some(dir), Some(name)) => match file::if_found(fs::canonicalize(dir))? {
                Some(dir) => dir.join(name),
                None => return Ok(false),
            },
            _ => return Ok(false),
        };
        if let Ok(rel) = resolved.strip_prefix(file::ETC)
            && self.fleet.etc.contains(rel)
        {
            return Ok(true);
        }
        if let Some(member) = member
            && resolved.starts_with(&member.user().home)
        {
            return chezmoi::manages(member.user(), &resolved);
        }
        Ok(self.files.contains(resolved.to_string_lossy().as_ref()))
    }
}

#[derive(Clone, Copy)]
pub enum Output {
    Text,
    Json,
}

pub fn run(refused: Option<Refused>, output: Output) -> Result<()> {
    let mut report = collect(Path::new(CURRENT))?;
    if let Output::Json = output {
        let commit = exported()?.context("this machine has no fleet yet")?;
        return json::State::of(&report, &commit)?.print(refused.as_ref());
    }
    report.shown.extend(refused.as_ref().map(commits::refused));
    let fleet = &report.fleet;
    let of = |section| {
        report
            .shown
            .iter()
            .filter(move |item| item.section == section)
    };
    let blocks = Section::ALL.map(|section| block(fleet, section, of(section)));
    output::show(&blocks);
    if report.shown.is_empty() {
        output::done(format!("Nothing differs from the {} type", fleet.type_name));
    } else {
        println!();
    }
    let to_review = report
        .shown
        .iter()
        .filter(|item| item.reviewed() && item.kind != Kind::Commit)
        .count();
    let steps = [
        refused.as_ref().map(|_| commits::settle()),
        Next::review(to_review),
        Next::apply(of(Section::Fleet).count()),
    ];
    output::next(
        steps
            .into_iter()
            .flatten()
            .chain(unsaved(fleet, Unsaved::Everything)?),
    );
    match report.shown.iter().any(|item| item.kind == Kind::Key) {
        true => print_trust(fleet),
        false => Ok(()),
    }
}

pub fn unsaved(fleet: &Fleet, which: Unsaved) -> Result<Option<Next>> {
    let unsaved = checkout::unsaved(fleet.admin(), which)?;
    Ok((!unsaved.is_empty()).then(|| {
        Next::new(
            format!("git -C {} status", checkout::DIR),
            unsaved.join(", "),
        )
    }))
}

#[cfg(test)]
#[path = "../../../tests/sync/scan/mod.rs"]
mod tests;
