use super::Report;
use crate::{
    fleet::Fleet,
    sync::item::{Item, Secret, Section},
    sync::kind::Kind,
    util::style::{self, Paint, Style},
};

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
}

pub fn heading(fleet: &Fleet, item: &Item) -> String {
    let area = item.kind.area().title();
    match owner(fleet, item) {
        Some(i) => format!("{area} · {}", fleet.members[i].name),
        None => area.to_owned(),
    }
}

pub fn owner(fleet: &Fleet, item: &Item) -> Option<usize> {
    item.member.filter(|_| fleet.members.len() > 1)
}

pub fn summary(report: &Report, style: Style) {
    let count = |section| {
        report
            .shown
            .iter()
            .filter(|item| item.section == section)
            .count()
    };
    let review = count(Section::Attention) + count(Section::Machine);
    let apply = count(Section::Fleet);
    let bold = |n: usize| style.paint(n, &[Paint::Bold]);
    if review + apply == 0 {
        println!(
            "{} Nothing differs from the {} type",
            style.paint("✓", &[Paint::Green, Paint::Bold]),
            report.fleet.type_name
        );
    }
    if review > 0 {
        println!("{} to review     {}", bold(review), style.command("review"));
    }
    if apply > 0 {
        println!("{} to apply      {}", bold(apply), style.command("apply"));
    }
}

pub fn print_section(fleet: &Fleet, section: Section, items: &[&Item], style: Style) {
    if items.is_empty() {
        return;
    }
    let title = format!("{} · {}", section.title(), items.len());
    println!("{}", style.paint(title, &[Paint::Bold, section.paint()]));
    print_groups(fleet, items, style);
}

pub fn print_groups(fleet: &Fleet, items: &[&Item], style: Style) {
    let columns = Columns::of(items);
    for group in items.chunk_by(|a, b| heading(fleet, a) == heading(fleet, b)) {
        println!(
            "  {}",
            style.paint(heading(fleet, group[0]), &[Paint::Bold])
        );
        for item in group {
            println!("{}", line(item, style, columns));
        }
    }
    println!();
}

#[derive(Clone, Copy)]
pub struct Columns {
    subject: usize,
    verb: usize,
}

impl Columns {
    pub fn of(items: &[&Item]) -> Self {
        let widest = |text: &dyn Fn(&Item) -> usize| items.iter().map(|i| text(i)).max();
        Columns {
            subject: widest(&|i| style::visible(&style::clean(&i.subject)))
                .unwrap_or(0)
                .min(style::LEFT_COLUMN),
            verb: widest(&|i| style::visible(&i.verb())).unwrap_or(0),
        }
    }
}

pub fn line(item: &Item, style: Style, columns: Columns) -> String {
    let (sign, paint) = item.sign();
    let verb_paint = match item.section {
        Section::Fleet => Paint::Cyan,
        _ => paint,
    };
    let mut extras = Vec::new();
    if matches!(item.secret, Secret::Guessed | Secret::Token | Secret::Fleet) {
        extras.push(style.paint("secret", &[Paint::Magenta, Paint::Bold]));
    }
    if !item.note.is_empty() {
        extras.push(style.paint(style::clean(&item.note), &[Paint::Dim]));
    }
    let subject = style::clean(&item.subject);
    let text = format!(
        "    {} {}  {}  {}",
        style.paint(sign, &[paint, Paint::Bold]),
        style::pad(&subject, columns.subject),
        style::pad(&style.paint(item.verb(), &[verb_paint]), columns.verb),
        extras.join("  "),
    );
    let text = text.trim_end();
    if style.terminal {
        style::wrap(text, style::width()).join("\n")
    } else {
        text.to_owned()
    }
}
