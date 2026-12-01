mod plan;
mod rebuild;
mod releases;
pub mod state;
pub mod unit;

use crate::{
    fleet::{
        git::{GIT_DIR, Git, short},
        sync::CHECKED,
    },
    services::{self, recipe, registry::Client},
    trust::github,
    trust::sign,
    trust::verify,
    util::file,
    util::http::{self, Curl, Http, Request},
    util::log::{self, Level},
};
use anyhow::{Context, Result, bail};
use plan::{Update, Watched};
use services::Pin;
use state::State;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

const TIP: &str = "refs/probe/main";

struct Setting {
    credentials: PathBuf,
    state: PathBuf,
    fleet: String,
    host: String,
}

fn setting() -> Result<Setting> {
    let var = |name: &str| {
        std::env::var(name)
            .with_context(|| format!("{name} is unset: the probe runs from its systemd unit"))
    };
    Ok(Setting {
        credentials: PathBuf::from(var("CREDENTIALS_DIRECTORY")?),
        state: PathBuf::from(var("STATE_DIRECTORY")?),
        fleet: var(unit::FLEET_VAR)?,
        host: var(unit::HOST_VAR)?,
    })
}

pub fn run() -> Result<()> {
    let setting = setting()?;
    let path = setting.state.join(state::FILE);
    let mut state = State::load(&path)?;
    let result = round(&setting, &mut state);
    state.problem = result.as_ref().err().map(|e| format!("{e:#}"));
    state.save(&path)?;
    result
}

fn round(setting: &Setting, state: &mut State) -> Result<()> {
    let dir = setting.state.join("fleet.git");
    let ssh = format!(
        "ssh -i {} -o IdentitiesOnly=yes -o BatchMode=yes -o StrictHostKeyChecking=yes -o UserKnownHostsFile={}",
        setting.credentials.join(unit::SSH).display(),
        known_hosts(setting)?.display()
    );
    let git = Git::at(&dir).with_env("GIT_SSH_COMMAND", ssh);
    if !dir.exists() {
        git.out(&["init", "--quiet", "--bare"])?;
        git.out(&["config", "fetch.fsckObjects", "true"])?;
    }
    git.out(&[
        "fetch",
        "--quiet",
        "--no-tags",
        &setting.fleet,
        &format!("+refs/heads/main:{TIP}"),
    ])?;
    let tip = git.rev(TIP)?.context("the fleet has no main")?;
    let anchor = root_checked()?;
    let checked = verify::check(&git, &anchor, &tip)?;
    if let Some(refused) = checked.refused {
        bail!(
            "machines refuse {} \"{}\" on the fleet's main, so the probe waits: {}",
            short(&refused.commit),
            refused.subject,
            refused.why
        );
    }
    let watched = watched(&git, &tip)?;
    let credential = |name: &str| file::read(&setting.credentials.join(name));
    let registry = Client::new(Box::new(Curl), credential(unit::LOGINS)?.as_deref())?;
    let now = now()?;
    let round = plan::Round::at(state, now);
    let verify = |item: &Watched, pin: &Pin| match recipe::built_from(
        &git,
        &tip,
        &registry,
        &item.service,
        &item.image,
        pin,
    )? {
        Some(why) => bail!("{why}"),
        None => Ok(()),
    };
    let fleet_repo = github::repo(&setting.fleet);
    let owner = fleet_repo
        .as_deref()
        .and_then(|repo| repo.split_once('/'))
        .map(|(owner, _)| owner);
    let watched_releases = releases::watched(&git, &tip, owner)?;
    let keys: Vec<String> = watched
        .iter()
        .map(Watched::key)
        .chain(watched_releases.iter().map(releases::Watched::key))
        .collect();
    let noticed = state.notices.clone();
    plan::keep_notices(state, &keys);
    let found = plan::plan(&watched, &registry, state, now, round, &verify);
    let released = releases::plan(&watched_releases, &http::get, state, now, round);
    report_majors(&noticed, &state.notices);
    let mut failures = found.failures;
    failures.extend(released.failures);
    if round == plan::Round::Everything
        && let Some(token) = credential(unit::GITHUB_TOKEN)?
    {
        let github = rebuild::GitHub {
            http: &Curl,
            token: String::from_utf8(token)?.trim().to_owned(),
        };
        let done = rebuild::ask(&github, &registry, &watched, fleet_repo.as_deref(), state);
        for asked in done.asked {
            log::info(&format!(
                "Asked to rebuild {asked}, since a base image changed"
            ));
        }
        failures.extend(done.failures);
    }
    let failed = || match failures.is_empty() {
        true => Ok(()),
        false => Err(anyhow::anyhow!(
            "the probe couldn't follow {}",
            failures.join("\n")
        )),
    };
    if found.updates.is_empty() && released.updates.is_empty() {
        log::info("Every image and release is up to date.");
        return failed();
    }
    let signing = setting.credentials.join(unit::SIGNING);
    let bytes = credential(unit::SIGNING)?.context("the probe has no signing key")?;
    let key = sign::parse_key(&bytes, &signing)?;
    let commit = commit(
        &git,
        &dir,
        &tip,
        &anchor,
        (&found.updates, &released.updates),
        &setting.host,
        &key,
    )?;
    git.out(&[
        "push",
        "--quiet",
        &setting.fleet,
        &format!("{commit}:refs/heads/main"),
    ])?;
    log::info(&format!("Pushed {}", short(&commit)));
    report_updates(&found.updates, &released.updates, &commit);
    failed()
}

