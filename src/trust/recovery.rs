use crate::{
    fleet::{
        Fleet, MANIFEST, Manifest, checkout,
        stage::{self, Advance, Outcome},
        sync::{self, Remote},
    },
    secrets::{self, Keys},
    trust,
    trust::sign,
    util::file,
    util::prompt::Prompt,
};
use age::{secrecy::ExposeSecret, x25519};
use anyhow::{Context, Result, anyhow, bail};
use std::path::Path;
use toml_edit::{DocumentMut, Item, Table};

#[derive(Clone, Copy)]
enum From {
    New,
    Typed,
}

pub fn wrong_key() -> anyhow::Error {
    anyhow!("that isn't the recovery key the fleet's {MANIFEST} names")
}

pub fn claim(dir: &Path, key: &x25519::Identity) -> Result<()> {
    match Manifest::read(dir)?.recovery() {
        None => name(&dir.join(MANIFEST), key),
        Some(named) if named.key == secrets::public(key) => Ok(()),
        Some(_) => Err(wrong_key()),
    }
}

pub fn new_key(prompt: &mut Prompt) -> Result<x25519::Identity> {
    let answers = [('n', From::New), ('t', From::Typed)];
    match prompt.ask("n make a new one · t type the one you have ›", &answers)? {
        None => bail!("the fleet's recovery key stays as it was"),
        Some(From::New) => {
            let key = x25519::Identity::generate();
            println!(
                "The recovery key opens every secret, signs any change, and nothing else keeps \
                 it. Write it on paper and in your password manager:"
            );
            println!("  {}", key.to_string().expose_secret());
            Ok(key)
        }
        Some(From::Typed) => secrets::identity(&prompt.hidden("Recovery key:")?),
    }
}

fn name(path: &Path, key: &x25519::Identity) -> Result<()> {
    let mut doc: DocumentMut = file::read_if_any(path)?
        .unwrap_or_default()
        .parse()
        .with_context(|| format!("parsing {}", path.display()))?;
    let mut recovery = Table::new();
    recovery.insert("age", secrets::public(key).into());
    recovery.insert("signing", sign::public(&sign::recovery_key(key))?.into());
    doc.insert("recovery", Item::Table(recovery));
    file::write(path, doc.to_string().as_bytes(), 0o644)
}

pub fn change(prompt: &mut Prompt) -> Result<()> {
    let admin = checkout::admin()?;
    sync::sync(&admin, Remote::Fetch)?;
    let Some(stage) = stage::stage(prompt)? else {
        return Ok(());
    };
    let old = secrets::identity(&prompt.hidden("The fleet's recovery key now:")?)?;
    let old_public = secrets::public(&old);
    let current_recovery = Manifest::read(&stage.dir)?
        .recovery()
        .with_context(|| format!("the fleet's {MANIFEST} names no recovery key"))?;
    if old_public != current_recovery.key {
        return Err(wrong_key());
    }
    println!("The new recovery key:");
    let new = new_key(prompt)?;
    if secrets::public(&new) == old_public {
        bail!("that's the recovery key the fleet has already");
    }
    name(&stage.dir.join(MANIFEST), &new)?;
    let fleet = Fleet::load_at(&stage.dir)?;
    let mut keys = Keys::default();
    keys.push(old.clone());
    trust::reseal_everything(&fleet, &keys, prompt)?;
    let key = sign::recovery_key(&old);
    let message = "Change the recovery key";
    let who = checkout::author(&admin)?;
    if let Outcome::Pushed(_) = stage.commit(&admin, &who, message, &key, prompt, Advance::Merge)? {
        println!("The old recovery key opens what git history keeps, so change those secrets too.");
    }
    Ok(())
}

#[cfg(test)]
#[path = "../../tests/trust/recovery.rs"]
mod tests;
