use crate::{
    fleet::{
        Fleet,
        credentials::{self, Host},
        stage::About,
    },
    secrets, trust,
    util::file,
    util::prompt::Prompt,
};
use anyhow::{Result, bail};
use std::fs;

pub fn run(host: &str) -> Result<()> {
    let host = Host::parse(host)?;
    let message = format!("Set the credential for {host}");
    let outcome = trust::commit::edit_fleet(&message, |fleet, prompt| {
        set(fleet, host, prompt).map(|()| About::default())
    })?;
    outcome.say();
    Ok(())
}

fn set(fleet: &Fleet, host: Host, prompt: &mut Prompt) -> Result<()> {
    let path = credentials::path(&fleet.dir, host);
    let held = fs::symlink_metadata(&path).is_ok();
    let readers = credentials::readers(&fleet.dir, host)?;
    if readers.is_empty() {
        bail!("no type marks a source on {host} private, so no machine needs its credential");
    }
    let token = match held {
        true => {
            let value = prompt.hidden_or_empty(&format!(
                "{host}'s token, or nothing to keep the current one"
            ))?;
            match value.is_empty() {
                true => fleet.root_keys().decrypt(&path)?,
                false => value.into_bytes(),
            }
        }
        false => prompt.hidden(&format!("{host}'s token"))?.into_bytes(),
    };
    let shown: Vec<String> = readers.iter().map(ToString::to_string).collect();
    let question = format!(
        "Encrypt {host}'s credential for {} and the recovery key",
        shown.join(", ")
    );
    if !prompt.confirm(&question)? {
        bail!("{host}'s credential stays as it was");
    }
    let sealed = secrets::encrypt_for(&trust::sealed_list(fleet, &path)?, &token)?;
    file::write(&path, &sealed, 0o644)
}

#[cfg(test)]
#[path = "../../../tests/fleet/edit/credential.rs"]
mod tests;
