use super::sign::{self, Commit, Reach, Signer};
use crate::{
    fleet::{
        MANIFEST,
        git::{Git, RawChange, short},
        machines::{self, Machines},
    },
    release, services,
    util::style,
};
use anyhow::{Context, Result, bail};
use ssh_key::PrivateKey;
use std::{collections::HashMap, path::Path};

const PLAIN: &str = "100644";

#[derive(Debug, serde::Serialize)]
pub struct Refused {
    pub commit: String,
    pub author: String,
    pub date: String,
    pub subject: String,
    pub why: String,
}

pub struct Checked {
    pub commit: String,
    pub refused: Option<Refused>,
    pub steps: Vec<Step>,
}

pub struct Step {
    pub parent: String,
    pub commit: String,
    pub reach: Reach,
}

struct TrustState {
    machines: Machines,
    signers: Vec<Signer>,
    recovery: Option<Signer>,
}

impl TrustState {
    fn load(git: &Git, commit: &str) -> Result<Self> {
        let machines = git.machines(commit)?;
        let signers = machines.signers()?;
        let recovery = git.recovery(commit)?;
        Ok(TrustState {
            machines,
            signers,
            recovery,
        })
    }

    fn trusted(&self) -> Vec<Signer> {
        let mut trusted = self.signers.clone();
        trusted.extend(self.recovery.clone());
        trusted
    }
}

pub fn check(git: &Git, from: &str, to: &str) -> Result<Checked> {
    if from == to {
        return Ok(Checked {
            commit: from.to_owned(),
            refused: None,
            steps: Vec::new(),
        });
    }
    follows(git, from, to)?;
    let entries = git.log_raw(from, to)?;
    if entries.is_empty() {
        return Ok(Checked {
            commit: from.to_owned(),
            refused: None,
            steps: Vec::new(),
        });
    }
    let mut specs: Vec<String> = Vec::with_capacity(entries.len() * 2);
    for entry in &entries {
        specs.push(entry.commit.clone());
    }
    let mut version_oids: Vec<String> = Vec::new();
    for entry in &entries {
        for change in &entry.changes {
            if change.old_mode == PLAIN
                && change.new_mode == PLAIN
                && (services::is_service_toml(&change.path)
                    || release::is_system_toml(&change.path))
            {
                version_oids.push(change.old_oid.clone());
                version_oids.push(change.new_oid.clone());
            }
        }
    }
    version_oids.sort();
    version_oids.dedup();
    specs.extend(version_oids.iter().cloned());
    let objects = git.objects_batch(&specs)?;
    let (commit_objects, blob_objects) = objects.split_at(entries.len());
    let mut prefetched_blobs: HashMap<String, Vec<u8>> = HashMap::with_capacity(version_oids.len());
    for (oid, bytes) in version_oids.into_iter().zip(blob_objects) {
        if let Some(bytes) = bytes {
            prefetched_blobs.insert(oid, bytes.clone());
        }
    }
    let mut good_state = TrustState::load(git, from)?;
    let mut good = from.to_owned();
    let mut refused: Option<(Refused, Option<String>)> = None;
    let mut steps = Vec::new();
    for (entry, raw_commit) in entries.into_iter().zip(commit_objects) {
        let parsed = match raw_commit {
            Some(bytes) => Commit::parse(bytes),
            None => Err(anyhow::anyhow!("missing commit object {}", entry.commit)),
        };
        let outcome = parsed.and_then(|signed| {
            let precomputed = (refused.is_none()
                && entry.first_parent.as_deref() == Some(good.as_str()))
            .then_some(entry.changes.as_slice());
            admit_cached(
                git,
                &good,
                &good_state,
                &entry.commit,
                entry.first_parent.as_deref(),
                &signed,
                refused.as_ref().map(|(r, p)| (r, p.as_deref())),
                precomputed,
                &prefetched_blobs,
            )
        });
        match outcome {
            Ok((signer, next_state)) => {
                steps.push(Step {
                    parent: good,
                    commit: entry.commit.clone(),
                    reach: signer.map_or(Reach::Everything, |signer| signer.reach),
                });
                good = entry.commit;
                good_state = next_state;
                refused = None;
            }
            Err(why) if refused.is_none() => {
                refused = Some((refused_at(git, &entry.commit, &why)?, entry.first_parent));
            }
            Err(_) => {}
        }
    }
    Ok(Checked {
        commit: good,
        refused: refused.map(|(r, _)| r),
        steps,
    })
}

