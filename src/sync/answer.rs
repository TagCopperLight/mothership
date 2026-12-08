use crate::{
    fleet::edit::Add,
    sync::item::{Adding, Item, Secret},
};

#[derive(Clone, Copy)]
pub enum Answer<'a> {
    Add(&'a Add),
    Secret(&'a Add),
    Shared(&'a Add),
    SharedSecret(&'a Add),
    Revert,
    Open,
    Ignore,
    Pass,
    Quit,
}

impl Answer<'_> {
    pub const ALWAYS: [Answer<'static>; 3] = [Answer::Ignore, Answer::Pass, Answer::Quit];

    pub fn key(self) -> char {
        match self {
            Answer::Add(_) => 'a',
            Answer::Secret(_) => 's',
            Answer::Shared(_) => 'h',
            Answer::SharedSecret(_) => 'e',
            Answer::Revert => 'r',
            Answer::Open => 'o',
            Answer::Ignore => 'i',
            Answer::Pass => 'p',
            Answer::Quit => 'q',
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Answer::Add(_) => "add",
            Answer::Secret(_) => "secret",
            Answer::Shared(_) => "shared",
            Answer::SharedSecret(_) => "shared-secret",
            Answer::Revert => "revert",
            Answer::Open => "open",
            Answer::Ignore => "ignore",
            Answer::Pass => "pass",
            Answer::Quit => "quit",
        }
    }

    pub fn shares(self) -> bool {
        matches!(self, Answer::Shared(_) | Answer::SharedSecret(_))
    }
}

pub struct Offer<'a> {
    item: &'a Item,
    add: Option<&'a Add>,
    encrypted: Option<Add>,
    share: Option<&'a Add>,
    share_encrypted: Option<Add>,
}

impl<'a> Offer<'a> {
    pub fn of(item: &'a Item) -> Self {
        let add = match &item.add {
            Adding::Offered(add) => Some(add),
            Adding::Refused(_) | Adding::Never => None,
        };
        let encrypted = |add: Option<&Add>| {
            add.filter(|_| matches!(item.secret, Secret::No | Secret::Guessed))
                .and_then(Add::encrypted)
        };
        Offer {
            item,
            add,
            encrypted: encrypted(add),
            share: item.share.as_ref(),
            share_encrypted: encrypted(item.share.as_ref()),
        }
    }

    pub fn choices(&self) -> Vec<(Answer<'_>, String)> {
        let mut choices = Vec::new();
        let pairs = [
            [
                self.add.map(|add| (Answer::Add(add), add)),
                self.encrypted
                    .as_ref()
                    .map(|add| (Answer::Secret(add), add)),
            ],
            [
                self.share.map(|add| (Answer::Shared(add), add)),
                self.share_encrypted
                    .as_ref()
                    .map(|add| (Answer::SharedSecret(add), add)),
            ],
        ];
        for mut pair in pairs {
            if self.item.secret == Secret::Guessed {
                pair.reverse();
            }
            let offered = pair.into_iter().flatten();
            choices.extend(offered.map(|(answer, add)| (answer, add.describe())));
        }
        if let Some((_, revert)) = self.item.reverts().first() {
            choices.push((Answer::Revert, revert.describe()));
        }
        if let Some(folder) = &self.item.folder
            && folder.files.len() > 1
        {
            let count = folder.files.len();
            let noun = folder.noun;
            choices.push((
                Answer::Open,
                format!("ask about each of its {count} {noun}s"),
            ));
        }
        choices
    }

    pub fn without_terminal(&self) -> Vec<(Answer<'_>, String)> {
        if !self.item.reviewed() {
            return Vec::new();
        }
        let mut answers = self.choices();
        answers.retain(|(answer, _)| !matches!(answer, Answer::Open));
        answers.push((Answer::Ignore, "ignore it from now on".into()));
        answers.push((Answer::Pass, "ask again at the next review".into()));
        answers
    }
}
