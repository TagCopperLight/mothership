use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use std::time::Duration;

pub const LIMIT: Duration = Duration::from_secs(10);

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
#[serde(untagged)]
pub enum Check {
    Url(String),
    Command(Vec<String>),
}

impl Check {
    pub fn validate(&self) -> Result<()> {
        match self {
            Check::Url(url) if url.starts_with("http://") || url.starts_with("https://") => Ok(()),
            Check::Url(url) => {
                bail!("health = \"{url}\" isn't an http(s) URL: write a command as a list")
            }
            Check::Command(args) if args.first().is_some_and(|program| !program.is_empty()) => {
                Ok(())
            }
            Check::Command(_) => bail!("health names no command"),
        }
    }

    pub fn command(&self) -> Vec<String> {
        match self {
            Check::Url(url) => [
                "curl",
                "--fail",
                "--silent",
                "--show-error",
                "--output",
                "/dev/null",
                "--max-time",
                &LIMIT.as_secs().to_string(),
                url,
            ]
            .map(str::to_owned)
            .into(),
            Check::Command(args) => args.clone(),
        }
    }
}
