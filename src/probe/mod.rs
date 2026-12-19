pub(crate) mod plan;
mod rebuild;
mod releases;
pub mod state;
pub mod unit;

use crate::{
    fleet::{
        git::{GIT_DIR, Git, short},
        sync::CHECKED,
    },
    release,
    services::{self, recipe, registry::Client},
    trust::github,
    trust::sign,
    trust::verify,
    util::file,
    util::http::{Curl, Http, Request},
    util::log::{self, Level, Source},
};
use anyhow::{Context, Result, bail};
use plan::{Update, Watched};
use services::Pin;
use state::State;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::Duration,
};

const TIP: &str = "refs/probe/main";
const RETRY_ATTEMPTS: usize = 3;
const RETRY_COOLDOWN: Duration = Duration::from_secs(60);
const KNOWN_HOSTS_EVERY: u64 = 24 * 60 * 60;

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
    let mut partial_error = None;
    let result = retry(RETRY_ATTEMPTS, std::thread::sleep, || {
        let mut attempt = state.clone();
        match round(&setting, &mut attempt)? {
            RoundResult::Ok => {
                state = attempt;
                Ok(())
            }
            RoundResult::Partial(err) => {
                state = attempt;
                partial_error = Some(err);
                Ok(())
            }
        }
    });
    let final_result = match result {
        Ok(()) => match partial_error {
            Some(err) => Err(err),
            None => Ok(()),
        },
        Err(err) => Err(err),
    };
    state.problem = final_result.as_ref().err().map(|e| format!("{e:#}"));
    state.save(&path)?;
    final_result
}

enum RoundResult {
    Ok,
    Partial(anyhow::Error),
}

fn retry<F, S>(attempts: usize, mut pause: S, mut run: F) -> Result<()>
where
    F: FnMut() -> Result<()>,
    S: FnMut(Duration),
{
    let mut last = Ok(());
    for attempt in 1..=attempts {
        match run() {
            Ok(()) => return Ok(()),
            Err(error) => {
                if attempt < attempts {
                    log::warn(&format!(
                        "The probe failed and tries again in {} seconds: {error:#}",
                        RETRY_COOLDOWN.as_secs()
                    ));
                    pause(RETRY_COOLDOWN);
                }
                last = Err(error);
            }
        }
    }
    last
}

