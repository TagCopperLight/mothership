use crate::util::{
    file,
    style::{self, Paint, Style},
};
use anyhow::Result;
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Group {
    Machine,
    Fleet,
}

impl Group {
    const ALL: [Group; 2] = [Group::Machine, Group::Fleet];

    fn title(self) -> &'static str {
        match self {
            Group::Machine => "This machine",
            Group::Fleet => "The fleet",
        }
    }
}

struct Command {
    group: Option<Group>,
    name: &'static str,
    args: &'static str,
    about: &'static str,
}

const fn command(
    group: Option<Group>,
    name: &'static str,
    args: &'static str,
    about: &'static str,
) -> Command {
    Command {
        group,
        name,
        args,
        about,
    }
}

const MACHINE: Option<Group> = Some(Group::Machine);
const FLEET: Option<Group> = Some(Group::Fleet);

const COMMANDS: [Command; 11] = [
    command(MACHINE, "scan", "", "show what differs from the fleet"),
    command(MACHINE, "review", "", "settle what changed on this machine"),
    command(MACHINE, "apply", "", "bring in the fleet's changes"),
    command(
        MACHINE,
        "install",
        "[options]",
        "set it up from the fleet, see install --help",
    ),
    command(FLEET, "commit", "<message>", "sign and push your edits"),
    command(
        FLEET,
        "secret",
        "<service>... <name>",
        "encrypt a secret for one or more services",
    ),
    command(
        FLEET,
        "credential",
        "<host>",
        "encrypt the token for a host's private sources",
    ),
    command(FLEET, "trust", "<host> <type> <key>...", "let a machine in"),
    command(FLEET, "retire", "<host>", "remove a machine's keys"),
    command(FLEET, "recovery", "", "replace the recovery key"),
    command(None, "version", "", "print mothership's version"),
];

pub const INSTALL_FLAGS: [(&str, &str); 10] = [
    ("fleet", "<url>"),
    ("type", "<type>"),
    ("option", "<option>"),
    ("hostname", "<name>"),
    ("admin", "<user>"),
    ("remove-unlisted", "yes|no"),
    ("skip-restore", ""),
    ("timezone", "<zone>"),
    ("disk", "<disk>"),
    ("layout", "wipe|beside"),
];

const FISH: &str = "/usr/share/fish/vendor_completions.d/mothership.fish";

pub fn text(style: Style) -> String {
    let width = COMMANDS.iter().map(|c| c.name.len() + 1 + c.args.len());
    let width = width.max().unwrap_or(0);
    let mut lines = vec![heading("sudo mothership", "<command>", style)];
    for group in Group::ALL {
        lines.push(String::new());
        lines.push(style.paint(group.title(), &[Paint::Bold, Paint::Cyan]));
        for command in COMMANDS.iter().filter(|c| c.group == Some(group)) {
            let shown = heading(command.name, command.args, style);
            lines.push(format!(
                "  {}  {}",
                style::pad(&shown, width),
                command.about
            ));
        }
    }
    lines.join("\n")
}

fn heading(name: &str, args: &str, style: Style) -> String {
    let args = style.paint(args, &[Paint::Dim]);
    format!("{} {args}", style.paint(name, &[Paint::Bold]))
}

pub fn of(name: &str) -> String {
    let args = match name {
        "scan" => "[--json]",
        "review" => "[--answers <file>]",
        _ => {
            COMMANDS
                .iter()
                .find(|command| command.name == name)
                .expect("only a known command has the wrong arguments")
                .args
        }
    };
    format!("sudo mothership {name} {args}")
        .trim_end()
        .to_owned()
}

pub fn install(style: Style) -> String {
    let mut lines = vec![
        heading("sudo mothership install", "[options]", style),
        String::new(),
        "Each option answers one of install's questions:".to_owned(),
    ];
    for (flag, value) in INSTALL_FLAGS {
        let line = format!("  {}", heading(&format!("--{flag}"), value, style));
        lines.push(line.trim_end().to_owned());
    }
    lines.push(String::new());
    lines.push(
        "--option repeats, and --timezone, --disk and --layout work only from the Arch ISO."
            .to_owned(),
    );
    lines.join("\n")
}

pub fn fish() -> String {
    let mut lines = vec!["complete -c mothership -f".to_owned()];
    for Command { name, about, .. } in COMMANDS {
        lines.push(format!(
            "complete -c mothership -n __fish_use_subcommand -a {name} -d {}",
            quoted(about)
        ));
    }
    for (flag, value) in INSTALL_FLAGS {
        let arg = match value {
            "" => String::new(),
            v if v.contains('|') => format!(" -x -a {}", quoted(&v.replace('|', " "))),
            _ => " -x".to_owned(),
        };
        lines.push(format!(
            "complete -c mothership -n '__fish_seen_subcommand_from install' -l {flag}{arg}"
        ));
    }
    lines.join("\n") + "\n"
}

fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\\', "\\\\").replace('\'', "\\'"))
}

pub fn keep_completion() -> Result<()> {
    let path = Path::new(FISH);
    if !Path::new("/usr/share/fish").is_dir()
        || file::read_if_any(path)?.as_deref() == Some(fish().as_str())
    {
        return Ok(());
    }
    std::fs::create_dir_all(path.parent().expect("the completion has a folder"))?;
    file::write(path, fish().as_bytes(), 0o644)
}

#[cfg(test)]
#[path = "../tests/usage.rs"]
mod tests;
