use super::{ETC_DIR, Manifest, TYPES, USERS, credentials, type_dir, types, users};
use crate::{home::chezmoi, secrets, services, util::file, util::walk};
use anyhow::{Context, Result, bail};
use std::{
    collections::{BTreeMap, HashMap},
    fmt, fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

pub const HOME: &str = "home";
pub const SECRETS: &str = ".secrets";
pub const KEEP: &str = ".keep";
pub const SHARED: &str = "shared";

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Home {
    pub type_name: String,
    pub user: String,
}

impl Home {
    pub fn dir(&self, fleet_dir: &Path) -> PathBuf {
        type_dir(fleet_dir, &self.type_name)
            .join(USERS)
            .join(&self.user)
    }

    pub fn source(&self, fleet_dir: &Path) -> PathBuf {
        self.dir(fleet_dir).join(HOME)
    }
}

impl fmt::Display for Home {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}/{}", self.type_name, self.user)
    }
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Reader {
    Root(String),
    Home(Home),
    Machine(String),
}

impl Reader {
    pub fn dir(&self, fleet_dir: &Path) -> PathBuf {
        match self {
            Reader::Root(type_name) => type_dir(fleet_dir, type_name),
            Reader::Home(home) => home.dir(fleet_dir),
            Reader::Machine(_) => fleet_dir.join(credentials::DIR),
        }
    }
}

impl fmt::Display for Reader {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Reader::Root(type_name) => write!(f, "{type_name}/root"),
            Reader::Home(home) => home.fmt(f),
            Reader::Machine(name) => write!(f, "the probe on {name}"),
        }
    }
}

pub fn readers(fleet_dir: &Path) -> Result<Vec<Reader>> {
    let mut all: Vec<Reader> = Manifest::read(fleet_dir)?
        .probe_host()
        .map(|name| Reader::Machine(name.to_owned()))
        .into_iter()
        .collect();
    for type_name in types(fleet_dir)? {
        all.push(Reader::Root(type_name.clone()));
        for user in users(&type_dir(fleet_dir, &type_name))? {
            all.push(Reader::Home(Home {
                type_name: type_name.clone(),
                user,
            }));
        }
    }
    Ok(all)
}

const ROOT_PLACES: [&str; 2] = [ETC_DIR, services::SERVICES];

pub struct Shared {
    pub rel: PathBuf,
    pub readers: Vec<Reader>,
}

pub struct SharedIndex {
    shared_dir: Option<PathBuf>,
    by_target: HashMap<PathBuf, Vec<Reader>>,
}

impl SharedIndex {
    pub fn load(fleet_dir: &Path) -> Result<Self> {
        let shared_dir = file::if_found(fleet_dir.join(SHARED).canonicalize())?;
        let mut by_target: HashMap<PathBuf, Vec<Reader>> = HashMap::new();
        for link in links(fleet_dir)? {
            let file = target_with(fleet_dir, shared_dir.as_deref(), &link)?;
            by_target
                .entry(file)
                .or_default()
                .push(owner(fleet_dir, &link)?);
        }
        for readers in by_target.values_mut() {
            readers.sort();
            readers.dedup();
        }
        Ok(SharedIndex {
            shared_dir,
            by_target,
        })
    }

    pub fn owners(&self, fleet_dir: &Path, source: &Path) -> Result<Vec<Reader>> {
        if let Some(host) = credentials::host_of(fleet_dir, source) {
            return credentials::readers(fleet_dir, host);
        }
        let is_link = fs::symlink_metadata(source).is_ok_and(|meta| meta.is_symlink());
        if !is_link {
            return Ok(vec![owner(fleet_dir, source)?]);
        }
        let shared = target_with(fleet_dir, self.shared_dir.as_deref(), source)?;
        Ok(self.by_target.get(&shared).cloned().unwrap_or_default())
    }
}

