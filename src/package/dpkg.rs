use super::{Archive, Backup, Distro, Origin, Package};
use crate::{util::file, util::parallel, util::walk};
use anyhow::{Context, Result, bail};
use std::{
    borrow::Cow,
    collections::{BTreeSet, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const STATUS: &str = "/var/lib/dpkg/status";
const INFO: &str = "/var/lib/dpkg/info";
const DIVERSIONS: &str = "/var/lib/dpkg/diversions";
pub(super) const EXTENDED_STATES: &str = "/var/lib/apt/extended_states";
const CACHE: &str = "/var/cache/apt/archives";
const UCF_REGISTRY: &str = "/var/lib/ucf/registry";
const UCF_HASHES: &str = "/var/lib/ucf/hashfile";
const ALTERNATIVES: &str = "/var/lib/dpkg/alternatives";
const NO_HASH_YET: &str = "newconffile";
const RETIRED: [&str; 2] = ["obsolete", "remove-on-upgrade"];
const REQUIRED_PRIORITIES: [&str; 2] = ["required", "important"];
const GROUP_TOOLS: [(&str, &[&str]); 2] = [
    ("addgroup", &["--gid", "--conf"]),
    (
        "groupadd",
        &[
            "-g",
            "--gid",
            "-K",
            "--key",
            "-p",
            "--password",
            "-R",
            "--root",
            "-P",
            "--prefix",
        ],
    ),
];

pub fn load() -> Result<Vec<Package>> {
    load_with(true)
}

pub fn load_meta() -> Result<Vec<Package>> {
    load_with(false)
}

fn load_with(with_files: bool) -> Result<Vec<Package>> {
    let status = fs::read_to_string(STATUS).with_context(|| format!("reading {STATUS}"))?;
    let auto = file::read_if_any(Path::new(EXTENDED_STATES))?
        .map(|text| auto_installed(&text))
        .transpose()?
        .unwrap_or_default();
    let diversions = file::read_if_any(Path::new(DIVERSIONS))?
        .map(|text| Diversions::parse(&text))
        .transpose()
        .with_context(|| format!("reading {DIVERSIONS}"))?
        .unwrap_or_default();
    let info_files = match with_files {
        true => info_entries()?,
        false => HashSet::new(),
    };
    let mut installed: Vec<(String, Stanza<'_>)> = Vec::new();
    for stanza in stanzas(&status).with_context(|| format!("reading {STATUS}"))? {
        if stanza.field("Status").split_whitespace().nth(2) == Some("installed") {
            let name = stanza.field("Package").to_owned();
            installed.push((name, stanza));
        }
    }
    installed.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    let seed = Resolve::seeded()?;
    let mut packages = parallel::map_with(
        &installed,
        || seed.clone(),
        |resolve, (name, stanza)| {
            package(
                stanza,
                &auto,
                &diversions,
                with_files.then_some(&info_files),
                resolve,
            )
            .with_context(|| format!("reading {name}'s entry in {STATUS}"))
        },
    )?;
    if with_files {
        claim_written(&mut packages)?;
    }
    Ok(packages)
}

fn info_entries() -> Result<HashSet<String>> {
    let mut names = HashSet::new();
    for entry in fs::read_dir(INFO).with_context(|| format!("reading {INFO}"))? {
        if let Some(name) = entry?.file_name().to_str()
            && (name.ends_with(".list") || name.ends_with(".postinst"))
        {
            names.insert(name.to_owned());
        }
    }
    Ok(names)
}

fn claim_written(packages: &mut [Package]) -> Result<()> {
    if let (Some(registry), Some(hashes)) = (
        file::read_if_any(Path::new(UCF_REGISTRY))?,
        file::read_if_any(Path::new(UCF_HASHES))?,
    ) {
        for (name, backup) in ucf(&registry, &hashes).context("reading ucf's records")? {
            if let Ok(i) = packages.binary_search_by(|p| p.name.as_str().cmp(name.as_str())) {
                let package = &mut packages[i];
                package
                    .files
                    .push(backup.path.to_string_lossy().into_owned());
                package.backups.push(backup);
            }
        }
    }
    let mut resolve = Resolve::default();
    let mut claims = Vec::new();
    for path in walk::children(Path::new(ALTERNATIVES))? {
        let text =
            fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
        let Some(names) = picked_by_dpkg(&text) else {
            continue;
        };
        let Some(name) = path.file_name() else {
            continue;
        };
        let master = Path::new("/etc/alternatives").join(name);
        let Some(target) = file::if_found(fs::read_link(&master))
            .with_context(|| format!("reading {}", master.display()))?
        else {
            continue;
        };
        let target = resolve.listed(&target)?;
        let links = std::iter::once(master)
            .chain(names.iter().map(|n| Path::new("/etc/alternatives").join(n)));
        claims.extend(links.map(|link| (target.clone(), link)));
    }
    for dir in walk::children(Path::new(file::ETC))? {
        let is_rc = dir
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("rc") && n.ends_with(".d"));
        if !is_rc {
            continue;
        }
        for link in walk::children(&dir)? {
            if link.is_symlink() {
                let target = fs::read_link(&link)?;
                claims.push((resolve.listed(&dir.join(target))?, link));
            }
        }
    }
    if claims.is_empty() {
        return Ok(());
    }
    let mut wanted: HashMap<String, Vec<String>> = HashMap::new();
    for (target, link) in claims {
        wanted
            .entry(target)
            .or_default()
            .push(link.to_string_lossy().into_owned());
    }
    let mut additions: Vec<(usize, Vec<String>)> = Vec::new();
    for (i, package) in packages.iter().enumerate() {
        let mut links = Vec::new();
        for file in &package.files {
            if let Some(found) = wanted.get(file) {
                links.extend(found.iter().cloned());
            }
        }
        if !links.is_empty() {
            additions.push((i, links));
        }
    }
    for (i, links) in additions {
        packages[i].files.extend(links);
    }
    Ok(())
}

fn ucf(registry: &str, hashes: &str) -> Result<Vec<(String, Backup)>> {
    let md5s: HashMap<&str, &str> = hashes
        .lines()
        .map(|line| {
            let (md5, path) = line
                .split_once(' ')
                .with_context(|| format!("{UCF_HASHES} has a line without a path: {line}"))?;
            Ok((path.trim_start(), md5))
        })
        .collect::<Result<_>>()?;
    let mut found = Vec::new();
    for line in registry.lines() {
        let (name, path) = line
            .split_once('\t')
            .with_context(|| format!("{UCF_REGISTRY} has a line without a path: {line}"))?;
        let path = path.trim();
        if let Some(md5) = md5s.get(path) {
            found.push((
                name.trim().to_owned(),
                Backup {
                    path: PathBuf::from(path),
                    md5: (*md5).to_owned(),
                    origin: Origin::Script,
                },
            ));
        }
    }
    Ok(found)
}

fn picked_by_dpkg(state: &str) -> Option<Vec<&str>> {
    let mut lines = state.lines();
    if lines.next()? != "auto" {
        return None;
    }
    lines.next()?;
    Some(
        lines
            .take_while(|line| !line.is_empty())
            .step_by(2)
            .collect(),
    )
}

#[derive(Default)]
struct Diversions(HashMap<String, Diversion>);

struct Diversion {
    to: String,
    by: Option<String>,
}

impl Diversions {
    fn parse(text: &str) -> Result<Self> {
        let lines: Vec<&str> = text.lines().collect();
        let (groups, rest) = lines.as_chunks::<3>();
        if !rest.is_empty() {
            bail!("its lines don't come in threes");
        }
        Ok(Diversions(
            groups
                .iter()
                .map(|[from, to, by]| {
                    let diversion = Diversion {
                        to: (*to).to_owned(),
                        by: (*by != ":").then(|| (*by).to_owned()),
                    };
                    ((*from).to_owned(), diversion)
                })
                .collect(),
        ))
    }

    fn of<'a>(&'a self, path: &'a str, package: &str) -> &'a str {
        match self.0.get(path) {
            Some(diversion) if diversion.by.as_deref() != Some(package) => &diversion.to,
            _ => path,
        }
    }
}

fn package(
    stanza: &Stanza,
    auto: &BTreeSet<(String, String)>,
    diversions: &Diversions,
    info_files: Option<&HashSet<String>>,
    resolve: &mut Resolve,
) -> Result<Package> {
    let name = stanza.required("Package")?.to_owned();
    let arch = stanza.required("Architecture")?;
    let version = stanza.required("Version")?;
    let depends = ["Pre-Depends", "Depends", "Recommends"]
        .iter()
        .flat_map(|field| names(stanza.field(field)))
        .collect();
    let mut backups = Vec::new();
    for line in stanza.field("Conffiles").lines().filter(|l| !l.is_empty()) {
        if let Some((path, md5)) = conffile(line)? {
            backups.push(Backup {
                path: PathBuf::from(diversions.of(path, &name)),
                md5: md5.to_owned(),
                origin: Origin::Archive,
            });
        }
    }
    let archive = format!("{name}_{}_{arch}.deb", version.replace(':', "%3a"));
    let (files, groups) = match info_files {
        Some(info_files) => (
            files(&name, arch, diversions, info_files, resolve)?,
            created_groups(&name, arch, info_files)?,
        ),
        None => (Vec::new(), Vec::new()),
    };
    Ok(Package {
        description: stanza
            .field("Description")
            .lines()
            .next()
            .unwrap_or_default()
            .to_owned(),
        explicit: !is_auto(auto, &name, arch),
        required: REQUIRED_PRIORITIES.contains(&stanza.field("Priority"))
            || stanza.field("Essential") == "yes",
        files,
        backups,
        depends,
        provides: names(stanza.field("Provides")),
        groups,
        archive: Archive {
            path: Path::new(CACHE).join(archive),
            distro: Distro::Debian,
        },
        name,
    })
}

fn conffile(line: &str) -> Result<Option<(&str, &str)>> {
    let (rest, last) = split_conffile(line, line)?;
    let (path, md5, retired) = if RETIRED.contains(&last) {
        let (path, md5) = split_conffile(rest, line)?;
        (path, md5, true)
    } else {
        (rest, last, false)
    };
    Ok((!retired && md5 != NO_HASH_YET).then_some((path, md5)))
}

fn split_conffile<'a>(text: &'a str, line: &str) -> Result<(&'a str, &'a str)> {
    text.rsplit_once(' ')
        .filter(|(path, _)| path.starts_with('/'))
        .with_context(|| format!("a Conffiles line is malformed: {line}"))
}

fn info(name: &str, arch: &str, extension: &str, entries: &HashSet<String>) -> Option<PathBuf> {
    [
        format!("{name}:{arch}.{extension}"),
        format!("{name}.{extension}"),
    ]
    .into_iter()
    .find(|file| entries.contains(file))
    .map(|file| Path::new(INFO).join(file))
}

fn created_groups(name: &str, arch: &str, entries: &HashSet<String>) -> Result<Vec<String>> {
    let Some(script) = info(name, arch, "postinst", entries) else {
        return Ok(Vec::new());
    };
    let text =
        fs::read_to_string(&script).with_context(|| format!("reading {}", script.display()))?;
    if !text.contains("addgroup") && !text.contains("groupadd") {
        return Ok(Vec::new());
    }
    Ok(script_groups(&text))
}

fn script_groups(script: &str) -> Vec<String> {
    script
        .lines()
        .filter_map(|line| line.split(" #").next())
        .filter(|line| !line.trim_start().starts_with('#'))
        .flat_map(|line| line.split(['|', '&', ';']))
        .filter_map(|command| {
            let mut words = command
                .split_whitespace()
                .take_while(|word| !word.contains(['<', '>']));
            let valued = words.find_map(|word| {
                let tool = word.rsplit('/').next()?;
                GROUP_TOOLS
                    .iter()
                    .find(|(name, _)| *name == tool)
                    .map(|(_, valued)| valued)
            })?;
            let mut names = Vec::new();
            let mut value_next = false;
            for word in words {
                if std::mem::take(&mut value_next) {
                    continue;
                }
                if word.starts_with('-') {
                    value_next = valued.contains(&word);
                } else {
                    names.push(word.trim_matches(['"', '\'']));
                }
            }
            match names[..] {
                [name] if is_written_out(name) => Some(name.to_owned()),
                _ => None,
            }
        })
        .collect()
}

fn is_written_out(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

fn files(
    name: &str,
    arch: &str,
    diversions: &Diversions,
    entries: &HashSet<String>,
    resolve: &mut Resolve,
) -> Result<Vec<String>> {
    let list = info(name, arch, "list", entries)
        .with_context(|| format!("{INFO} has no file list for {name}"))?;
    let text = fs::read_to_string(&list).with_context(|| format!("reading {}", list.display()))?;
    text.lines()
        .filter(|line| *line != "/.")
        .map(|line| resolve.listed(Path::new(diversions.of(line, name))))
        .collect()
}

#[derive(Default, Clone)]
struct Resolve {
    dirs: HashMap<String, String>,
    last_raw: String,
    last_resolved: String,
}

impl Resolve {
    fn seeded() -> Result<Self> {
        let mut resolve = Resolve::default();
        resolve.dirs.insert("/".to_owned(), "/".to_owned());
        if let Some(entries) = file::if_found(fs::read_dir("/"))? {
            for entry in entries.flatten() {
                let path = entry.path();
                if let Some(key) = path.to_str()
                    && let Ok(canon) = fs::canonicalize(&path)
                    && let Some(val) = canon.to_str()
                {
                    resolve.dirs.insert(key.to_owned(), val.to_owned());
                }
            }
        }
        Ok(resolve)
    }

    fn listed(&mut self, path: &Path) -> Result<String> {
        let raw = path.to_string_lossy();
        let resolved = match raw.rsplit_once('/') {
            Some(("", _)) | None => raw.into_owned(),
            Some((dir, name)) => {
                let base = if dir == self.last_raw {
                    self.last_resolved.as_str()
                } else {
                    let resolved_dir = self.dir_str(dir)?.to_owned();
                    self.last_raw.clear();
                    self.last_raw.push_str(dir);
                    self.last_resolved = resolved_dir;
                    self.last_resolved.as_str()
                };
                let mut out = String::with_capacity(base.len() + 1 + name.len());
                out.push_str(base);
                if !base.ends_with('/') {
                    out.push('/');
                }
                out.push_str(name);
                out
            }
        };
        let is_dir = resolved.starts_with("/etc/")
            && file::if_found(fs::symlink_metadata(path))
                .with_context(|| format!("reading {}", path.display()))?
                .is_some_and(|meta| meta.is_dir());
        Ok(if is_dir {
            let mut out = resolved;
            out.push('/');
            out
        } else {
            resolved
        })
    }

    fn dir_str(&mut self, dir: &str) -> Result<&str> {
        if !self.dirs.contains_key(dir) {
            let resolved = self.resolve_dir(dir)?;
            self.dirs.insert(dir.to_owned(), resolved);
        }
        Ok(self.dirs[dir].as_str())
    }

    fn resolve_dir(&mut self, dir: &str) -> Result<String> {
        if dir.is_empty() || dir == "/" {
            return Ok("/".to_owned());
        }
        if let Some((parent, name)) = dir.rsplit_once('/')
            && !name.is_empty()
            && name != "."
            && name != ".."
        {
            let parent_key = if parent.is_empty() { "/" } else { parent };
            let resolved_parent = self.dir_str(parent_key)?.to_owned();
            let mut candidate = String::with_capacity(resolved_parent.len() + 1 + name.len());
            candidate.push_str(&resolved_parent);
            if !resolved_parent.ends_with('/') {
                candidate.push('/');
            }
            candidate.push_str(name);
            if let Some(meta) = file::if_found(fs::symlink_metadata(&candidate))
                .with_context(|| format!("reading {candidate}"))?
                && meta.is_dir()
            {
                return Ok(candidate);
            }
        }
        let path = Path::new(dir);
        Ok(file::if_found(fs::canonicalize(path))
            .with_context(|| format!("reading {dir}"))?
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| dir.to_owned()))
    }
}

struct Stanza<'a> {
    fields: Vec<(&'a str, Cow<'a, str>)>,
}

