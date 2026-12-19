use super::{Applied, FILE_MODE, append_line};
use crate::{
    fleet::{
        Fleet, Member,
        homes::{self, Reader},
    },
    home::chezmoi::{self, ENCRYPTED, TEMPLATE},
    home::dconf,
    home::pref,
    home::snapshot::Snapshot,
    home::template,
    secrets::{AGE, Storage},
    sync::preview::Seen,
    system::user::User,
    trust,
    util::file,
    util::prompt::Prompt,
    util::style,
    util::walk,
};
use anyhow::{Context, Result, bail};
use std::{
    ffi::OsStr,
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

pub fn track(
    fleet: &Fleet,
    member: &Member,
    path: &Path,
    storage: Storage,
    prompt: &mut Prompt,
    seen: &Seen,
) -> Result<Applied> {
    let root = member.chezmoi_root(fleet);
    let snapshot = taken(member, path, seen)?;
    if !confirm_files(&snapshot.path(member.user(), path)?, prompt)? {
        return Ok(Applied::Declined);
    }
    let readers = [fleet.reader(member)];
    chezmoi_add(fleet, member, &root, &snapshot, path, storage, &readers).map(Applied::then)
}

pub fn share(
    fleet: &Fleet,
    member: &Member,
    others: &[String],
    path: &Path,
    storage: Storage,
    prompt: &mut Prompt,
    seen: &Seen,
) -> Result<Applied> {
    let snapshot = taken(member, path, seen)?;
    if !confirm_files(&snapshot.path(member.user(), path)?, prompt)? {
        return Ok(Applied::Declined);
    }
    let rel = file::plain_within(&member.user().home, path)
        .with_context(|| format!("{} isn't in {}'s home", path.display(), member.name))?;
    let content = snapshot.content(member.user(), path)?;
    let mut copies = vec![(member, path.to_path_buf(), snapshot)];
    for name in others {
        let other = fleet
            .members
            .iter()
            .find(|other| other.name == *name)
            .with_context(|| format!("{name} isn't a user of this machine"))?;
        let theirs = other.user().home.join(rel);
        let copy = Snapshot::take(other.user(), &[&theirs])?;
        if copy.content(other.user(), &theirs)? != content {
            bail!(
                "{name}'s ~/{} changed since it was shown: pass, then review it again",
                rel.display()
            );
        }
        copies.push((other, theirs, copy));
    }
    let readers: Vec<Reader> = copies.iter().map(|(home, ..)| fleet.reader(home)).collect();
    let mut owner_only = Vec::new();
    let mut sources = Vec::new();
    for (home, target, copy) in &copies {
        let root = home.chezmoi_root(fleet);
        owner_only.extend(chezmoi_add(
            fleet, home, &root, copy, target, storage, &readers,
        )?);
        sources.push(root.source_path(target)?);
    }
    homes::share(&fleet.dir, &member.home(), &sources)?;
    Ok(Applied::then(owner_only))
}

pub fn update(
    fleet: &Fleet,
    member: &Member,
    path: &Path,
    storage: Storage,
    prompt: &mut Prompt,
    seen: &Seen,
) -> Result<Applied> {
    let root = member.chezmoi_root(fleet);
    let source = root.source_path(path)?;
    let name = source
        .file_name()
        .context("the source has no name")?
        .to_string_lossy();
    let is_template = name.ends_with(TEMPLATE);
    if is_template && storage == Storage::Encrypted {
        bail!("{} is a template: encrypt it by hand", source.display());
    }
    let clear = !name.starts_with(ENCRYPTED);
    let link = fs::symlink_metadata(&source)?.is_symlink();
    if link && storage == Storage::Encrypted && clear {
        bail!(
            "{} is shared: encrypt it in {} by hand",
            source.display(),
            homes::target(&fleet.dir, &source)?.display()
        );
    }
    if link && !confirm_shared(fleet, member, &source, prompt)? {
        return Ok(Applied::Declined);
    }
    if link && !clear {
        trust::Readers::new(prompt).approve(fleet, &source)?;
    }
    let snapshot = taken(member, path, seen)?;
    if is_template {
        let file = match link {
            true => homes::target(&fleet.dir, &source)?,
            false => source.clone(),
        };
        let text =
            fs::read_to_string(&file).with_context(|| format!("reading {}", source.display()))?;
        let shown = source.strip_prefix(&fleet.dir).unwrap_or(&source);
        let edited = template::edit(&root, &snapshot, path, shown, &text)?;
        file::write(&file, edited.as_bytes(), FILE_MODE)?;
    } else if link {
        update_shared(fleet, &root, &snapshot, &source, path)?;
    } else if storage == Storage::Clear {
        let args = [OsStr::new("re-add"), path.as_os_str()];
        root.run(&own_list(fleet, member)?, &snapshot, &args)?;
    } else {
        let readers = [fleet.reader(member)];
        let owner_only = chezmoi_add(
            fleet,
            member,
            &root,
            &snapshot,
            path,
            Storage::Encrypted,
            &readers,
        )?;
        if clear {
            println!("  git history keeps the version in clear, so change it.");
        }
        return Ok(Applied::then(owner_only));
    }
    Ok(Applied::Added)
}

pub fn forget(fleet: &Fleet, member: &Member, path: &Path) -> Result<()> {
    let root = member.chezmoi_root(fleet);
    let empty = Snapshot::take(member.user(), &[])?;
    let args = [
        OsStr::new("forget"),
        OsStr::new("--force"),
        path.as_os_str(),
    ];
    root.run(&own_list(fleet, member)?, &empty, &args)
}

pub fn pref(
    fleet: &Fleet,
    member: &Member,
    user_js: &Path,
    key: &str,
    value: &str,
    prompt: &mut Prompt,
) -> Result<Applied> {
    let source = member.chezmoi_root(fleet).source_path(user_js)?;
    let file = match fs::symlink_metadata(&source)?.is_symlink() {
        true => {
            if !confirm_shared(fleet, member, &source, prompt)? {
                return Ok(Applied::Declined);
            }
            homes::target(&fleet.dir, &source)?
        }
        false => source,
    };
    set_pref(&file, key, value)?;
    Ok(Applied::Added)
}

pub fn set_dconf(member: &Member, entries: &dconf::Entries) -> Result<()> {
    let path = member.dconf_path();
    let text = file::read_if_any(&path)?.unwrap_or_default();
    let updated = dconf::set(&text, entries);
    file::write(&path, updated.as_bytes(), FILE_MODE)
}

pub fn remove_dconf(member: &Member, keys: &[String]) -> Result<()> {
    let path = member.dconf_path();
    let text = file::read_if_any(&path)?.unwrap_or_default();
    let updated = dconf::remove(&text, keys);
    if updated.is_empty() {
        if path.exists() {
            fs::remove_file(&path).with_context(|| format!("removing {}", path.display()))?;
        }
        return Ok(());
    }
    file::write(&path, updated.as_bytes(), FILE_MODE)
}

fn confirm_files(shown: &Path, prompt: &mut Prompt) -> Result<bool> {
    if !shown.is_dir() {
        return Ok(true);
    }
    let files = style::count(walk::files(shown)?.len(), "file");
    prompt.confirm(&format!("  That adds {files}. Go on"))
}

fn taken(member: &Member, path: &Path, seen: &Seen) -> Result<Snapshot> {
    let snapshot = Snapshot::take(member.user(), &[path])?;
    seen.check(path, snapshot.digest())?;
    Ok(snapshot)
}

fn files_in(shown: &Path) -> Result<Vec<(PathBuf, fs::Metadata)>> {
    let meta = fs::symlink_metadata(shown)?;
    if !meta.is_dir() {
        return Ok(vec![(shown.to_path_buf(), meta)]);
    }
    Ok(walk::files_with_metadata(shown)?
        .into_iter()
        .map(|(rel, meta)| (shown.join(rel), meta))
        .collect())
}

pub struct OwnerOnly {
    user: User,
    path: PathBuf,
}

impl OwnerOnly {
    pub fn run(&self) -> Result<()> {
        self.user.with_rights(|| keep_owner_only(&self.path))
    }
}

fn readable_by_others(shown: &Path) -> Result<Vec<(PathBuf, u32)>> {
    Ok(files_in(shown)?
        .into_iter()
        .filter(|(_, meta)| meta.is_file())
        .map(|(file, meta)| (file, meta.permissions().mode()))
        .filter(|(_, mode)| mode & 0o077 != 0)
        .collect())
}

fn keep_owner_only(shown: &Path) -> Result<()> {
    for (file, mode) in readable_by_others(shown)? {
        fs::set_permissions(&file, fs::Permissions::from_mode(mode & 0o700))?;
    }
    Ok(())
}

fn confirm_shared(
    fleet: &Fleet,
    member: &Member,
    source: &Path,
    prompt: &mut Prompt,
) -> Result<bool> {
    let shared = homes::target(&fleet.dir, source)?;
    let own = fleet.reader(member);
    let others: Vec<String> = homes::owners(&fleet.dir, source)?
        .into_iter()
        .filter(|reader| *reader != own)
        .map(|reader| reader.to_string())
        .collect();
    let shown = shared.strip_prefix(&fleet.dir).unwrap_or(&shared).display();
    println!(
        "  {shown} is shared: {}'s version reaches {} too.",
        member.name,
        others.join(" and ")
    );
    prompt.confirm("  Go on")
}

fn own_list(fleet: &Fleet, member: &Member) -> Result<Vec<String>> {
    trust::readers_list(fleet, &member.home())
}

fn update_shared(
    fleet: &Fleet,
    root: &chezmoi::Root,
    snapshot: &Snapshot,
    source: &Path,
    path: &Path,
) -> Result<()> {
    let shared = homes::target(&fleet.dir, source)?;
    let link = fs::read_link(source)?;
    let recipients = trust::readers_list(fleet, source)?;
    root.run(
        &recipients,
        snapshot,
        &[OsStr::new("re-add"), path.as_os_str()],
    )?;
    if !fs::symlink_metadata(source)?.is_file() {
        bail!(
            "chezmoi left {} as a link, as the file matches the fleet again",
            source.display()
        );
    }
    fs::rename(source, &shared)?;
    file::link(source, &link)
}

fn chezmoi_add(
    fleet: &Fleet,
    member: &Member,
    root: &chezmoi::Root,
    snapshot: &Snapshot,
    path: &Path,
    storage: Storage,
    readers: &[Reader],
) -> Result<Vec<OwnerOnly>> {
    let args = [OsStr::new("add"), path.as_os_str()];
    if storage == Storage::Clear {
        root.run_plain(snapshot, &args)?;
        return Ok(Vec::new());
    }
    if !member.open {
        bail!(
            "the fleet doesn't list {}'s key: `mothership trust` it first",
            member.name
        );
    }
    let user = member.user();
    let shown = snapshot.path(user, path)?;
    let open = !readable_by_others(&shown)?.is_empty();
    keep_owner_only(&shown)?;
    let args = [OsStr::new("add"), OsStr::new("--encrypt"), path.as_os_str()];
    root.run(&trust::keys_of(fleet, readers)?, snapshot, &args)?;
    Ok(match open {
        true => vec![OwnerOnly {
            user: user.clone(),
            path: path.to_path_buf(),
        }],
        false => Vec::new(),
    })
}

fn set_pref(source: &Path, key: &str, value: &str) -> Result<()> {
    let name = source.to_string_lossy();
    if name.ends_with(AGE) || name.ends_with(TEMPLATE) {
        bail!(
            "{} is encrypted or a template: set the pref in it by hand",
            source.display()
        );
    }
    let line = pref::line(key, value);
    let text = fs::read_to_string(source)?;
    let sets_it = |l: &str| pref::parse_line(l).is_some_and(|(k, _)| k == key);
    if !text.lines().any(sets_it) {
        return append_line(source, &line);
    }
    let out: Vec<&str> = text
        .lines()
        .map(|l| if sets_it(l) { line.as_str() } else { l })
        .collect();
    file::write(source, (out.join("\n") + "\n").as_bytes(), FILE_MODE)
}

#[cfg(test)]
#[path = "../../../tests/fleet/edit/home.rs"]
mod tests;
