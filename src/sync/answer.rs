use crate::{
    fleet::edit::Add,
    sync::item::{Adding, Item, Secret},
};

#[derive(Clone, Copy)]
pub enum Answer<'a> {
    Add(&'a Add),
    Secret(&'a Add),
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
            Answer::Revert => "revert",
            Answer::Open => "open",
            Answer::Ignore => "ignore",
            Answer::Pass => "pass",
            Answer::Quit => "quit",
        }
    }
}

pub struct Offer<'a> {
    item: &'a Item,
    add: Option<&'a Add>,
    encrypted: Option<Add>,
}

impl<'a> Offer<'a> {
    pub fn of(item: &'a Item) -> Self {
        let add = match &item.add {
            Adding::Offered(add) => Some(add),
            Adding::Refused(_) | Adding::Never => None,
        };
        let encrypted = add
            .filter(|_| matches!(item.secret, Secret::No | Secret::Guessed))
            .and_then(Add::encrypted);
        Offer {
            item,
            add,
            encrypted,
        }
    }

    pub fn choices(&self) -> Vec<(Answer<'_>, String)> {
        let mut choices = Vec::new();
        if let Some(add) = self.add {
            choices.push((Answer::Add(add), add.describe()));
        }
        if let Some(encrypted) = &self.encrypted {
            let secret = (Answer::Secret(encrypted), encrypted.describe());
            match self.item.secret {
                Secret::Guessed => choices.insert(0, secret),
                _ => choices.push(secret),
            }
        }
        if let Some((_, revert)) = self.item.reverts().first() {
            choices.push((Answer::Revert, revert.describe()));
        }
        if let Some(folder) = &self.item.folder
            && folder.files.len() > 1
        {
            let count = folder.files.len();
            choices.push((Answer::Open, format!("ask about each of its {count} files")));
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