fn report_majors(before: &BTreeMap<String, String>, after: &BTreeMap<String, String>) {
    for (key, notice) in after {
        if before.get(key) != Some(notice) {
            log::topic(Level::Warn, &format!("probe/majors/{key}"), notice);
        }
    }
    for key in before.keys().filter(|key| !after.contains_key(*key)) {
        log::topic(
            Level::Info,
            &format!("probe/majors/{key}"),
            &format!("{key} has no newer major to move to by hand"),
        );
    }
}

fn report_updates(updates: &[Update], released: &[releases::Update], commit: &str) {
    let moves = updates
        .iter()
        .map(|u| {
            (
                plan::key(&u.service, &u.name),
                &u.from.version,
                &u.to.version,
            )
        })
        .chain(
            released
                .iter()
                .map(|u| (releases::key(&u.type_name, &u.name), &u.from, &u.to)),
        );
    for (key, from, to) in moves {
        log::topic(
            Level::Info,
            &format!("probe/updates/{key}"),
            &format!("{key} moved from {from} to {to} in {}", short(commit)),
        );
    }
}

fn known_hosts(setting: &Setting) -> Result<PathBuf> {
    if github::repo(&setting.fleet).is_none() {
        return Ok(PathBuf::from("/dev/null"));
    }
    let response = Curl
        .send(&Request {
            method: "GET",
            url: github::META,
            headers: vec!["User-Agent: mothership-probe".to_owned()],
            body: None,
        })?
        .ok("GitHub's metadata")?;
    let lines = github::known_hosts(&response.body)?;
    let path = setting.state.join("known_hosts");
    file::write(&path, format!("{}\n", lines.join("\n")).as_bytes(), 0o644)?;
    Ok(path)
}

fn root_checked() -> Result<String> {
    let git = Path::new(GIT_DIR);
    if let Some(text) = file::read_if_any(&git.join(CHECKED))? {
        return Ok(text.trim().to_owned());
    }
    let packed = file::read_if_any(&git.join("packed-refs"))?.unwrap_or_default();
    packed
        .lines()
        .find_map(|line| line.strip_suffix(&format!(" {CHECKED}")))
        .map(str::to_owned)
        .context("this machine has checked no commit of the fleet yet")
}