pub fn follows(git: &Git, from: &str, to: &str) -> Result<()> {
    if from != to && !git.is_ancestor(from, to)? {
        bail!(
            "main doesn't follow {}, the last commit this machine checked: rebase it onto that \
             commit",
            short(from)
        );
    }
    Ok(())
}

fn refused_at(git: &Git, commit: &str, why: &anyhow::Error) -> Result<Refused> {
    let line = git.out(&["log", "-1", "--format=%an%x00%as%x00%s", commit])?;
    let [author, date, subject] = line.splitn(3, '\0').collect::<Vec<_>>()[..] else {
        bail!("git log printed {line}");
    };
    Ok(Refused {
        commit: commit.to_owned(),
        author: style::clean(author),
        date: style::clean(date),
        subject: style::clean(subject),
        why: format!("{why:#}"),
    })
}

#[allow(clippy::too_many_arguments)]
fn admit_cached(
    git: &Git,
    good: &str,
    good_state: &TrustState,
    commit: &str,
    first_parent: Option<&str>,
    signed: &Commit,
    refused: Option<(&Refused, Option<&str>)>,
    precomputed: Option<&[RawChange]>,
    prefetched_blobs: &HashMap<String, Vec<u8>>,
) -> Result<(Option<Signer>, TrustState)> {
    let Some((refused, refused_parent)) = refused else {
        if first_parent != Some(good) {
            bail!("it doesn't follow {} on main's line", short(good));
        }
        return approve_cached(
            git,
            good,
            good_state,
            commit,
            signed,
            precomputed,
            prefetched_blobs,
        );
    };
    if refused_parent != Some(good) {
        bail!(
            "it can't vouch for {}, which doesn't follow {} on main's line",
            short(&refused.commit),
            short(good)
        );
    }
    let (signer, next_state) = approve_cached(
        git,
        good,
        good_state,
        commit,
        signed,
        None,
        prefetched_blobs,
    )?;
    if let Some(signer) = &signer
        && signer.reach == Reach::Versions
    {
        bail!(
            "{} may change only versions, so it can't vouch for the commits before it",
            signer.name
        );
    }
    Ok((signer, next_state))
}

fn admit(git: &Git, good: &str, commit: &str, refused: Option<&Refused>) -> Result<Option<Signer>> {
    let Some(refused) = refused else {
        return verify(git, good, commit);
    };
    if git.rev(&format!("{}^1", refused.commit))?.as_deref() != Some(good) {
        bail!(
            "it can't vouch for {}, which doesn't follow {} on main's line",
            short(&refused.commit),
            short(good)
        );
    }
    let signer = approve(git, good, commit)?;
    if let Some(signer) = &signer
        && signer.reach == Reach::Versions
    {
        bail!(
            "{} may change only versions, so it can't vouch for the commits before it",
            signer.name
        );
    }
    Ok(signer)
}

pub fn verify(git: &Git, parent: &str, commit: &str) -> Result<Option<Signer>> {
    let first = git.out(&["rev-parse", &format!("{commit}^1")])?;
    if first != parent {
        bail!("it doesn't follow {} on main's line", short(parent));
    }
    approve(git, parent, commit)
}

fn approve(git: &Git, base: &str, commit: &str) -> Result<Option<Signer>> {
    let base_state = TrustState::load(git, base)?;
    let signed = git.commit(commit)?;
    let empty = HashMap::new();
    let (signer, _) = approve_cached(git, base, &base_state, commit, &signed, None, &empty)?;
    Ok(signer)
}