pub fn check(fleet_dir: &Path) -> Result<()> {
    let shared_dir = file::if_found(fleet_dir.join(SHARED).canonicalize())?;
    for link in links(fleet_dir)? {
        let file = target_with(fleet_dir, shared_dir.as_deref(), &link)?;
        let secret = |path: &Path| path.to_string_lossy().ends_with(secrets::AGE);
        if matches!(owner(fleet_dir, &link)?, Reader::Root(_)) && !secret(&file) {
            bail!(
                "{} leads to a file in clear: root links only shared secrets",
                link.strip_prefix(fleet_dir).unwrap_or(&link).display()
            );
        }
    }
    for home in all(fleet_dir)? {
        let source = home.source(fleet_dir);
        for rel in walk::files(&source)? {
            check_private(fleet_dir, &source, &rel)?;
        }
    }
    Ok(())
}

fn check_private(fleet_dir: &Path, source: &Path, rel: &Path) -> Result<()> {
    if rel.starts_with(SECRETS) {
        return Ok(());
    }
    let target = chezmoi::target_of(rel);
    if target.private {
        return Ok(());
    }
    let path = source.join(rel);
    let what = if target.encrypted {
        "is a secret"
    } else if path.to_string_lossy().ends_with(chezmoi::TEMPLATE)
        && String::from_utf8_lossy(&fs::read(&path)?).contains(&format!("{SECRETS}/"))
    {
        "reads a secret"
    } else {
        return Ok(());
    };
    bail!(
        "{} {what}, so only its owner may read it: add `private_` to its name",
        path.strip_prefix(fleet_dir).unwrap_or(&path).display()
    )
}

pub fn owners(fleet_dir: &Path, source: &Path) -> Result<Vec<Reader>> {
    if let Some(host) = credentials::host_of(fleet_dir, source) {
        return credentials::readers(fleet_dir, host);
    }
    let is_link = fs::symlink_metadata(source).is_ok_and(|meta| meta.is_symlink());
    if !is_link {
        return Ok(vec![owner(fleet_dir, source)?]);
    }
    let shared_dir = file::if_found(fleet_dir.join(SHARED).canonicalize())?;
    let shared = target_with(fleet_dir, shared_dir.as_deref(), source)?;
    let mut homes = Vec::new();
    for link in links(fleet_dir)? {
        if target_with(fleet_dir, shared_dir.as_deref(), &link)? == shared {
            homes.push(owner(fleet_dir, &link)?);
        }
    }
    homes.sort();
    homes.dedup();
    Ok(homes)
}

pub fn shared(fleet_dir: &Path) -> Result<Vec<Shared>> {
    let dir = fleet_dir.join(SHARED);
    let files = walk::files(&dir)?;
    if files.is_empty() {
        return Ok(Vec::new());
    }
    let canonical = dir.canonicalize()?;
    let mut found: BTreeMap<PathBuf, Vec<Reader>> =
        files.into_iter().map(|rel| (rel, Vec::new())).collect();
    for link in links(fleet_dir)? {
        let rel = target_with(fleet_dir, Some(&canonical), &link)?
            .strip_prefix(&canonical)?
            .to_path_buf();
        if let Some(readers) = found.get_mut(&rel) {
            readers.push(owner(fleet_dir, &link)?);
        }
    }
    Ok(found
        .into_iter()
        .map(|(rel, mut readers)| {
            readers.sort();
            readers.dedup();
            Shared { rel, readers }
        })
        .collect())
}

pub fn share(fleet_dir: &Path, home: &Path, sources: &[PathBuf]) -> Result<()> {
    let first = sources.first().context("nothing to share")?;
    let rel = first.strip_prefix(home)?;
    let base = first.parent().context("no parent folder")?;
    let shared_base = fleet_dir
        .join(SHARED)
        .join(rel.parent().context("no parent folder")?);
    let files = match fs::symlink_metadata(first)?.is_dir() {
        true => walk::files(first)?
            .into_iter()
            .map(|file| first.join(file))
            .collect(),
        false => vec![first.clone()],
    };
    for file in files {
        let inside = file.strip_prefix(base)?;
        let shared = shared_base.join(inside);
        if fs::symlink_metadata(&shared).is_ok() {
            bail!(
                "{} is there already",
                shared.strip_prefix(fleet_dir).unwrap_or(&shared).display()
            );
        }
        fs::create_dir_all(shared.parent().context("no parent folder")?)?;
        fs::rename(&file, &shared)?;
        let rel = shared.strip_prefix(fleet_dir)?;
        for source in sources {
            let copy = source.parent().context("no parent folder")?.join(inside);
            link(fleet_dir, &copy, rel)?;
        }
    }
    Ok(())
}