impl Stanza<'_> {
    fn field(&self, name: &str) -> &str {
        self.fields
            .iter()
            .find(|(field, _)| *field == name)
            .map_or("", |(_, value)| value.as_ref())
    }

    fn required(&self, name: &str) -> Result<&str> {
        let value = self.field(name);
        if value.is_empty() {
            bail!("an entry has no {name}");
        }
        Ok(value)
    }
}

fn stanzas(text: &str) -> Result<Vec<Stanza<'_>>> {
    let mut found = Vec::new();
    for block in text.split("\n\n").filter(|s| !s.trim().is_empty()) {
        let mut fields: Vec<(&str, Cow<'_, str>)> = Vec::new();
        for line in block.lines() {
            match (line.strip_prefix(' '), fields.last_mut()) {
                (Some(more), Some((_, value))) => {
                    let owned = value.to_mut();
                    owned.push('\n');
                    owned.push_str(more);
                }
                _ => {
                    let (name, value) = line.split_once(':').with_context(|| {
                        format!("a line is neither a field nor more of one: {line}")
                    })?;
                    fields.push((name, Cow::Borrowed(value.trim())));
                }
            }
        }
        found.push(Stanza { fields });
    }
    Ok(found)
}

fn names(field: &str) -> Vec<String> {
    field
        .split([',', '|'])
        .filter_map(|dep| {
            let name = dep.split_whitespace().next()?;
            let name = name.split(['(', ':']).next()?;
            (!name.is_empty()).then(|| name.to_owned())
        })
        .collect()
}