fn round(setting: &Setting, state: &mut State) -> Result<RoundResult> {
    let now = crate::util::time::now()?;
    let credential = |name: &str| file::read(&setting.credentials.join(name));
    let text = |name: &str| {
        credential(name)?
            .map(|bytes| Ok::<_, anyhow::Error>(String::from_utf8(bytes)?.trim().to_owned()))
            .transpose()
    };
    let token = text(unit::GITHUB_TOKEN)?;
    let releases_token = text(unit::GITHUB_CREDENTIAL)?.or_else(|| token.clone());
    let dir = setting.state.join("fleet.git");
    let ssh = format!(
        "ssh -i {} -o IdentitiesOnly=yes -o BatchMode=yes -o StrictHostKeyChecking=yes -o UserKnownHostsFile={}",
        setting.credentials.join(unit::SSH).display(),
        known_hosts(setting, state, token.as_deref(), now)?.display()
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
    let registry = Client::new(Box::new(Curl), credential(unit::LOGINS)?.as_deref())?;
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
    let releases_get = |url: &str| -> Result<Vec<u8>> {
        let headers = release::github_headers(releases_token.as_deref(), release::JSON);
        Ok(Curl
            .send(&Request {
                method: "GET",
                url,
                headers,
                body: None,
            })?
            .ok(url)?
            .body)
    };
    let released = releases::plan(&watched_releases, &releases_get, state, now, round);
    report_majors(
        &noticed,
        &state.notices,
        found.majors.iter().chain(&released.majors),
    );
    let mut failures = found.failures;
    failures.extend(released.failures);
    if round == plan::Round::Everything
        && let Some(token) = token.clone()
    {
        let github = rebuild::GitHub { http: &Curl, token };
        let done = rebuild::ask(&github, &registry, &watched, fleet_repo.as_deref(), state);
        for asked in done.asked {
            log::info(&format!(
                "Asked to rebuild {asked}, since a base image changed"
            ));
        }
        failures.extend(done.failures);
    }
    let failed = || match failures.is_empty() {
        true => Ok(RoundResult::Ok),
        false => Ok(RoundResult::Partial(anyhow::anyhow!(
            "the probe couldn't follow {}",
            failures.join("\n")
        ))),
    };
    if found.updates.is_empty() && released.updates.is_empty() {
        if failures.is_empty() {
            log::info("Every image and release is up to date.");
        }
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
    report_updates(&found.updates, &released.updates, &watched, &commit);
    failed()
}

fn report_majors<'a>(
    before: &BTreeMap<String, String>,
    after: &BTreeMap<String, String>,
    majors: impl Iterator<Item = (&'a String, &'a String)>,
) {
    for (key, title) in majors {
        if let Some(notice) = after.get(key)
            && before.get(key) != Some(notice)
        {
            let text = format!("{title}\n\n{notice}");
            log::from(Source::Probe, Level::Warn, &plan::topic(key), &text);
        }
    }
    for key in before.keys().filter(|key| !after.contains_key(*key)) {
        let topic = plan::topic(key);
        log::from(Source::Probe, Level::Info, &topic, "On the latest major");
    }
}

fn report_updates(
    updates: &[Update],
    released: &[releases::Update],
    watched: &[Watched],
    commit: &str,
) {
    let several = |service: &str| watched.iter().filter(|w| w.service == service).count() > 1;
    let text = format_updates(updates, released, &several, commit);
    log::from(Source::Probe, Level::Info, "updates", &text);
}

fn format_updates(
    updates: &[Update],
    released: &[releases::Update],
    several: &dyn Fn(&str) -> bool,
    commit: &str,
) -> String {
    let images = updates.iter().map(|u| {
        let name = match several(&u.service) {
            true => format!("{} {}", plan::last(&u.service), u.name),
            false => plan::last(&u.service).to_owned(),
        };
        (name, &u.to.version, u.from.version == u.to.version)
    });
    let binaries = released
        .iter()
        .map(|u| (u.name.clone(), &u.to, u.from == u.to));
    let mut seen = Vec::new();
    let mut named = Vec::new();
    for (name, version, rebuilt) in images.chain(binaries) {
        if seen.contains(&(name.clone(), version)) {
            continue;
        }
        let build = match rebuilt {
            true => " (new build)",
            false => "",
        };
        named.push(format!("{name} {version}{build}"));
        seen.push((name, version));
    }
    let summary = match named.len() {
        1 => format!("New version: {}", named[0]),
        _ => format!("New versions: {}", named.join(", ")),
    };
    let mut lines = vec![format!("Commit: {}", short(commit))];
    for u in updates {
        let change = match u.from.version == u.to.version {
            true => format!("{} (digest refreshed)", u.to.version),
            false => format!("{} → {}", u.from.version, u.to.version),
        };
        lines.push(format!("{} {}: {change}", u.service, u.name));
    }
    for u in released {
        let change = match u.from == u.to {
            true => format!("{} (hashes refreshed)", u.to),
            false => format!("{} → {}", u.from, u.to),
        };
        lines.push(format!("{}/{}: {change}", u.folder, u.name));
    }
    format!("{summary}\n\n{}", lines.join("\n"))
}

fn known_hosts(
    setting: &Setting,
    state: &mut State,
    token: Option<&str>,
    now: u64,
) -> Result<PathBuf> {
    if github::repo(&setting.fleet).is_none() {
        return Ok(PathBuf::from("/dev/null"));
    }
    let path = setting.state.join("known_hosts");
    if path.exists() && now.saturating_sub(state.known_hosts_checked) < KNOWN_HOSTS_EVERY {
        return Ok(path);
    }
    let mut headers = vec!["User-Agent: mothership-probe".to_owned()];
    if let Some(token) = token {
        headers.push(format!("Authorization: Bearer {token}"));
    }
    let fetched = Curl
        .send(&Request {
            method: "GET",
            url: github::META,
            headers,
            body: None,
        })
        .and_then(|response| response.ok("GitHub's metadata"))
        .and_then(|response| github::known_hosts(&response.body));
    match fetched {
        Ok(lines) => {
            file::write(&path, format!("{}\n", lines.join("\n")).as_bytes(), 0o644)?;
            state.known_hosts_checked = now;
            Ok(path)
        }
        Err(_) if path.exists() => Ok(path),
        Err(error) => Err(error),
    }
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

fn watched(git: &Git, commit: &str) -> Result<Vec<Watched>> {
    let mut service_paths = Vec::new();
    let mut specs = Vec::new();
    for path in git.files(commit, crate::fleet::TYPES)? {
        let Some(service) = services::service_of(&path) else {
            continue;
        };
        let path_str = path
            .to_str()
            .expect("a service file's path is UTF-8")
            .to_owned();
        specs.push(format!("{commit}:{path_str}"));
        service_paths.push((service, path_str));
    }
    let blobs = git.objects_batch(&specs)?;
    let mut parsed = Vec::new();
    let mut recipe_specs = Vec::new();
    let mut recipe_indices = Vec::new();
    for ((service, path), blob) in service_paths.into_iter().zip(blobs) {
        let text = String::from_utf8(blob.context("ls-tree listed it")?)?;
        let images = services::parse(&text).with_context(|| format!("parsing {path}"))?;
        for (name, image) in images {
            if image.recipe {
                recipe_indices.push(parsed.len());
                recipe_specs.push(format!("{commit}:{}", recipe::path(&service)));
            }
            parsed.push(Watched {
                service: service.clone(),
                name,
                image,
                dockerfile: None,
            });
        }
    }
    let dockerfiles = git.objects_batch(&recipe_specs)?;
    for (idx, blob) in recipe_indices.into_iter().zip(dockerfiles) {
        parsed[idx].dockerfile = blob.map(String::from_utf8).transpose()?;
    }
    Ok(parsed)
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
        let path = format!("{}/{}", update.folder, crate::fleet::SYSTEM_TOML);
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
                format!("{} release {}", u.folder, u.name),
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