fn now() -> Result<u64> {
    Ok(std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs())
}

fn watched(git: &Git, commit: &str) -> Result<Vec<Watched>> {
    let mut watched = Vec::new();
    for path in git.files(commit, crate::fleet::TYPES)? {
        let Some(service) = services::service_of(&path) else {
            continue;
        };
        let path = path.to_str().expect("a service file's path is UTF-8");
        let text = git.blob(commit, path)?.context("ls-tree listed it")?;
        let images = services::parse(&text).with_context(|| format!("parsing {path}"))?;
        for (name, image) in images {
            let dockerfile = match image.recipe {
                true => git.blob(commit, &recipe::path(&service))?,
                false => None,
            };
            watched.push(Watched {
                service: service.clone(),
                name,
                image,
                dockerfile,
            });
        }
    }
    Ok(watched)
}

fn commit(
    git: &Git,
    dir: &Path,
    base: &str,
    accepted: &str,
    (updates, released): (&[Update], &[releases::Update]),
    host: &str,
    key: &ssh_key::PrivateKey,
) -> Result<String> {
    let mut texts: BTreeMap<String, toml_edit::DocumentMut> = BTreeMap::new();
    for update in updates {
        let (type_name, name) = update
            .service
            .split_once('/')
            .expect("service_of names both");
        let path = format!(
            "types/{type_name}/{}/{name}/{}",
            services::SERVICES,
            services::SERVICE_TOML
        );
        if !texts.contains_key(&path) {
            let text = git.blob(base, &path)?.context("the probe read it")?;
            texts.insert(path.clone(), text.parse()?);
        }
        let image = &mut texts.get_mut(&path).expect("just read")["images"][&update.name];
        image["version"] = toml_edit::value(update.to.version.as_str());
        image["digest"] = toml_edit::value(update.to.digest.as_str());
    }
    for update in released {
        let path = format!(
            "{}/{}/{}",
            crate::fleet::TYPES,
            update.type_name,
            crate::fleet::SYSTEM_TOML
        );
        if !texts.contains_key(&path) {
            let text = git.blob(base, &path)?.context("the probe read it")?;
            texts.insert(path.clone(), text.parse()?);
        }
        releases::write(texts.get_mut(&path).expect("just read"), update);
    }
    let index = tempfile::TempDir::new()?;
    let indexed = Git::at(dir).with_env(
        "GIT_INDEX_FILE",
        index.path().join("index").display().to_string(),
    );
    indexed.out(&["read-tree", base])?;
    for (path, text) in &texts {
        let blob = indexed.with_input(&["hash-object", "-w", "--stdin"], &text.to_string())?;
        indexed.out(&[
            "update-index",
            "--cacheinfo",
            &format!("100644,{blob},{path}"),
        ])?;
    }
    let tree = indexed.out(&["write-tree"])?;
    let line = |what: String, from: &str, to: &str, same: &str| match from == to {
        true => format!("{what}: {to} with {same}"),
        false => format!("{what}: {from} to {to}"),
    };
    let lines: Vec<String> = updates
        .iter()
        .map(|u| {
            line(
                format!("{} {}", u.service, u.name),
                &u.from.version,
                &u.to.version,
                "a new digest",
            )
        })
        .chain(released.iter().map(|u| {
            line(
                format!("{} release {}", u.type_name, u.name),
                &u.from,
                &u.to,
                "new hashes",
            )
        }))
        .collect();
    let counts: Vec<String> = [(updates.len(), "image"), (released.len(), "release")]
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, what)| crate::util::style::count(n, what))
        .collect();
    let message = format!("Update {}\n\n{}", counts.join(" and "), lines.join("\n"));
    let who = format!("{host}/probe <probe@{host}>");
    verify::signed_commit(git, &tree, base, accepted, &who, &message, key)
}

#[cfg(test)]
#[path = "../../tests/probe/mod.rs"]
mod tests;