pub fn link(fleet_dir: &Path, path: &Path, rel: &Path) -> Result<()> {
    let depth = path
        .parent()
        .and_then(|dir| dir.strip_prefix(fleet_dir).ok());
    let mut target: PathBuf = depth
        .into_iter()
        .flat_map(Path::iter)
        .map(|_| "..")
        .collect();
    target.push(rel);
    file::remove_if_found(path)?;
    fs::create_dir_all(path.parent().context("a link without a folder")?)?;
    std::os::unix::fs::symlink(&target, path).with_context(|| format!("linking {}", path.display()))
}

pub fn shown(rel: &Path) -> String {
    if rel.starts_with(SECRETS) {
        return rel.display().to_string();
    }
    format!("~/{}", chezmoi::target_of(rel).path.display())
}

pub fn target(fleet_dir: &Path, link: &Path) -> Result<PathBuf> {
    let shared = file::if_found(fleet_dir.join(SHARED).canonicalize())?;
    target_with(fleet_dir, shared.as_deref(), link)
}

fn target_with(fleet_dir: &Path, shared: Option<&Path>, link: &Path) -> Result<PathBuf> {
    let shown = link.strip_prefix(fleet_dir).unwrap_or(link).display();
    let shared = shared.with_context(|| {
        format!("{shown} is a link, and the fleet has no {SHARED}/ folder for it to lead to")
    })?;
    let file = match link.canonicalize() {
        Err(e) if e.kind() == ErrorKind::NotFound => bail!("{shown} leads nowhere"),
        file => file.with_context(|| format!("following {shown}"))?,
    };
    if !file.starts_with(shared) {
        bail!("{shown} leads out of {SHARED}/");
    }
    if file.is_dir() {
        bail!("{shown} leads to a folder, which chezmoi doesn't follow: link each file in it");
    }
    Ok(file)
}

fn all(fleet_dir: &Path) -> Result<Vec<Home>> {
    Ok(readers(fleet_dir)?
        .into_iter()
        .filter_map(|reader| match reader {
            Reader::Home(home) => Some(home),
            Reader::Root(_) | Reader::Machine(_) => None,
        })
        .collect())
}

fn links(fleet_dir: &Path) -> Result<Vec<PathBuf>> {
    let mut links = Vec::new();
    for home in all(fleet_dir)? {
        links.extend(links_in(&home.source(fleet_dir), |_| true)?);
    }
    for type_name in types(fleet_dir)? {
        for place in ROOT_PLACES {
            let dir = type_dir(fleet_dir, &type_name).join(place);
            links.extend(links_in(&dir, |path| {
                path.to_string_lossy().ends_with(secrets::AGE)
            })?);
        }
    }
    Ok(links)
}

fn links_in(dir: &Path, wanted: impl Fn(&Path) -> bool) -> Result<Vec<PathBuf>> {
    let mut links = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let Some(entries) = file::if_found(fs::read_dir(&current))
            .with_context(|| format!("reading {}", current.display()))?
        else {
            continue;
        };
        for entry in entries {
            let entry = entry?;
            let ft = entry.file_type()?;
            let path = entry.path();
            if ft.is_dir() {
                stack.push(path);
            } else if ft.is_symlink() && wanted(&path) {
                links.push(path);
            }
        }
    }
    links.sort();
    Ok(links)
}

pub fn owner(fleet_dir: &Path, source: &Path) -> Result<Reader> {
    let parts: Vec<&str> = source
        .strip_prefix(fleet_dir.join(TYPES))
        .ok()
        .into_iter()
        .flat_map(Path::iter)
        .take(4)
        .map(|part| part.to_str())
        .collect::<Option<_>>()
        .unwrap_or_default();
    match parts[..] {
        [type_name, USERS, user, HOME] => Ok(Reader::Home(Home {
            type_name: type_name.to_owned(),
            user: user.to_owned(),
        })),
        [type_name, place, ..] if ROOT_PLACES.contains(&place) => {
            Ok(Reader::Root(type_name.to_owned()))
        }
        _ => bail!("{} isn't in a home or root's folders", source.display()),
    }
}

#[cfg(test)]
#[path = "../../tests/fleet/homes.rs"]
mod tests;
