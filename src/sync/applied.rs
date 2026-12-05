use crate::{
    fleet::Fleet,
    sync::revert::{Done, Owned, What},
    util::log::{self, Level},
};

const TOPIC: &str = "apply";

enum Group {
    Names(Vec<String>),
    Count(&'static str, usize),
    Whole,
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
                None => format!("{} {detail}", capitalize(done.verb)),
            };
            self.details.push(entry);
        }
        for (o, verb, group) in &mut self.groups {
            if *o != owner || *verb != done.verb {
                continue;
            }
            match (group, &done.what) {
                (Group::Names(names), What::Named(name)) => names.push(name.clone()),
                (Group::Count(noun, count), What::Counted(new)) if noun == new => *count += 1,
                (Group::Whole, What::Whole) => {}
                _ => continue,
            }
            return;
        }
        let group = match done.what {
            What::Named(name) => Group::Names(vec![name]),
            What::Counted(noun) => Group::Count(noun, 1),
            What::Whole => Group::Whole,
        };
        self.groups.push((owner, done.verb, group));
    }

    pub fn line(&self) -> Option<String> {
        let machine = self
            .updated
            .iter()
            .map(|v| format!("updated mothership to {v}"));
        let mut sections: Vec<(Option<&str>, Vec<String>)> = vec![(None, machine.collect())];
        for (owner, verb, group) in &self.groups {
            let part = match group {
                Group::Names(names) => format!("{verb} {}", names.join(", ")),
                Group::Count(noun, 1) => format!("{verb} 1 {noun}"),
                Group::Count(noun, count) => format!("{verb} {count} {noun}s"),
                Group::Whole => verb.to_string(),
            };
            let owner = owner.as_deref();
            match sections.iter_mut().find(|(o, _)| *o == owner) {
                Some((_, parts)) => parts.push(part),
                None => sections.push((owner, vec![part])),
            }
        }
        let line = sections
            .iter()
            .filter(|(_, parts)| !parts.is_empty())
            .map(|(owner, parts)| match owner {
                None => capitalize(&parts.join("; ")),
                Some(user) => format!("For {user}: {}", parts.join("; ")),
            })
            .collect::<Vec<_>>()
            .join(". ");
        (!line.is_empty()).then_some(line)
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

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

#[cfg(test)]
#[path = "../../tests/sync/applied.rs"]
mod tests;