fn auto_installed(text: &str) -> Result<BTreeSet<(String, String)>> {
    Ok(stanzas(text)
        .with_context(|| format!("reading {EXTENDED_STATES}"))?
        .iter()
        .filter(|s| s.field("Auto-Installed") == "1")
        .map(|s| {
            (
                s.field("Package").to_owned(),
                s.field("Architecture").to_owned(),
            )
        })
        .collect())
}

fn is_auto(auto: &BTreeSet<(String, String)>, name: &str, arch: &str) -> bool {
    let start = (name.to_owned(), String::new());
    auto.range(start..)
        .take_while(|(n, _)| n == name)
        .any(|(_, a)| a == arch || arch == "all")
}

pub fn shipped(archive: &Path, member: &Path) -> Result<Vec<u8>> {
    let mut deb = Command::new("dpkg-deb")
        .arg("--fsys-tarfile")
        .arg(archive)
        .stdout(Stdio::piped())
        .spawn()
        .context("running dpkg-deb")?;
    let tar = Command::new("tar")
        .arg("-xOf")
        .arg("-")
        .arg(Path::new(".").join(member))
        .stdin(deb.stdout.take().expect("piped above"))
        .output()
        .context("running tar")?;
    if !deb.wait()?.success() {
        bail!("dpkg-deb --fsys-tarfile {} failed", archive.display());
    }
    if !tar.status.success() {
        bail!(
            "tar couldn't find {} in {}: {}",
            member.display(),
            archive.display(),
            String::from_utf8_lossy(&tar.stderr).trim()
        );
    }
    Ok(tar.stdout)
}

#[cfg(test)]
#[path = "../../tests/package/dpkg.rs"]
mod tests;
