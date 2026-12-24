use crate::{
    fleet::edit::{self, Add, Applied, OwnerOnly},
    fleet::{
        Fleet, checkout,
        git::short,
        stage::{self, Advance, Outcome as Pushed, Stage, UNCHANGED},
    },
    sync::answer::{Answer, Offer},
    sync::item::{Adding, Change, Item},
    sync::kind::Kind,
    sync::record::Record,
    sync::revert,
    sync::scan::{self, json},
    system::host,
    trust::sign::{self, Signer},
    util::output::{self, Block, Mark, Next, Row},
    util::progress,
    util::prompt::{self, MenuLine, Prompt},
    util::style::{self, Paint, Style},
};
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, VecDeque},
    fs,
    path::Path,
};

pub fn run(file: Option<&Path>) -> Result<()> {
    let mut prompt = match file {
        Some(_) => Prompt::yes(),
        None => Prompt::new(),
    };
    let Some(mut stage) = stage::stage(&mut prompt)? else {
        return Ok(());
    };
    let report = scan::collect(&stage.dir)?;
    let signer = stage.machine_signer()?;
    let key = sign::require_machine_key()?;
    let answered = match file {
        Some(file) => from_file(file, &report, &mut stage, signer.as_ref(), &mut prompt),
        None => ask(&report, &mut stage, signer.as_ref(), &mut prompt),
    };
    let answers = match answered {
        Ok(answers) => answers,
        Err(e) => {
            stage.finish()?;
            if prompt::stopped(&e) {
                println!("{UNCHANGED}");
                return Ok(());
            }
            return Err(e);
        }
    };
    let fleet = &report.fleet;
    let message = match answers.tally.parts() {
        parts if parts.is_empty() => format!("Review on {}", host::name()?),
        parts => format!("Review on {}: {}", host::name()?, parts.join(", ")),
    };
    let left = answers.left(&report);
    let prepared = stage.prepare(&checkout::author(fleet.admin())?, &message, &key)?;
    let question = match (&prepared, answers.reverts.is_empty()) {
        (Some(_), true) => "Commit and push",
        (Some(_), false) => "Commit, push and revert",
        (None, false) => "Revert",
        (None, true) => {
            match answers.answered.is_empty() && left.review == 0 {
                true => output::done("Nothing to review"),
                false => println!("{UNCHANGED}"),
            }
            left.say();
            return stage.finish();
        }
    };
    let mut blocks = Vec::new();
    if let Some(prepared) = &prepared {
        blocks.push(prepared.block(Vec::new())?);
    }
    blocks.push(answers.here(fleet));
    output::show(&blocks);
    println!();
    if !prompt.confirm(question)? {
        println!("{UNCHANGED}");
        return stage.finish();
    }
    let pushed = match prepared {
        Some(prepared) => match prepared.publish(fleet.admin(), Advance::Merge)? {
            Pushed::Pushed(commit) => Some(commit),
            _ => None,
        },
        None => None,
    };
    for owner_only in answers.owner_only.iter().flat_map(|(_, all)| all) {
        owner_only.run()?;
    }
    let reverted = revert_all(fleet, &answers.reverts)?;
    let said = [
        pushed.map(|commit| format!("pushed {}", short(&commit))),
        (reverted > 0).then(|| format!("reverted {}", style::count(reverted, "change"))),
    ];
    let said: Vec<String> = said.into_iter().flatten().collect();
    if !said.is_empty() {
        output::done(style::capitalize(&style::list(&said)));
    }
    left.say();
    stage.finish()
}

struct Left {
    review: usize,
    apply: usize,
}

impl Left {
    fn say(&self) {
        let steps = [Next::review(self.review), Next::apply(self.apply)];
        output::next(steps.into_iter().flatten());
    }
}

struct Reverting<'a> {
    item: &'a Item,
    subject: String,
    revert: revert::Owned<'a>,
}

struct Answers<'a> {
    items: &'a [Item],
    tally: Tally,
    reverts: Vec<Reverting<'a>>,
    owner_only: Vec<(&'a Item, Vec<OwnerOnly>)>,
    answered: Vec<&'a Item>,
    settled: Vec<&'a Item>,
    opened: usize,
}