fn approve_cached(
    git: &Git,
    base: &str,
    before: &TrustState,
    commit: &str,
    signed: &Commit,
    precomputed: Option<&[RawChange]>,
    prefetched_blobs: &HashMap<String, Vec<u8>>,
) -> Result<(Option<Signer>, TrustState)> {
    let owned_raw;
    let raw: &[RawChange] = match precomputed {
        Some(raw) => raw,
        None => {
            owned_raw = git.raw_changes(base, commit)?;
            &owned_raw
        }
    };
    let machines_changed = raw.iter().any(|c| machines::named(&c.path).is_some());
    let manifest_changed = raw.iter().any(|c| c.path == Path::new(MANIFEST));
    let (after_machines, after_signers) = if machines_changed {
        let m = git.machines(commit)?;
        let s = m.signers()?;
        (m, s)
    } else {
        (before.machines.clone(), before.signers.clone())
    };
    let after_recovery = if manifest_changed {
        git.recovery(commit)?
    } else {
        before.recovery.clone()
    };
    sign::distinct(&after_signers, after_recovery.as_ref())?;
    let after_state = TrustState {
        machines: after_machines,
        signers: after_signers,
        recovery: after_recovery,
    };
    let trusted = before.trusted();
    if trusted.is_empty() {
        return Ok((None, after_state));
    }
    let Some(signer) = signed.signer(&trusted) else {
        bail!(match signed.signature {
            None => "nobody signed it",
            Some(_) => "a key the fleet doesn't list signed it",
        });
    };
    let changed: Vec<_> = raw.iter().map(|c| c.path.clone()).collect();
    sign::allowed(signer, &changed, &before.machines, &after_state.machines)?;
    if signer.reach == Reach::Versions {
        let mut missing_specs = Vec::new();
        for change in raw {
            let text = change.path.to_string_lossy();
            if change.old_mode == "000000" || change.new_mode == "000000" {
                bail!("{} can't add or remove {text}", signer.name);
            }
            if change.old_mode != PLAIN || change.new_mode != PLAIN {
                bail!(
                    "{} can change only a plain file's text, not {text}'s kind",
                    signer.name
                );
            }
            if !prefetched_blobs.contains_key(&change.old_oid) {
                missing_specs.push(change.old_oid.clone());
            }
            if !prefetched_blobs.contains_key(&change.new_oid) {
                missing_specs.push(change.new_oid.clone());
            }
        }
        let mut fetched_map: HashMap<String, Vec<u8>> = HashMap::new();
        if !missing_specs.is_empty() {
            let blobs = git.objects_batch(&missing_specs)?;
            for (oid, blob) in missing_specs.into_iter().zip(blobs) {
                if let Some(bytes) = blob {
                    fetched_map.insert(oid, bytes);
                }
            }
        }
        let get_blob = |oid: &str| prefetched_blobs.get(oid).or_else(|| fetched_map.get(oid));
        for change in raw {
            let text = change.path.to_string_lossy();
            let (Some(old), Some(new)) = (get_blob(&change.old_oid), get_blob(&change.new_oid))
            else {
                bail!("{} can't add or remove {text}", signer.name);
            };
            let old = std::str::from_utf8(old)?.trim_end();
            let new = std::str::from_utf8(new)?.trim_end();
            match release::is_system_toml(&change.path) {
                true => release::versions_only(old, new),
                false => services::versions_only(old, new),
            }
            .with_context(|| format!("{} can't sign this change to {text}", signer.name))?;
        }
    }
    Ok((Some(signer.clone()), after_state))
}

pub fn signed_commit(
    git: &Git,
    tree: &str,
    parent: &str,
    accepted: &str,
    who: &str,
    message: &str,
    key: &PrivateKey,
) -> Result<String> {
    let who = format!("{who} {} +0000", crate::util::time::now()?);
    let payload =
        format!("tree {tree}\nparent {parent}\nauthor {who}\ncommitter {who}\n\n{message}\n");
    let signature = sign::sign(key, payload.as_bytes())?;
    let object = payload.replacen(
        "\n\n",
        &format!("\ngpgsig {}\n\n", signature.trim_end().replace('\n', "\n ")),
        1,
    );
    let commit = git.with_input(&["hash-object", "-t", "commit", "-w", "--stdin"], &object)?;
    let before = check(git, accepted, parent)?;
    if let Err(why) = admit(git, &before.commit, &commit, before.refused.as_ref()) {
        bail!("the fleet's machines would refuse this commit, so nothing changed: {why:#}");
    }
    Ok(commit)
}

#[cfg(test)]
#[path = "../../tests/trust/verify.rs"]
pub mod tests;
