use super::commits;
use crate::{
    fleet::Fleet,
    sync::item::{Item, Section},
    sync::kind::Kind,
    trust::{self, verify::Refused},
    util::output::{self, Block, Row},
    util::style::{Paint, Style},
};
use anyhow::Result;

impl Kind {
    pub fn area(self) -> Area {
        match self {
            Kind::Package => Area::Packages,
            Kind::Binary => Area::Binaries,
            Kind::Tool => Area::Tools,
            Kind::File | Kind::Home | Kind::Etc => Area::Files,
            Kind::Service => Area::Services,
            Kind::Container | Kind::Data => Area::Containers,
            Kind::UserService => Area::UserServices,
            Kind::Account => Area::Account,
            Kind::User => Area::Users,
            Kind::Shared => Area::Shared,
            Kind::Key => Area::Keys,
            Kind::Commit => Area::Commits,
            Kind::Dconf | Kind::Pref => Area::Settings,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Area {
    Packages,
    Binaries,
    Tools,
    Files,
    Services,
    Containers,
    Users,
    Shared,
    Keys,
    Commits,
    UserServices,
    Account,
    Settings,
}

impl Area {
    pub fn title(self) -> &'static str {
        match self {
            Area::Packages => "Packages",
            Area::Binaries => "Binaries",
            Area::Tools => "Tools",
            Area::Files => "Files",
            Area::Services => "Services",
            Area::Containers => "Containers",
            Area::Users => "Users",
            Area::Shared => "Shared files",
            Area::Keys => "Keys",
            Area::Commits => "Fleet commits",
            Area::UserServices => "User services",
            Area::Account => "Account",
            Area::Settings => "Settings",
        }
    }

    pub fn label(self, member: Option<&str>) -> String {
        let area = self.title().to_lowercase();
        match member {
            Some(name) => format!("{area} · {name}"),
            None => area,
        }
    }
}

pub fn label(fleet: &Fleet, item: &Item) -> String {
    let owner = owner(fleet, item).map(|i| fleet.members[i].name.as_str());
    item.kind.area().label(owner)
}

pub fn owner(fleet: &Fleet, item: &Item) -> Option<usize> {
    item.member.filter(|_| fleet.members.len() > 1)
}

pub fn row(fleet: &Fleet, item: &Item) -> Row {
    let row = Row::marked(label(fleet, item), item.mark(), &item.subject);
    let row = match item.beyond_sign() {
        Some(said) => row.saying(said, None),
        None => row,
    };
    let row = match item.shows_secret() {
        true => row.saying("secret", Some(Paint::Magenta)),
        false => row,
    };
    match item.kind {
        Kind::Key => row,
        _ => row.noting(&item.note),
    }
}

pub fn print_trust(fleet: &Fleet) -> Result<()> {
    if let Some(command) = trust::trust_command(fleet)? {
        println!(
            "{} On a machine that signs for the fleet, run",
            Style::stdout().next()
        );
        println!("{command}");
    }
    Ok(())
}

pub fn block<'a>(
    fleet: &Fleet,
    section: Section,
    items: impl IntoIterator<Item = &'a Item>,
) -> Block {
    Block {
        title: section.title(),
        paint: section.paint(),
        rows: items.into_iter().map(|item| row(fleet, item)).collect(),
    }
}

pub fn print_refused(commit: &Refused) {
    let item = commits::refused(commit);
    let row = Row::marked("commit", item.mark(), &item.subject);
    output::show(&[Block {
        title: Section::Attention.title(),
        paint: Section::Attention.paint(),
        rows: vec![
            row.saying(item.beyond_sign().unwrap_or_default(), None)
                .noting(&item.note),
        ],
    }]);
    output::next([commits::settle()]);
}