enum Outcome {
    Done(&'static str),
    Declined,
    Unsignable(String),
}

impl<'a> Answers<'a> {
    fn new(items: &'a [Item]) -> Self {
        Answers {
            items,
            tally: Tally::default(),
            reverts: Vec::new(),
            owner_only: Vec::new(),
            answered: Vec::new(),
            settled: Vec::new(),
            opened: 0,
        }
    }

    fn here(&self, fleet: &Fleet) -> Block {
        let reverts = self.reverts.iter().map(|reverting| {
            let revert = reverting.revert.1;
            let label = scan::label(fleet, reverting.item);
            let row = Row::marked(label, reverting.item.undone(), &reverting.subject);
            match revert.fits_a_sign() {
                true => row,
                false => row.saying(revert.describe(), None),
            }
        });
        let owner_only = self.owner_only.iter().map(|(item, _)| {
            Row::marked(scan::label(fleet, item), Mark::Changed, &item.subject)
                .saying("only its owner may read it", None)
        });
        Block {
            title: "Back on this machine",
            paint: Paint::Yellow,
            rows: reverts.chain(owner_only).collect(),
        }
    }

    fn left(&self, report: &scan::Report) -> Left {
        let reviewed = report.shown.iter().filter(|item| item.reviewed()).count();
        let sorted = self.answered.len() + self.settled.len() - self.tally.passed;
        Left {
            review: reviewed + self.opened - sorted,
            apply: report.shown.len() - reviewed,
        }
    }

    fn is_settled(&self, item: &Item) -> bool {
        self.settled.iter().any(|known| std::ptr::eq(*known, item))
    }

    fn shared_with(&self, fleet: &Fleet, item: &Item, answer: Answer) -> Vec<&'a Item> {
        let users = match answer {
            Answer::Shared(Add::Share { users, .. })
            | Answer::SharedSecret(Add::Share { users, .. }) => users,
            _ => return Vec::new(),
        };
        self.items
            .iter()
            .filter(|other| other.reviewed() && other.subject == item.subject)
            .filter(|other| {
                other
                    .member
                    .is_some_and(|i| users.contains(&fleet.members[i].name))
            })
            .collect()
    }

    fn answer(
        &mut self,
        answer: Answer,
        item: &'a Item,
        fleet: &Fleet,
        stage: &mut Stage,
        signer: Option<&Signer>,
        prompt: &mut Prompt,
    ) -> Result<Outcome> {
        if self.is_settled(item) {
            bail!("the shared answer on another home settled it already");
        }
        let shared_with = self.shared_with(fleet, item, answer);
        if let Some(other) = shared_with.iter().find(|other| {
            self.answered
                .iter()
                .any(|known| std::ptr::eq(*known, **other))
        }) {
            let name = other.member.map(|i| fleet.members[i].name.as_str());
            bail!(
                "{}'s {} has an answer of its own already",
                name.unwrap_or_default(),
                other.subject
            );
        }
        let member = item.member.map(|i| &fleet.members[i]);
        let mut then = None;
        let mut reverts = Vec::new();
        let done = match answer {
            Answer::Quit | Answer::Open => {
                unreachable!("review handles quit and open before an answer")
            }
            Answer::Add(add)
            | Answer::Secret(add)
            | Answer::Shared(add)
            | Answer::SharedSecret(add) => {
                let does = match item.change {
                    Change::Removed => "removes",
                    _ => "adds",
                };
                if !confirm_files(item, does, prompt)? {
                    return Ok(Outcome::Declined);
                }
                match add.apply(fleet, member, prompt, &item.seen)? {
                    Applied::Declined => return Ok(Outcome::Declined),
                    Applied::Added => {}
                    Applied::AddedThen(owner_only) => then = Some(owner_only),
                }
                match answer.shares() {
                    true => "added to shared/",
                    false => "added to the fleet",
                }
            }
            Answer::Revert => {
                let does = match (item.kind, item.change) {
                    (crate::sync::kind::Kind::Dconf, _) => "resets",
                    (_, Change::Removed) => "restores",
                    _ => "deletes",
                };
                if !confirm_files(item, does, prompt)? {
                    return Ok(Outcome::Declined);
                }
                reverts = item.reverts();
                "to revert"
            }
            Answer::Ignore => {
                for line in item.ignore_lines() {
                    edit::ignore(fleet, member, &line)?;
                }
                "ignored"
            }
            Answer::Pass => "passed",
        };
        if !matches!(answer, Answer::Pass | Answer::Revert)
            && let Some(why) = stage.keep_if_signable(signer)?
        {
            return Ok(Outcome::Unsignable(why));
        }
        let reverts = reverts.into_iter().map(|(subject, revert)| Reverting {
            item,
            subject: subject.to_owned(),
            revert: (item.member, revert),
        });
        self.reverts.extend(reverts);
        self.owner_only.extend(then.map(|then| (item, then)));
        self.answered.push(item);
        self.settled.extend(shared_with);
        self.tally.count(answer);
        Ok(Outcome::Done(done))
    }
}

