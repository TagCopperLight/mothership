use crate::{
    fleet::git::short,
    sync::item::{Change, Item, Section},
    sync::kind::Kind,
    trust::verify::Refused,
    util::output::Next,
};

pub fn refused(commit: &Refused) -> Item {
    let subject = format!("{} {}", short(&commit.commit), commit.subject);
    let detail = format!(
        "refused, {}, claims to be by {}",
        commit.date, commit.author
    );
    let mut item = Item::new(Kind::Commit, Change::Added, subject, detail).noting(&commit.why);
    item.section = Section::Attention;
    item
}

pub fn settle() -> Next {
    Next::mothership(
        "commit <message>",
        "vouch for the refused commit or drop it",
    )
}
