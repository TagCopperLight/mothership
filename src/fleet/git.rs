use super::{
    MANIFEST, Manifest,
    machines::{MACHINES, Machines},
};
use crate::{
    trust::sign::{Commit, Signer},
    util::cmd,
};
use anyhow::{Context, Result, bail};
use std::{
    ffi::OsStr,
    os::unix::ffi::OsStrExt,
    path::PathBuf,
    process::{Command, Stdio},
};

pub const GIT_DIR: &str = "/var/lib/mothership/fleet.git";

pub struct Git {
    dir: PathBuf,
    env: Vec<(String, String)>,
}

pub struct RawChange {
    pub old_mode: String,
    pub new_mode: String,
    pub old_oid: String,
    pub new_oid: String,
    pub path: PathBuf,
}

pub struct LogCommit {
    pub commit: String,
    pub first_parent: Option<String>,
    pub changes: Vec<RawChange>,
}

impl Git {
    pub fn at(dir: impl Into<PathBuf>) -> Git {
        Git {
            dir: dir.into(),
            env: Vec::new(),
        }
    }

    pub fn with_env(mut self, key: &str, value: String) -> Git {
        self.env.push((key.to_owned(), value));
        self
    }

    pub fn command<S: AsRef<OsStr>>(&self, args: &[S]) -> Command {
        let mut git = Command::new("git");
        git.arg("--git-dir")
            .arg(&self.dir)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .envs(self.env.iter().map(|(k, v)| (k, v)));
        git
    }

    pub fn out<S: AsRef<OsStr>>(&self, args: &[S]) -> Result<String> {
        let bytes = cmd::output(self.command(args), "git", args)?;
        Ok(String::from_utf8(bytes)?.trim_end().to_owned())
    }

    pub fn with_input(&self, args: &[&str], input: &str) -> Result<String> {
        let out = cmd::output_with_input(self.command(args), "git", args, input.as_bytes())?;
        Ok(String::from_utf8(out)?.trim_end().to_owned())
    }

    fn succeeds(&self, args: &[&str]) -> Result<bool> {
        let status = self
            .command(args)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .context("running git")?;
        Ok(status.success())
    }

    pub fn rev(&self, name: &str) -> Result<Option<String>> {
        let args = ["rev-parse", "--verify", "--quiet", "--end-of-options", name];
        let output = self
            .command(&args)
            .stdin(Stdio::null())
            .output()
            .context("running git")?;
        if !output.status.success() {
            return Ok(None);
        }
        Ok(Some(
            String::from_utf8(output.stdout)?.trim_end().to_owned(),
        ))
    }

    pub fn is_ancestor(&self, older: &str, newer: &str) -> Result<bool> {
        self.succeeds(&["merge-base", "--is-ancestor", older, newer])
    }

    pub fn blob(&self, commit: &str, path: &str) -> Result<Option<String>> {
        let spec = format!("{commit}:{path}");
        let mut items = self.objects_batch(&[spec])?;
        match items.pop().flatten() {
            Some(bytes) => Ok(Some(String::from_utf8(bytes)?.trim_end().to_owned())),
            None => Ok(None),
        }
    }

    pub fn objects_batch(&self, specs: &[String]) -> Result<Vec<Option<Vec<u8>>>> {
        if specs.is_empty() {
            return Ok(Vec::new());
        }
        let mut input = String::with_capacity(specs.iter().map(|s| s.len() + 1).sum());
        for spec in specs {
            input.push_str(spec);
            input.push('\n');
        }
        let args = ["cat-file", "--batch"];
        let out = cmd::output_with_input(self.command(&args), "git", &args, input.as_bytes())?;
        parse_batch(&out, specs.len())
    }

    pub fn files(&self, commit: &str, dir: &str) -> Result<Vec<PathBuf>> {
        self.paths(&["ls-tree", "-r", "-z", "--name-only", commit, "--", dir])
    }

    pub fn changed(&self, from: &str, to: &str) -> Result<Vec<PathBuf>> {
        self.paths(&[
            "diff-tree",
            "-r",
            "-z",
            "--name-only",
            "--no-commit-id",
            from,
            to,
        ])
    }

    pub fn log_raw(&self, from: &str, to: &str) -> Result<Vec<LogCommit>> {
        let range = format!("{from}..{to}");
        let args = [
            "log",
            "--first-parent",
            "-m",
            "--no-renames",
            "--reverse",
            "--raw",
            "-z",
            "--no-abbrev",
            "--format=COMMIT:%H:%P",
            &range,
        ];
        let out = cmd::output(self.command(&args), "git", &args)?;
        let mut commits: Vec<LogCommit> = Vec::new();
        let mut parts = out.split(|&b| b == 0);
        while let Some(raw_token) = parts.next() {
            let token = raw_token.strip_prefix(b"\n").unwrap_or(raw_token);
            if token.is_empty() {
                continue;
            }
            if let Some(header) = token.strip_prefix(b"COMMIT:") {
                let header = std::str::from_utf8(header).context("git log header isn't UTF-8")?;
                let (hash, parents) = header
                    .split_once(':')
                    .with_context(|| format!("git log printed COMMIT:{header}"))?;
                let first_parent = parents.split_whitespace().next().map(str::to_owned);
                commits.push(LogCommit {
                    commit: hash.to_owned(),
                    first_parent,
                    changes: Vec::new(),
                });
            } else if let Some(meta) = token.strip_prefix(b":") {
                let meta = std::str::from_utf8(meta).context("git log metadata isn't UTF-8")?;
                let cols: Vec<&str> = meta.split_whitespace().collect();
                let [old_mode, new_mode, old_oid, new_oid, _status] = cols[..] else {
                    bail!("git log printed :{meta}");
                };
                let path = parts
                    .next()
                    .with_context(|| format!("git log missing path for :{meta}"))?;
                let current = commits
                    .last_mut()
                    .context("git log emitted diff before commit")?;
                current.changes.push(RawChange {
                    old_mode: old_mode.to_owned(),
                    new_mode: new_mode.to_owned(),
                    old_oid: old_oid.to_owned(),
                    new_oid: new_oid.to_owned(),
                    path: PathBuf::from(OsStr::from_bytes(path)),
                });
            }
        }
        Ok(commits)
    }

