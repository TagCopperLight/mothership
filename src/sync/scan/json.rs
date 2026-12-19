use super::Report;
use crate::{
    sync::answer::Offer,
    sync::item::{Change, Section},
    trust::verify::Refused,
    util::hash,
};
use anyhow::Result;
use serde::Serialize;

#[derive(Serialize)]
pub struct State<'a> {
    digest: String,
    commit: &'a str,
    items: Vec<ItemState<'a>>,
}

#[derive(Serialize)]
struct ItemState<'a> {
    section: Section,
    area: &'static str,
    kind: &'static str,
    change: Change,
    user: Option<&'a str>,
    subject: &'a str,
    detail: String,
    note: &'a str,
    secret: bool,
    preview: Vec<String>,
    answers: Vec<Offered>,
}

#[derive(Serialize)]
struct Offered {
    answer: &'static str,
    does: String,
}

impl<'a> State<'a> {
    pub fn of(report: &'a Report, commit: &'a str) -> Result<Self> {
        let fleet = &report.fleet;
        let previews =
            crate::util::parallel::map(&report.shown, |item| Ok(item.preview.lines(&item.seen)))?;
        let items: Vec<ItemState> = report
            .shown
            .iter()
            .zip(previews)
            .map(|(item, preview)| ItemState {
                section: item.section,
                area: item.kind.area().title(),
                kind: item.kind.name(),
                change: item.change,
                user: item.member.map(|i| fleet.members[i].name.as_str()),
                subject: &item.subject,
                detail: item.verb(),
                note: &item.note,
                secret: item.shows_secret(),
                preview,
                answers: offered(&Offer::of(item)),
            })
            .collect();
        let digest = hash::sha256(&serde_json::to_vec(&(commit, &items))?);
        Ok(State {
            digest,
            commit,
            items,
        })
    }

    pub fn digest(&self) -> &str {
        &self.digest
    }

    pub fn print(&self, refused: Option<&Refused>) -> Result<()> {
        #[derive(Serialize)]
        struct Scan<'s> {
            #[serde(flatten)]
            state: &'s State<'s>,
            refused: Option<&'s Refused>,
        }
        let scan = Scan {
            state: self,
            refused,
        };
        println!("{}", serde_json::to_string_pretty(&scan)?);
        Ok(())
    }
}

fn offered(offer: &Offer) -> Vec<Offered> {
    offer
        .without_terminal()
        .into_iter()
        .map(|(answer, does)| Offered {
            answer: answer.name(),
            does,
        })
        .collect()
}
