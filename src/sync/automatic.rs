use crate::{
    fleet::{Applying, Fleet, checkout},
    sync::item::{Change, Item, Section},
    sync::kind::Kind,
    sync::revert::Machine,
    system::user::User,
    trust::update,
    util::{cmd, file, log, time},
};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const SERVICE: &str = "/etc/systemd/system/mothership-apply.service";
pub const SERVICE_NAME: &str = "mothership-apply.service";
pub const POLL_SERVICE: &str = "/etc/systemd/system/mothership-poll.service";
pub const TIMER: &str = "/etc/systemd/system/mothership-apply.timer";
pub const TIMER_NAME: &str = "mothership-apply.timer";
const ENABLED: &str = "/etc/systemd/system/timers.target.wants/mothership-apply.timer";
const STATE: &str = "/var/lib/mothership/automatic.json";
const BOOT_ID: &str = "/proc/sys/kernel/random/boot_id";
const RETRY_AFTER: u64 = 3600;
const TIMER_TEXT: &str = "[Unit]\nDescription=Check the fleet every minute\n\n[Timer]\n\
    OnCalendar=minutely\nUnit=mothership-poll.service\n\n[Install]\nWantedBy=timers.target\n";

fn service() -> String {
    format!(
        "[Unit]\nDescription=Apply the fleet when it changes\nAfter=network-online.target\n\
         Wants=network-online.target\n\n[Service]\nType=oneshot\nExecStart={} poll --apply\n",
        update::BINARY
    )
}

fn poll_service() -> String {
    format!(
        "[Unit]\nDescription=Check whether the fleet needs applying\nAfter=network-online.target\n\
         Wants=network-online.target\n\n[Service]\nType=oneshot\nExecStart={} poll --trigger\n",
        update::BINARY
    )
}

pub fn known() -> [PathBuf; 3] {
    [
        PathBuf::from(SERVICE),
        PathBuf::from(POLL_SERVICE),
        PathBuf::from(TIMER),
    ]
}

pub fn items(fleet: &Fleet) -> Result<Vec<Item>> {
    let service_text = file::read_if_any(Path::new(SERVICE))?;
    let poll_text = file::read_if_any(Path::new(POLL_SERVICE))?;
    let timer_text = file::read_if_any(Path::new(TIMER))?;
    let present = service_text.is_some() || poll_text.is_some() || timer_text.is_some();
    let change = match fleet.applying {
        Applying::Automatic
            if service_text.as_deref() == Some(service().as_str())
                && poll_text.as_deref() == Some(poll_service().as_str())
                && timer_text.as_deref() == Some(TIMER_TEXT)
                && Path::new(ENABLED).exists() =>
        {
            return Ok(Vec::new());
        }
        Applying::Automatic if present => Change::Edited,
        Applying::Automatic => Change::Removed,
        Applying::Manual if present => Change::Added,
        Applying::Manual => return Ok(Vec::new()),
    };
    let mut item = Item::new(
        Kind::Service,
        change,
        TIMER_NAME,
        "applies the fleet on its own",
    )
    .noting(match fleet.applying {
        Applying::Automatic => "mothership.toml says apply = \"automatic\"",
        Applying::Manual => "mothership.toml says apply = \"manual\"",
    })
    .reverting(Machine::Applying(fleet.applying));
    item.section = Section::Fleet;
    Ok(vec![item])
}

pub fn set(applying: Applying) -> Result<()> {
    match applying {
        Applying::Automatic => {
            file::write(Path::new(SERVICE), service().as_bytes(), 0o644)?;
            file::write(Path::new(POLL_SERVICE), poll_service().as_bytes(), 0o644)?;
            file::write(Path::new(TIMER), TIMER_TEXT.as_bytes(), 0o644)?;
            cmd::root("systemctl", &["daemon-reload"])?;
            cmd::root("systemctl", &["enable", "--", TIMER_NAME])?;
            cmd::root("systemctl", &["restart", "--", TIMER_NAME])
        }
        Applying::Manual => {
            if Path::new(TIMER).exists() {
                cmd::root("systemctl", &["disable", "--now", "--", TIMER_NAME])?;
            }
            file::remove_if_found(Path::new(SERVICE))?;
            file::remove_if_found(Path::new(POLL_SERVICE))?;
            file::remove_if_found(Path::new(TIMER))?;
            cmd::root("systemctl", &["daemon-reload"])
        }
    }
}

#[derive(Serialize, Deserialize, Default, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
struct State {
    boot: String,
    remote: Option<String>,
    failed_at: Option<u64>,
    unreachable: Option<String>,
}

impl State {
    fn save(&self) -> Result<()> {
        file::write_json(Path::new(STATE), self)
    }

    fn due(&self, boot: &str, remote: Option<&str>, now: u64) -> bool {
        self.boot != boot
            || remote.is_some_and(|remote| self.remote.as_deref() != Some(remote))
            || self.failed_at.is_some_and(|at| now >= at + RETRY_AFTER)
    }
}

pub struct Due {
    state: State,
    boot: String,
    remote: Option<String>,
}

pub fn pending() -> Result<Due> {
    let state: State = file::read_json(Path::new(STATE))?;
    let boot = std::fs::read_to_string(BOOT_ID)
        .with_context(|| format!("reading {BOOT_ID}"))?
        .trim()
        .to_owned();
    Ok(Due {
        state,
        boot,
        remote: None,
    })
}

pub fn current(admin: &User) -> Result<Due> {
    let mut state: State = file::read_json(Path::new(STATE))?;
    let boot = std::fs::read_to_string(BOOT_ID)
        .with_context(|| format!("reading {BOOT_ID}"))?
        .trim()
        .to_owned();
    let remote =
        match checkout::in_checkout(admin, &["ls-remote", "--", "origin", "refs/heads/main"]) {
            Ok(listed) => {
                if state.unreachable.take().is_some() {
                    log::info("The fleet's remote answers again");
                    state.save()?;
                }
                listed.split_whitespace().next().map(str::to_owned)
            }
            Err(e) => {
                let why = format!("{e:#}");
                if state.unreachable.as_ref() != Some(&why) {
                    log::info(&format!("Can't reach the fleet's remote: {why}"));
                    state.unreachable = Some(why);
                    state.save()?;
                }
                None
            }
        };
    Ok(Due {
        state,
        boot,
        remote,
    })
}

pub fn due(admin: &User) -> Result<Option<Due>> {
    let current = current(admin)?;
    if !current
        .state
        .due(&current.boot, current.remote.as_deref(), time::now()?)
    {
        return Ok(None);
    }
    Ok(Some(current))
}

pub fn start_apply() -> Result<()> {
    cmd::root("systemctl", &["start", "--no-block", "--", SERVICE_NAME])
}

impl Due {
    pub fn set_remote(&mut self, remote: Option<String>) {
        if remote.is_some() {
            self.remote = remote;
        }
    }

    pub fn finish(mut self, applied: &Result<()>) -> Result<()> {
        self.state.boot = self.boot;
        if self.remote.is_some() {
            self.state.remote = self.remote;
        }
        self.state.failed_at = match applied {
            Ok(()) => None,
            Err(_) => Some(time::now()?),
        };
        self.state.save()
    }
}

#[cfg(test)]
#[path = "../../tests/sync/automatic.rs"]
mod tests;
