use crate::{
    fleet::{
        Fleet,
        checkout::{self, DIR},
        stage::{self, Advance, Message, Outcome},
        sync::{self, Anchor, Remote},
    },
    home::snapshot::Snapshot,
    secrets,
    sync::scan,
    trust::github,
    trust::recovery,
    trust::sign::{self, Reach, Signer},
    util::cmd::As,
    util::output::{self, Block, Row},
    util::prompt::{Pick, Prompt},
    util::style::Paint,
};
use anyhow::{Context, Result, bail};
use std::{ffi::OsStr, fs, path::Path};

const GITCONFIG: &str = ".gitconfig";

#[derive(Clone, Copy)]
enum Next {
    Code,
    Recovery,
}

pub fn keys(prompt: &mut Prompt) -> Result<()> {
    let admin = checkout::admin()?;
    loop {
        let anchored = sync::anchored()?;
        let fleet = match anchored {
            true => Fleet::load()?,
            false => Fleet::load_at(Path::new(DIR))?,
        };
        crate::trust::create_keys(&fleet)?;
        let command = crate::trust::trust_command(&fleet)?;
        let vouched = fleet
            .machines
            .signers()?
            .iter()
            .any(|signer| signer.reach != Reach::Versions);
        match &command {
            None if anchored => return Ok(()),
            _ if !vouched => {
                println!(
                    "No machine signs for the fleet yet, so the recovery key lets this one in."
                );
                recover(prompt, &fleet, anchored)?;
                continue;
            }
            None => println!("This machine needs a fleet commit to trust first."),
            Some(_) => scan::print_trust(&fleet)?,
        }
        println!();
        let picks = [
            Pick::new('c', "code", "type the code it prints", Next::Code),
            Pick::new('r', "recovery", "type the recovery key", Next::Recovery),
        ];
        match prompt.pick(&picks)? {
            Some(Next::Code) => {
                let code = prompt.line("Code")?;
                if let Err(e) = sync::sync_from(&admin, Remote::Fetch, Anchor::Code(&code)) {
                    output::failed(format!("That code doesn't work: {e:#}"));
                    println!();
                }
            }
            Some(Next::Recovery) => recover(prompt, &fleet, anchored)?,
            None => bail!("install stopped before the fleet trusted this machine"),
        }
    }
}

fn recover(prompt: &mut Prompt, fleet: &Fleet, anchored: bool) -> Result<()> {
    let admin = fleet.admin();
    let age = match &fleet.recovery {
        None => {
            if !fleet.machines.signers()?.is_empty() {
                bail!(
                    "the fleet names no recovery key, and machines would refuse a key made now: \
                     type the code `sudo mothership trust` prints on a machine that signs"
                );
            }
            println!("The fleet has no recovery key yet");
            let age = recovery::new_key(prompt)?;
            if !anchored {
                let rows = sync::newest(admin, 5)?;
                output::show(&[Block {
                    title: "The fleet's newest commits",
                    paint: Paint::Yellow,
                    rows: rows.iter().map(|line| Row::new("commit", line)).collect(),
                }]);
                println!();
                if !prompt.confirm("Trust the fleet as it is")? {
                    bail!("install stopped before the fleet trusted this machine");
                }
                sync::sync_from(admin, Remote::Skip, Anchor::Tip)?;
            }
            age
        }
        Some(named) => {
            let age = secrets::identity(&prompt.hidden("Recovery key")?)?;
            println!();
            if secrets::public(&age) != named.key {
                return Err(recovery::wrong_key());
            }
            if !anchored {
                let signer = Signer::recovery(&sign::public(&sign::recovery_key(&age))?)?;
                sync::sync_from(admin, Remote::Skip, Anchor::SignedBy(&signer))?;
            }
            age
        }
    };
    let Some(stage) = stage::stage(prompt)? else {
        bail!("install stopped before the fleet trusted this machine");
    };
    recovery::claim(&stage.dir, &age)?;
    let staged = Fleet::load_at(&stage.dir)?;
    let entries = crate::trust::pending(&staged)?;
    let mut keys = staged.keys().clone();
    keys.push(age.clone());
    let trusted = crate::trust::trust_host(
        &staged,
        &keys,
        &staged.name,
        &staged.machine,
        &entries,
        prompt,
    )?;
    let who = author(&staged, prompt)?;
    let message = Message {
        text: &format!("Trust {} as {}", staged.name, staged.type_name),
        about: trusted.about,
    };
    let key = sign::recovery_key(&age);
    let outcome = stage.commit(admin, &who, message, &key, prompt, Advance::Merge)?;
    if let Outcome::Declined = outcome {
        bail!("install stopped before the fleet trusted this machine");
    }
    outcome.say();
    github::add(admin, &trusted.uploads)?;
    sync::sync(admin, Remote::Skip).map(drop)
}

fn author(fleet: &Fleet, prompt: &mut Prompt) -> Result<String> {
    let admin = fleet.admin();
    if let Some(who) = checkout::author_if_set(admin)? {
        return Ok(who);
    }
    if let Some(who) = fleet_author(fleet)? {
        return Ok(who);
    }
    let name = prompt.line("Your name, for the fleet's commits")?;
    let email = prompt.line("Your email, for the fleet's commits")?;
    println!();
    Ok(format!("{name} <{email}>"))
}

fn fleet_author(fleet: &Fleet) -> Result<Option<String>> {
    let admin = fleet.admin();
    let member = fleet
        .members
        .iter()
        .find(|member| member.name == admin.name)
        .with_context(|| format!("{} lists no user {}", fleet.type_name, admin.name))?;
    let root = member.chezmoi_root(fleet);
    let empty = Snapshot::take(admin, &[])?;
    let target = admin.home.join(GITCONFIG);
    let managed = root.output(&empty, &[OsStr::new("managed"), target.as_os_str()])?;
    if managed.trim_ascii().is_empty() {
        return Ok(None);
    }
    let config = tempfile::NamedTempFile::new()?;
    fs::write(
        config.path(),
        root.output(&empty, &[OsStr::new("cat"), target.as_os_str()])?,
    )?;
    let path = config.path().to_string_lossy();
    checkout::author_from(|key| checkout::git_config(As::Root, &["config", "--file", &path, key]))
}
