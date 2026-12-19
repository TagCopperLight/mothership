use super::{Check, Image, Pin, account, check, link, owner::Owners, registry};
use crate::{
    system::user::User,
    util::cmd::{self, As},
};
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap},
    ffi::OsString,
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::{Duration, Instant},
};

const QUERY_LIMIT: Duration = Duration::from_secs(120);
const RUN_LIMIT: Duration = Duration::from_secs(60 * 60);
const HEALTH_LIMIT: Duration = Duration::from_secs(10 * 60);
const HEALTH_POLL: Duration = Duration::from_secs(2);
const SETTLE: Duration = Duration::from_secs(30);
const PROJECT_LABEL: &str = "com.docker.compose.project";
const SERVICE_LABEL: &str = "com.docker.compose.service";

pub struct Project<'a> {
    pub name: &'a str,
    pub dir: PathBuf,
    pub env: Vec<(String, String)>,
}

#[derive(Debug, PartialEq)]
pub enum Health {
    Healthy,
    Unhealthy(Failure),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Failure {
    pub said: String,
    pub full: String,
}

impl Failure {
    pub fn plain(text: impl Into<String>) -> Failure {
        let text = text.into();
        Failure {
            said: text.clone(),
            full: text,
        }
    }

    pub fn compose(error: &anyhow::Error) -> Failure {
        Failure {
            said: "docker compose couldn't start it".to_owned(),
            full: format!("{error:#}"),
        }
    }
}

pub trait Engine {
    fn config(&self, project: &Project) -> Result<Value>;
    fn pull(&self, project: &Project) -> Result<()>;
    fn up(&self, project: &Project) -> Result<()>;
    fn stop(&self, name: &str) -> Result<()>;
    fn start(&self, name: &str) -> Result<()>;
    fn down(&self, name: &str) -> Result<()>;
    fn health(&self, name: &str, checks: &BTreeMap<String, Check>) -> Result<Health>;
    fn snapshot(&self, name: &str, data: &Path, parts: &[PathBuf]) -> Result<()>;
    fn restore(&self, name: &str, data: &Path, parts: &[PathBuf]) -> Result<()>;
    fn drop_snapshot(&self, name: &str) -> Result<()>;
    fn image_user(&self, reference: &str) -> Result<String>;
    fn image_file(&self, reference: &str, path: &str) -> Result<String>;
    fn give(&self, data: &Path, owners: &Owners) -> Result<()>;
    fn confirm(&self, service: &str, image: &Image, pin: &Pin) -> Result<Option<String>>;
    fn link(&self, network: &str) -> Result<()>;
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Container {
    pub id: String,
    pub name: String,
    pub image: String,
    pub state: ContainerState,
    pub restart_count: i64,
    pub config: ContainerConfig,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ContainerState {
    pub status: String,
    pub exit_code: i64,
    pub pid: u32,
    pub health: Option<ContainerHealth>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ContainerHealth {
    pub status: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ContainerConfig {
    #[serde(default)]
    pub labels: Option<BTreeMap<String, String>>,
}

impl Container {
    fn label(&self, label: &str) -> Option<&str> {
        self.config.labels.as_ref()?.get(label).map(String::as_str)
    }

    pub fn project(&self) -> Option<&str> {
        self.label(PROJECT_LABEL)
    }

    pub fn shown(&self) -> &str {
        self.name.trim_start_matches('/')
    }

    fn role(&self) -> &str {
        self.label(SERVICE_LABEL).unwrap_or(self.shown())
    }
}

pub struct Docker {
    pub user: User,
    pub registry: registry::Client,
}

impl Docker {
    pub fn find(registry: registry::Client) -> Result<Option<Docker>> {
        Ok(account::user()?.map(|user| Docker { user, registry }))
    }

    fn command<S: AsRef<std::ffi::OsStr>>(&self, args: &[S]) -> Command {
        let mut command = As::User(&self.user).command("docker", args);
        command.env("DOCKER_HOST", account::socket(&self.user));
        command
    }

    fn query<S: AsRef<std::ffi::OsStr>>(&self, args: &[S]) -> Result<Vec<u8>> {
        cmd::output_within(self.command(args), "docker", args, QUERY_LIMIT)
    }

    fn compose(&self, project: &Project, verb: &[&str]) -> (Command, Vec<OsString>) {
        let mut args: Vec<OsString> = ["compose", "--project-name", project.name]
            .map(OsString::from)
            .into();
        args.push("--project-directory".into());
        args.push(project.dir.clone().into());
        for file in [super::COMPOSE, super::deploy::OVERRIDE] {
            args.push("-f".into());
            args.push(project.dir.join(file).into());
        }
        args.extend(verb.iter().map(OsString::from));
        let mut command = self.command(&args);
        command.envs(project.env.iter().map(|(k, v)| (k, v)));
        (command, args)
    }

    fn run_compose(&self, project: &Project, verb: &[&str]) -> Result<()> {
        let (command, args) = self.compose(project, verb);
        cmd::status_within(command, "docker", &args, RUN_LIMIT)
    }

    pub fn answers(&self) -> bool {
        self.query(&["info", "--format", "{{.ServerVersion}}"])
            .is_ok()
    }

    pub fn containers(&self) -> Result<Vec<Container>> {
        self.inspect_containers(None)
    }

    fn inspect_containers(&self, project: Option<&str>) -> Result<Vec<Container>> {
        let filter;
        let ids = match project {
            Some(name) => {
                filter = format!("label={PROJECT_LABEL}={name}");
                self.query(&["ps", "--all", "--quiet", "--no-trunc", "--filter", &filter])?
            }
            None => self.query(&["ps", "--all", "--quiet", "--no-trunc"])?,
        };
        let ids = String::from_utf8(ids)?;
        let ids: Vec<&str> = ids.split_whitespace().collect();
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        const FORMAT: &str = r#"{"Id":{{json .Id}},"Name":{{json .Name}},"Image":{{json .Image}},"State":{"Status":{{json .State.Status}},"ExitCode":{{.State.ExitCode}},"Pid":{{.State.Pid}},"Health":{{if .State.Health}}{"Status":{{json .State.Health.Status}}}{{else}}null{{end}}},"RestartCount":{{.RestartCount}},"Config":{"Labels":{{json .Config.Labels}}}}"#;
        let args = [&["container", "inspect", "--format", FORMAT][..], &ids].concat();
        let out = String::from_utf8(self.query(&args)?)?;
        out.lines()
            .filter(|line| !line.is_empty())
            .map(|line| serde_json::from_str(line).context("reading docker inspect"))
            .collect()
    }

    pub fn image_ids(&self, references: &[String]) -> Result<HashMap<String, String>> {
        let mut unique: Vec<&str> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for reference in references {
            if seen.insert(reference.as_str()) {
                unique.push(reference.as_str());
            }
        }
        if unique.is_empty() {
            return Ok(HashMap::new());
        }
        let mut args: Vec<&str> = vec!["image", "inspect", "--format", "{{.Id}}"];
        args.extend(&unique);
        let out = self.command(&args).output();
        let mut map = HashMap::new();
        if let Ok(output) = out
            && output.status.success()
        {
            let text = String::from_utf8(output.stdout)?;
            let lines: Vec<&str> = text.lines().collect();
            if lines.len() == unique.len() {
                for (reference, id) in unique.into_iter().zip(lines) {
                    map.insert(reference.to_owned(), id.trim().to_owned());
                }
                return Ok(map);
            }
        }
        for reference in unique {
            if let Some(id) = self.image_id(reference)? {
                map.insert(reference.to_owned(), id);
            }
        }
        Ok(map)
    }

    pub fn image_id(&self, reference: &str) -> Result<Option<String>> {
        let args = ["image", "inspect", "--format", "{{.Id}}", reference];
        match self.query(&args) {
            Ok(out) => Ok(Some(String::from_utf8(out)?.trim().to_owned())),
            Err(_) => Ok(None),
        }
    }

    pub fn remove_container(&self, name: &str) -> Result<()> {
        self.query(&["rm", "--force", "--volumes", "--", name])
            .map(drop)
    }

    pub fn prune_images(&self) -> Result<()> {
        let args = ["image", "prune", "--all", "--force"];
        cmd::output_within(self.command(&args), "docker", &args, RUN_LIMIT).map(drop)
    }

    pub fn links(&self) -> Result<Vec<String>> {
        let out = self.query(&["network", "ls", "--format", "{{.Name}}"])?;
        Ok(String::from_utf8(out)?
            .lines()
            .filter(|name| name.starts_with(link::PREFIX))
            .map(str::to_owned)
            .collect())
    }

    fn attached(&self, network: &str) -> Result<Vec<String>> {
        let filter = format!("network={network}");
        let out = self.query(&["ps", "--all", "--quiet", "--no-trunc", "--filter", &filter])?;
        Ok(String::from_utf8(out)?
            .split_whitespace()
            .map(str::to_owned)
            .collect())
    }

    pub fn remove_link(&self, network: &str) -> Result<()> {
        for container in self.attached(network)? {
            self.query(&["network", "disconnect", "--force", network, &container])?;
        }
        self.query(&["network", "rm", "--", network]).map(drop)
    }

    fn of(&self, name: &str) -> Result<Vec<Container>> {
        self.inspect_containers(Some(name))
    }

    fn enter(&self, pid: &str, namespace: &str, rest: &[OsString]) -> (Command, Vec<OsString>) {
        let mut all: Vec<OsString> = ["-U", "--preserve-credentials", namespace, "-t", pid, "--"]
            .map(OsString::from)
            .into();
        all.extend_from_slice(rest);
        (As::User(&self.user).command("nsenter", &all), all)
    }

    fn failing(
        &self,
        containers: &[Container],
        checks: &BTreeMap<String, Check>,
    ) -> Option<String> {
        checks.iter().find_map(|(image, check)| {
            let Some(c) = containers
                .iter()
                .find(|c| c.label(SERVICE_LABEL) == Some(image) && c.state.pid > 0)
            else {
                return Some(format!("images.{image} has no running container to check"));
            };
            let rest: Vec<OsString> = check.command().into_iter().map(OsString::from).collect();
            let (command, args) = self.enter(&c.state.pid.to_string(), "-n", &rest);
            cmd::output_within(command, "nsenter", &args, check::LIMIT)
                .err()
                .map(|e| format!("{} fails its health check: {e:#}", c.shown()))
        })
    }

    fn in_namespace(&self, script: &str, args: &[&Path]) -> Result<()> {
        let pid_file = account::runtime(&self.user).join("docker.pid");
        let pid = self.user.read(&pid_file)?.with_context(|| {
            format!(
                "{} is missing: is rootless Docker running?",
                pid_file.display()
            )
        })?;
        let pid = String::from_utf8(pid)?.trim().to_owned();
        if pid.is_empty() || !pid.bytes().all(|b| b.is_ascii_digit()) {
            bail!("{} doesn't hold a process id", pid_file.display());
        }
        let mut rest: Vec<OsString> = ["sh", "-euc", script, "sh"].map(OsString::from).into();
        rest.extend(args.iter().map(|p| p.as_os_str().to_owned()));
        let (command, all) = self.enter(&pid, "-m", &rest);
        cmd::status_within(command, "nsenter", &all, RUN_LIMIT)
    }
}

impl Engine for Docker {
    fn config(&self, project: &Project) -> Result<Value> {
        let (command, args) = self.compose(project, &["config", "--format", "json"]);
        let out = cmd::output_within(command, "docker", &args, QUERY_LIMIT)?;
        serde_json::from_slice(&out).context("reading docker compose config")
    }

    fn pull(&self, project: &Project) -> Result<()> {
        self.run_compose(project, &["pull", "--quiet"])
    }

    fn up(&self, project: &Project) -> Result<()> {
        self.run_compose(
            project,
            &["up", "--detach", "--remove-orphans", "--pull", "never"],
        )
    }

    fn stop(&self, name: &str) -> Result<()> {
        let args = ["compose", "--project-name", name, "stop"];
        cmd::status_within(self.command(&args), "docker", &args, RUN_LIMIT)
    }

    fn start(&self, name: &str) -> Result<()> {
        let args = ["compose", "--project-name", name, "start"];
        cmd::status_within(self.command(&args), "docker", &args, RUN_LIMIT)
    }

    fn down(&self, name: &str) -> Result<()> {
        let args = [
            "compose",
            "--project-name",
            name,
            "down",
            "--remove-orphans",
        ];
        cmd::status_within(self.command(&args), "docker", &args, RUN_LIMIT)
    }

    fn health(&self, name: &str, checks: &BTreeMap<String, Check>) -> Result<Health> {
        let start = Instant::now();
        let mut restarts_at_start = BTreeMap::new();
        loop {
            let containers = self.of(name)?;
            for c in &containers {
                restarts_at_start
                    .entry(c.id.clone())
                    .or_insert(c.restart_count);
            }
            if let Some(why) = sick(&containers, &restarts_at_start) {
                return Ok(Health::Unhealthy(why));
            }
            let healthy = containers.iter().all(|c| {
                c.state
                    .health
                    .as_ref()
                    .is_none_or(|h| h.status == "healthy")
            });
            let failing = match healthy {
                true => self.failing(&containers, checks),
                false => None,
            };
            if healthy && failing.is_none() && start.elapsed() >= SETTLE {
                return Ok(Health::Healthy);
            }
            if start.elapsed() > HEALTH_LIMIT {
                let after = format!("not healthy after {} minutes", HEALTH_LIMIT.as_secs() / 60);
                return Ok(Health::Unhealthy(Failure::plain(match failing {
                    Some(why) => format!("{after}: {why}"),
                    None => after,
                })));
            }
            thread::sleep(HEALTH_POLL);
        }
    }

    fn snapshot(&self, name: &str, data: &Path, parts: &[PathBuf]) -> Result<()> {
        let to = account::snapshot(&self.user, name);
        self.in_namespace(
            &format!("{PARTS}{INSIDE}{SNAPSHOT}"),
            &with_parts(data, &to, parts),
        )
    }

    fn restore(&self, name: &str, data: &Path, parts: &[PathBuf]) -> Result<()> {
        let from = account::snapshot(&self.user, name);
        self.in_namespace(
            &format!("{PARTS}{INSIDE}{RESTORE}"),
            &with_parts(data, &from, parts),
        )
    }

    fn drop_snapshot(&self, name: &str) -> Result<()> {
        let snapshot = account::snapshot(&self.user, name);
        self.in_namespace(DROP_SNAPSHOT, &[&snapshot])
    }

    fn image_user(&self, reference: &str) -> Result<String> {
        let out = self.query(&[
            "image",
            "inspect",
            "--format",
            "{{.Config.User}}",
            reference,
        ])?;
        Ok(String::from_utf8(out)?.trim().to_owned())
    }

    fn image_file(&self, reference: &str, path: &str) -> Result<String> {
        let created = [
            "create",
            "--pull",
            "never",
            "--network",
            "none",
            "--entrypoint",
            "none",
            "--",
            reference,
        ];
        let id = String::from_utf8(self.query(&created)?)?.trim().to_owned();
        let copied = self.query(&["cp", "--follow-link", &format!("{id}:{path}"), "-"]);
        self.remove_container(&id)?;
        let text = String::from_utf8(untar(&copied?)?)
            .with_context(|| format!("{path} in {reference} isn't text"))?;
        Ok(text)
    }

    fn give(&self, data: &Path, owners: &Owners) -> Result<()> {
        let ids: Vec<PathBuf> = owners.values().map(|o| o.to_string().into()).collect();
        let mut args = vec![data];
        for ((mount, _), ids) in owners.iter().zip(&ids) {
            args.extend([mount.as_path(), ids.as_path()]);
        }
        self.in_namespace(&format!("{INSIDE}{GIVE}"), &args)
    }

    fn confirm(&self, service: &str, image: &Image, pin: &Pin) -> Result<Option<String>> {
        match self.registry.contradicts(image, pin)? {
            Some(why) => Ok(Some(why)),
            None => super::confirm::origin(&self.registry, service, image, pin),
        }
    }

    fn link(&self, network: &str) -> Result<()> {
        if self.query(&["network", "inspect", "--", network]).is_ok() {
            return Ok(());
        }
        self.query(&["network", "create", "--internal", "--", network])
            .map(drop)
    }
}

const INSIDE: &str = r#"inside() {
  b=$(realpath -m -- "$1")
  case "$(realpath -m -- "$1/$2")" in "$b" | "$b"/*) ;; *) echo "$1/$2 leads out of $1" >&2; exit 1 ;; esac
}
"#;

const PARTS: &str = r#"d=$1 s=$2; shift 2; [ $# -gt 0 ] || set -- .
"#;

const GIVE: &str = r#"d=$1; shift
while [ $# -gt 0 ]; do
  inside "$d" "$1"
  [ -e "$d/$1" ] || mkdir -p -- "$d/$1"
  [ "$(stat -L -c %u:%g -- "$d/$1")" = "$2" ] || chown -R -H -- "$2" "$d/$1"
  shift 2
done"#;

const SNAPSHOT: &str = r#"rm -rf "$s.new"; mkdir -p "$s.new"
for p; do
  inside "$d" "$p"
  if [ -e "$d/$p" ]; then mkdir -p "$s.new/$(dirname "$p")"; cp -a --reflink=auto "$d/$p" "$s.new/$(dirname "$p")/"; fi
done
rm -rf "$s"; mv "$s.new" "$s""#;

const DROP_SNAPSHOT: &str = r#"rm -rf -- "$1" "$1.new""#;

const RESTORE: &str = r#"for p; do
  inside "$d" "$p"
  if [ "$p" = . ]; then find "$d" -mindepth 1 -delete; else rm -rf "$d/$p"; fi
  if [ -e "$s/$p" ]; then mkdir -p "$d/$(dirname "$p")"; cp -a --reflink=auto "$s/$p" "$d/$(dirname "$p")/"; fi
done"#;

fn untar(bytes: &[u8]) -> Result<Vec<u8>> {
    let mut rest = bytes;
    while rest.len() >= 512 && rest[..512].iter().any(|&b| b != 0) {
        let (header, after) = rest.split_at(512);
        let size =
            std::str::from_utf8(&header[124..136])?.trim_matches(|c: char| c == '\0' || c == ' ');
        let size =
            usize::from_str_radix(size, 8).context("reading a size in docker cp's archive")?;
        let body = after
            .get(..size)
            .context("docker cp's archive ends inside a file")?;
        if matches!(header[156], b'0' | 0) {
            return Ok(body.to_vec());
        }
        rest = after.get(size.div_ceil(512) * 512..).unwrap_or_default();
    }
    bail!("docker cp's archive holds no file")
}

fn with_parts<'a>(data: &'a Path, snapshot: &'a Path, parts: &'a [PathBuf]) -> Vec<&'a Path> {
    [data, snapshot]
        .into_iter()
        .chain(parts.iter().map(PathBuf::as_path))
        .collect()
}

fn sick(containers: &[Container], restarts_at_start: &BTreeMap<String, i64>) -> Option<Failure> {
    containers.iter().find_map(|c| {
        let health = c.state.health.as_ref().map(|h| h.status.as_str());
        let restarted = restarts_at_start
            .get(&c.id)
            .is_some_and(|&n| c.restart_count > n);
        let (now, then) = match (c.state.status.as_str(), health) {
            (_, Some("unhealthy")) => (
                "reports unhealthy".to_owned(),
                "reported unhealthy".to_owned(),
            ),
            ("restarting", _) => ("keeps restarting".to_owned(), "kept restarting".to_owned()),
            _ if restarted => {
                let said = "crashed and restarted".to_owned();
                (said.clone(), said)
            }
            ("exited" | "dead", _) if c.state.exit_code != 0 => {
                let said = format!("stopped with code {}", c.state.exit_code);
                (said.clone(), said)
            }
            _ => return None,
        };
        Some(Failure {
            said: format!("{} {then}", c.role()),
            full: format!("{} {now}", c.shown()),
        })
    })
}

#[cfg(test)]
#[path = "../../tests/services/docker.rs"]
mod tests;