    pub fn raw_changes(&self, from: &str, to: &str) -> Result<Vec<RawChange>> {
        let args = [
            "diff-tree",
            "-r",
            "--no-renames",
            "--raw",
            "-z",
            "--no-abbrev",
            "--no-commit-id",
            from,
            to,
        ];
        let out = cmd::output(self.command(&args), "git", &args)?;
        let mut parts = out.split(|&b| b == 0).filter(|p| !p.is_empty());
        let mut changes = Vec::new();
        while let Some(meta) = parts.next() {
            let meta = std::str::from_utf8(meta).context("git diff-tree metadata isn't UTF-8")?;
            let meta = meta
                .strip_prefix(':')
                .with_context(|| format!("git diff-tree printed {meta}"))?;
            let cols: Vec<&str> = meta.split_whitespace().collect();
            let [old_mode, new_mode, old_oid, new_oid, _status] = cols[..] else {
                bail!("git diff-tree printed :{meta}");
            };
            let path = parts
                .next()
                .with_context(|| format!("git diff-tree missing path for :{meta}"))?;
            changes.push(RawChange {
                old_mode: old_mode.to_owned(),
                new_mode: new_mode.to_owned(),
                old_oid: old_oid.to_owned(),
                new_oid: new_oid.to_owned(),
                path: PathBuf::from(OsStr::from_bytes(path)),
            });
        }
        Ok(changes)
    }

    fn paths(&self, args: &[&str]) -> Result<Vec<PathBuf>> {
        Ok(cmd::output(self.command(args), "git", args)?
            .split(|&byte| byte == 0)
            .filter(|path| !path.is_empty())
            .map(|path| PathBuf::from(OsStr::from_bytes(path)))
            .collect())
    }

    pub fn machines(&self, commit: &str) -> Result<Machines> {
        let args = ["ls-tree", "-r", "-z", commit, "--", MACHINES];
        let out = cmd::output(self.command(&args), "git", &args)?;
        let mut rels = Vec::new();
        let mut oids = Vec::new();
        for entry in out.split(|&b| b == 0).filter(|e| !e.is_empty()) {
            let Some(tab) = entry.iter().position(|&b| b == b'\t') else {
                bail!("git ls-tree printed {}", String::from_utf8_lossy(entry));
            };
            let meta = std::str::from_utf8(&entry[..tab])?;
            let oid = meta
                .split_whitespace()
                .nth(2)
                .with_context(|| format!("git ls-tree printed {meta}"))?;
            rels.push(PathBuf::from(OsStr::from_bytes(&entry[tab + 1..])));
            oids.push(oid.to_owned());
        }
        let blobs = self.objects_batch(&oids)?;
        let mut files = Vec::with_capacity(rels.len());
        for (rel, blob) in rels.into_iter().zip(blobs) {
            let bytes = blob.with_context(|| format!("missing blob for {}", rel.display()))?;
            let text = String::from_utf8(bytes)?.trim_end().to_owned();
            files.push((rel, text));
        }
        Machines::parse(files).with_context(|| format!("reading {MACHINES}/ in {}", short(commit)))
    }

    pub fn commit(&self, commit: &str) -> Result<Commit> {
        let args = ["cat-file", "commit", commit];
        Commit::parse(&cmd::output(self.command(&args), "git", &args)?)
    }

    pub fn signers(&self, commit: &str) -> Result<Vec<Signer>> {
        self.machines(commit)?.signers()
    }

    pub fn recovery(&self, commit: &str) -> Result<Option<Signer>> {
        let Some(text) = self.blob(commit, MANIFEST)? else {
            return Ok(None);
        };
        let manifest: Manifest = toml::from_str(&text)
            .with_context(|| format!("reading {MANIFEST} in {}", short(commit)))?;
        manifest.recovery_signer()
    }
}

fn parse_batch(out: &[u8], expected: usize) -> Result<Vec<Option<Vec<u8>>>> {
    let mut results = Vec::with_capacity(expected);
    let mut rest = out;
    while !rest.is_empty() {
        let Some(nl) = rest.iter().position(|&b| b == b'\n') else {
            bail!("git cat-file --batch ended mid-header");
        };
        let header = std::str::from_utf8(&rest[..nl]).context("git cat-file header isn't UTF-8")?;
        rest = &rest[nl + 1..];
        if header.ends_with(" missing") {
            results.push(None);
            continue;
        }
        let size: usize = header
            .rsplit_once(' ')
            .and_then(|(_, s)| s.parse().ok())
            .with_context(|| format!("git cat-file --batch printed {header}"))?;
        if rest.len() < size + 1 {
            bail!("git cat-file --batch ended mid-object");
        }
        results.push(Some(rest[..size].to_vec()));
        rest = &rest[size + 1..];
    }
    if results.len() != expected {
        bail!(
            "git cat-file --batch returned {} objects, expected {expected}",
            results.len()
        );
    }
    Ok(results)
}

pub fn short(commit: &str) -> &str {
    &commit[..commit.len().min(12)]
}
