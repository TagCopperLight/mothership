use super::sign;
use crate::{
    fleet::{
        Fleet, checkout,
        stage::{self, About, Advance, Message, Outcome},
    },
    util::{
        output::{self, Row},
        prompt::Prompt,
    },
};
use anyhow::Result;

pub fn run(message: &str) -> Result<()> {
    let mut prompt = Prompt::new();
    let admin = checkout::admin()?;
    let Some(stage) = stage::stage(&mut prompt)? else {
        return Ok(());
    };
    stage.take_checkout(&admin)?;
    let key = sign::require_machine_key()?;
    let who = checkout::author(&admin)?;
    let about = About {
        rows: vec![Row::new("edits", format!("in {}", checkout::DIR))],
        ..About::default()
    };
    let outcome = stage.commit(
        &admin,
        &who,
        Message {
            text: message,
            about,
        },
        &key,
        &mut prompt,
        Advance::KeepEdits,
    )?;
    if let Outcome::Unchanged(_) = outcome {
        output::done("Nothing to commit");
    }
    outcome.say();
    Ok(())
}

pub fn edit_fleet(
    message: &str,
    command: impl FnOnce(&Fleet, &mut Prompt) -> Result<About>,
) -> Result<Outcome> {
    let key = sign::require_machine_key()?;
    let mut prompt = Prompt::new();
    let Some(stage) = stage::stage(&mut prompt)? else {
        return Ok(Outcome::Declined);
    };
    let fleet = Fleet::load_at(&stage.dir)?;
    let about = command(&fleet, &mut prompt)?;
    let who = checkout::author(fleet.admin())?;
    stage.commit(
        fleet.admin(),
        &who,
        Message {
            text: message,
            about,
        },
        &key,
        &mut prompt,
        Advance::Merge,
    )
}
