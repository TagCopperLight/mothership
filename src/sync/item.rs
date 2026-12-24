use crate::{
    fleet::edit::Add,
    sync::kind::Kind,
    sync::preview::{Preview, Seen},
    sync::revert::{Revert, User as UserRevert},
    util::output::Mark,
    util::style::Paint,
};
use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Change {
    Unreadable,
    Added,
    Edited,
    Removed,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Section {
    Attention,
    Machine,
    Fleet,
}

impl Section {
    pub const ALL: [Section; 3] = [Section::Attention, Section::Machine, Section::Fleet];

    pub fn title(self) -> &'static str {
        match self {
            Section::Attention => "Needs attention",
            Section::Machine => "Changed on this machine",
            Section::Fleet => "Coming from the fleet",
        }
    }

    pub fn paint(self) -> Paint {
        match self {
            Section::Attention => Paint::Red,
            Section::Machine => Paint::Yellow,
            Section::Fleet => Paint::Cyan,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Secret {
    No,
    Guessed,
    Token,
    Fleet,
    Locked,
}

pub enum Adding {
    Offered(Add),
    Refused(&'static str),
    Never,
}

pub enum Guess {
    New(PathBuf),
    Tracked(PathBuf),
}

pub struct Folder {
    pub files: Vec<Item>,
    pub whole: bool,
    pub noun: &'static str,
}

pub struct Item {
    pub kind: Kind,
    pub change: Change,
    pub section: Section,
    pub member: Option<usize>,
    pub subject: String,
    pub detail: Option<String>,
    pub note: String,
    pub secret: Secret,
    pub add: Adding,
    pub share: Option<Add>,
    pub revert: Option<Revert>,
    pub preview: Preview,
    pub seen: Seen,
    pub guess: Option<Guess>,
    pub folder: Option<Folder>,
}

impl Item {
    pub fn new(
        kind: Kind,
        change: Change,
        subject: impl Into<String>,
        detail: impl Into<String>,
    ) -> Self {
        Item {
            detail: Some(detail.into()),
            ..Item::plain(kind, change, subject)
        }
    }

    pub fn plain(kind: Kind, change: Change, subject: impl Into<String>) -> Self {
        let section = match change {
            Change::Unreadable => Section::Attention,
            Change::Added | Change::Edited | Change::Removed => Section::Machine,
        };
        Item {
            kind,
            change,
            section,
            member: None,
            subject: subject.into(),
            detail: None,
            note: String::new(),
            secret: Secret::No,
            add: Adding::Never,
            share: None,
            revert: None,
            preview: Preview::None,
            seen: Seen::default(),
            guess: None,
            folder: None,
        }
    }

    pub fn locked(kind: Kind, subject: impl Into<String>) -> Self {
        let mut item = Item::new(kind, Change::Unreadable, subject, "locked")
            .noting("this machine's key isn't on its list")
            .showing(Preview::Locked);
        item.secret = Secret::Locked;
        item
    }

    pub fn secret(mut self, secret: Secret) -> Self {
        self.secret = secret;
        self.guess = None;
        if secret != Secret::Guessed
            && let Adding::Offered(add) = &mut self.add
            && let Some(encrypted) = add.encrypted()
        {
            *add = encrypted;
        }
        self
    }

    pub fn reverting(mut self, revert: impl Into<Revert>) -> Self {
        self.revert = Some(revert.into());
        self
    }

    pub fn showing(mut self, preview: Preview) -> Self {
        self.preview = preview;
        self
    }

    pub fn noting(mut self, note: impl Into<String>) -> Self {
        self.note = note.into();
        self
    }

    pub fn with(mut self, add: Add) -> Self {
        self.add = Adding::Offered(add);
        self
    }

    pub fn guessing(mut self, path: &Path) -> Self {
        self.guess = Some(Guess::New(path.to_path_buf()));
        self
    }

    pub fn guessing_tracked(mut self, path: &Path) -> Self {
        self.guess = Some(Guess::Tracked(path.to_path_buf()));
        self
    }

    pub fn holding(mut self, files: Vec<Item>, whole: bool) -> Self {
        self.folder = Some(Folder {
            files,
            whole,
            noun: "file",
        });
        self
    }

    pub fn holding_keys(mut self, files: Vec<Item>, whole: bool) -> Self {
        self.folder = Some(Folder {
            files,
            whole,
            noun: "key",
        });
        self
    }

    pub fn because(mut self, why: &'static str) -> Self {
        self.add = Adding::Refused(why);
        self
    }

    pub fn mark(&self) -> Mark {
        match self.section {
            Section::Fleet => self.undone(),
            Section::Attention | Section::Machine => match self.change {
                Change::Unreadable => Mark::Unreadable,
                Change::Added => Mark::Gained,
                Change::Edited => Mark::Changed,
                Change::Removed => Mark::Lost,
            },
        }
    }

    pub fn undone(&self) -> Mark {
        match self.change {
            Change::Unreadable => Mark::Unreadable,
            Change::Added => Mark::Lost,
            Change::Edited => Mark::Changed,
            Change::Removed => Mark::Gained,
        }
    }

    pub fn verb(&self) -> String {
        match (&self.revert, self.section) {
            (Some(Revert::User(UserRevert::WriteDconf { .. })), Section::Fleet) => {
                match self.change {
                    Change::Removed => "set",
                    _ => "update",
                }
                .into()
            }
            (Some(revert), Section::Fleet) if revert.writes_fleet_version() => match self.change {
                Change::Added => "delete",
                Change::Removed => "create",
                _ => "update",
            }
            .into(),
            (Some(revert), Section::Fleet) => revert.describe(),
            _ => self.detail(),
        }
    }

    fn detail(&self) -> String {
        match &self.detail {
            Some(detail) => detail.clone(),
            None => word(self.kind, self.change).to_owned(),
        }
    }

    pub fn beyond_sign(&self) -> Option<String> {
        match (&self.revert, self.section) {
            (Some(revert), Section::Fleet) => (!revert.fits_a_sign()).then(|| revert.describe()),
            _ => self.detail.clone(),
        }
    }
}

fn word(kind: Kind, change: Change) -> &'static str {
    match (kind, change) {
        (_, Change::Unreadable) => "unreadable",
        (Kind::Package | Kind::Tool, Change::Added) => "installed",
        (Kind::Package | Kind::Tool, Change::Removed) => "uninstalled",
        (Kind::Service | Kind::UserService, Change::Added) => "enabled",
        (Kind::Service | Kind::UserService, Change::Removed) => "disabled",
        (Kind::Account, Change::Added) => "joined",
        (Kind::Account, Change::Removed) => "left",
        (Kind::Dconf, Change::Added) => "set",
        (Kind::Dconf, Change::Edited) => "changed",
        (Kind::Dconf, Change::Removed) => "not set",
        (Kind::Binary | Kind::User, Change::Added) => "not in the fleet",
        (Kind::Data, Change::Added) => "no service",
        (_, Change::Added) => "new",
        (_, Change::Edited) => "edited",
        (_, Change::Removed) => "deleted",
    }
}

impl Item {
    pub fn reviewed(&self) -> bool {
        self.section != Section::Fleet
    }

    pub fn shows_secret(&self) -> bool {
        matches!(self.secret, Secret::Guessed | Secret::Token | Secret::Fleet)
    }

    pub fn ignore_lines(&self) -> Vec<String> {
        match &self.folder {
            Some(folder) if !folder.whole => {
                folder.files.iter().flat_map(Item::ignore_lines).collect()
            }
            _ => vec![format!(
                "{} {}",
                self.kind.name(),
                globset::escape(&self.subject)
            )],
        }
    }

    pub fn reverts(&self) -> Vec<(&str, &Revert)> {
        match &self.folder {
            Some(folder) if !folder.whole || self.revert.is_none() => {
                folder.files.iter().flat_map(Item::reverts).collect()
            }
            _ => self
                .revert
                .iter()
                .map(|revert| (self.subject.as_str(), revert))
                .collect(),
        }
    }
}

#[cfg(test)]
#[path = "../../tests/sync/item.rs"]
mod tests;