#[derive(Default)]
struct Tally {
    added: usize,
    shared: usize,
    reverted: usize,
    ignored: usize,
    passed: usize,
}

impl Tally {
    fn parts(&self) -> Vec<String> {
        [
            (self.added, "added"),
            (self.shared, "shared"),
            (self.ignored, "ignored"),
        ]
        .iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, what)| format!("{count} {what}"))
        .collect()
    }

    fn count(&mut self, answer: Answer) {
        let count = match answer {
            Answer::Add(_) | Answer::Secret(_) => &mut self.added,
            Answer::Shared(_) | Answer::SharedSecret(_) => &mut self.shared,
            Answer::Revert => &mut self.reverted,
            Answer::Ignore => &mut self.ignored,
            Answer::Pass => &mut self.passed,
            Answer::Open | Answer::Quit => return,
        };
        *count += 1;
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Given {
    digest: String,
    answers: BTreeMap<usize, String>,
}

fn from_file<'a>(
    file: &Path,
    report: &'a scan::Report,
    stage: &mut Stage,
    signer: Option<&Signer>,
    prompt: &mut Prompt,
) -> Result<Answers<'a>> {
    let text = fs::read_to_string(file).with_context(|| format!("reading {}", file.display()))?;
    let given: Given =
        serde_json::from_str(&text).with_context(|| format!("reading {}", file.display()))?;
    if json::State::of(report, stage.base())?.digest() != given.digest {
        bail!(
            "the machine or the fleet changed since the scan these answers follow, \
             so nothing changed: scan again"
        );
    }
    let offers: Vec<Offer> = report.shown.iter().map(Offer::of).collect();
    let mut picked = Vec::new();
    for (&i, name) in &given.answers {
        let offer = offers
            .get(i)
            .with_context(|| format!("the scan has no item {i}"))?;
        let offered = offer.without_terminal();
        let Some(answer) = offered
            .iter()
            .map(|(answer, _)| *answer)
            .find(|a| a.name() == name)
        else {
            let names: Vec<&str> = offered.iter().map(|(answer, _)| answer.name()).collect();
            bail!(
                "item {i}, {}, takes {}, not {name}",
                report.shown[i].subject,
                match names.is_empty() {
                    true => "no answer".to_owned(),
                    false => names.join(", "),
                }
            );
        };
        picked.push((&report.shown[i], answer));
    }
    let mut answers = Answers::new(&report.shown);
    for (item, answer) in picked {
        let subject = &item.subject;
        match answers
            .answer(answer, item, &report.fleet, stage, signer, prompt)
            .with_context(|| format!("{subject}: {}", answer.name()))?
        {
            Outcome::Done(_) => {}
            Outcome::Declined => unreachable!("answers from a file confirm every question"),
            Outcome::Unsignable(why) => {
                bail!(
                    "this machine can't sign {subject}: {}, so nothing changed: {why}",
                    answer.name()
                )
            }
        }
    }
    Ok(answers)
}

