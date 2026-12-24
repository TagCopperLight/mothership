use crate::{
    fleet::Fleet,
    sync::revert::{Done, Noun, Owned, What},
    util::log::{self, Level},
    util::style,
};

const TOPIC: &str = "mothership";

enum Group {
    Names(Vec<String>),
    Count(Noun, usize, Option<String>),
    Own(&'static str),
    Whole,
}

impl Group {
    fn said(&self, owner: Option<&str>) -> String {
        match (self, owner) {
            (Group::Names(names), None) => style::list(names),
            (Group::Names(names), Some(user)) => format!("{} for {user}", style::list(names)),
            (Group::Count(noun, count, _), Some(user)) => {
                format!("{count} of {user}'s {}", noun.many())
            }
            (Group::Count(_, 1, Some(detail)), None) => detail.clone(),
            (Group::Count(noun, 1, None), None) => format!("1 {}", noun.one()),
            (Group::Count(noun, count, _), None) => format!("{count} {}", noun.many()),
            (Group::Own(noun), Some(user)) => format!("{user}'s {noun}"),
            (Group::Own(noun), None) => format!("the {noun}"),
            (Group::Whole, Some(user)) => format!("for {user}"),
            (Group::Whole, None) => String::new(),
        }
    }
}

#[derive(Default)]
pub struct Applied {
    updated: Option<String>,
    groups: Vec<(Option<String>, &'static str, Group)>,
    details: Vec<String>,
}

impl Applied {
    pub fn updated(&mut self, version: String) {
        self.updated = Some(version);
    }

    pub fn add(&mut self, fleet: &Fleet, reverts: &[Owned]) {
        for (member, revert) in reverts {
            if revert.reported_separately() {
                continue;
            }
            let owner = member.map(|i| fleet.members[i].user().name.clone());
            self.push(owner, revert.done());
        }
    }

    fn push(&mut self, owner: Option<String>, done: Done) {
        if let Some(detail) = &done.detail {
            let entry = match &owner {
                Some(user) => format!("{user}: {} {detail}", done.verb),
                None => style::capitalize(&format!("{} {detail}", done.verb)),
            };
            self.details.push(entry);
        }
        for (o, verb, group) in &mut self.groups {
            if *o != owner || *verb != done.verb {
                continue;
            }
            match (group, &done.what) {
                (Group::Names(names), What::Named(name)) => names.push(name.clone()),
                (Group::Count(noun, count, _), What::Counted(new)) if noun == new => *count += 1,
                (Group::Own(noun), What::Own(new)) if noun == new => {}
                (Group::Whole, What::Whole) => {}
                _ => continue,
            }
            return;
        }
        let group = match done.what {
            What::Named(name) => Group::Names(vec![name]),
            What::Counted(noun) => Group::Count(noun, 1, done.detail),
            What::Own(noun) => Group::Own(noun),
            What::Whole => Group::Whole,
        };
        self.groups.push((owner, done.verb, group));
    }

    pub fn line(&self) -> Option<String> {
        self.words().map(|words| style::capitalize(&words))
    }

    fn words(&self) -> Option<String> {
        let update = self
            .updated
            .iter()
            .map(|version| ("updated", format!("mothership to {version}")));
        let done = self
            .groups
            .iter()
            .map(|(owner, verb, group)| (*verb, group.said(owner.as_deref())));
        let mut verbs: Vec<(&str, Vec<String>)> = Vec::new();
        for (verb, thing) in update.chain(done) {
            match verbs.iter_mut().find(|(v, _)| *v == verb) {
                Some((_, things)) => things.push(thing),
                None => verbs.push((verb, vec![thing])),
            }
        }
        let parts: Vec<String> = verbs
            .into_iter()
            .map(|(verb, things)| {
                let things: Vec<String> = things.into_iter().filter(|t| !t.is_empty()).collect();
                match things.is_empty() {
                    true => verb.to_owned(),
                    false => format!("{verb} {}", style::list(&things)),
                }
            })
            .collect();
        (!parts.is_empty()).then(|| style::list(&parts))
    }

    pub fn message(&self) -> Option<String> {
        let line = self.line()?;
        if self.details.is_empty() {
            Some(line)
        } else {
            Some(format!("{line}\n\n{}", self.details.join("\n")))
        }
    }

    pub fn write(&self) {
        if let Some(message) = self.message() {
            log::journal(Level::Info, TOPIC, &message);
        }
    }
}

pub fn said(done: impl IntoIterator<Item = Done>) -> String {
    let mut applied = Applied::default();
    for done in done {
        applied.push(None, done);
    }
    applied.words().unwrap_or_default()
}

#[cfg(test)]
#[path = "../../tests/sync/applied.rs"]
mod tests;