fn ask<'a>(
    report: &'a scan::Report,
    stage: &mut Stage,
    signer: Option<&Signer>,
    prompt: &mut Prompt,
) -> Result<Answers<'a>> {
    let fleet = &report.fleet;
    let style = Style::stdout();
    let mut queue: VecDeque<&Item> = report.shown.iter().filter(|item| item.reviewed()).collect();
    let reviewed = queue.len();
    let mut total = reviewed;

    let mut answers = Answers::new(&report.shown);
    let mut last: Option<String> = None;
    let mut first = true;
    let mut n = 0;
    'items: while let Some(item) = queue.pop_front() {
        if style.terminal {
            print!("{}", style::CLEAR);
            if let Some(last) = last.take() {
                println!("{} {}\n", style.done(), style.paint(last, &[Paint::Dim]));
            }
        } else if !std::mem::take(&mut first) {
            println!();
        }
        let header = style.paint(format!("{} of {total}", n + 1), &[Paint::Bold]);
        match style.terminal {
            true => println!("{header}  {}", bar(n, total, style)),
            false => println!("{header}"),
        }
        println!();
        output::show_row(scan::row(fleet, item));
        if item.kind == Kind::Key {
            scan::print_trust(fleet)?;
        }
        println!();
        if item.preview.show(&item.seen, style) {
            println!();
        }

        let offer = Offer::of(item);
        let choices = offer.choices();
        let mut keys: Vec<(char, Answer)> = choices
            .iter()
            .map(|(answer, _)| *answer)
            .chain(Answer::ALWAYS)
            .map(|answer| (answer.key(), answer))
            .collect();
        let shown: Vec<String> = keys.iter().map(|(key, _)| key.to_string()).collect();
        let mut lines = shown.iter().zip(&keys).map(|(key, (_, answer))| {
            let about = choices
                .iter()
                .find(|(offered, _)| offered.key() == answer.key())
                .map_or("", |(_, about)| about);
            MenuLine::new(key, answer.name(), about)
        });
        let offered: Vec<MenuLine> = lines.by_ref().take(choices.len()).collect();
        let always: Vec<MenuLine> = lines.collect();
        if let Adding::Refused(why) = item.add {
            let why = format!("  can't add: {why}");
            println!("{}", style.paint(why, &[Paint::Dim]));
        }
        prompt::show_menu(&offered, &always);

        loop {
            let answer = match prompt.ask(prompt::ASKS, &keys)? {
                None | Some(Answer::Quit) => {
                    queue.push_front(item);
                    break 'items;
                }
                Some(Answer::Open) => {
                    let files = &item
                        .folder
                        .as_ref()
                        .expect("open is offered with a folder")
                        .files;
                    for file in files.iter().rev() {
                        queue.push_front(file);
                    }
                    total += files.len() - 1;
                    answers.opened += files.len() - 1;
                    last = Some(format!("{} opened", style::clean(&item.subject)));
                    continue 'items;
                }
                Some(answer) => answer,
            };
            match answers.answer(answer, item, fleet, stage, signer, prompt) {
                Ok(Outcome::Done(done)) => {
                    last = Some(format!("{} {done}", style::clean(&item.subject)));
                    let before = queue.len();
                    queue.retain(|queued| !answers.is_settled(queued));
                    total -= before - queue.len();
                    break;
                }
                Ok(Outcome::Declined) => {}
                Ok(Outcome::Unsignable(why)) => {
                    output::failed(format!(
                        "This machine can't sign that, so answer it from one that can: {why}"
                    ));
                    keys.retain(|(key, _)| *key != answer.key());
                }
                Err(e) if prompt::stopped(&e) => return Err(e),
                Err(e) => output::failed(style::clean_lines(&format!("{e:#}"))),
            }
        }
        n += 1;
    }

    if style.terminal {
        print!("{}", style::CLEAR);
    } else if reviewed > 0 {
        println!();
    }
    Ok(answers)
}

fn bar(done: usize, total: usize, style: Style) -> String {
    const WIDTH: usize = 20;
    let filled = (done * WIDTH).div_ceil(total.max(1));
    format!(
        "{}{}",
        style.paint("━".repeat(filled), &[Paint::Cyan]),
        style.paint("━".repeat(WIDTH - filled), &[Paint::Dim])
    )
}

fn confirm_files(item: &Item, does: &str, prompt: &mut Prompt) -> Result<bool> {
    match &item.folder {
        Some(folder) => {
            let items = style::count(folder.files.len(), folder.noun);
            prompt.confirm(&format!("That {does} {items}. Go on"))
        }
        None => Ok(true),
    }
}

fn revert_all(fleet: &Fleet, reverts: &[Reverting]) -> Result<usize> {
    let mut record = Record::load()?;
    let mut done = 0;
    for reverting in reverts {
        let (member, revert) = reverting.revert;
        let user = member.map(|i| fleet.members[i].name.as_str());
        let task = progress::start(&reverting.subject, "reverting");
        match revert::run(fleet, &[(member, revert)]) {
            Ok(()) => {
                task.clear();
                record.reverted(user, revert)?;
                done += 1;
            }
            Err(e) => task.failed("couldn't revert it", &format!("{e:#}")),
        }
    }
    record.save()?;
    Ok(done)
}
