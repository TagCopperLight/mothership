use crate::util::file;
use anyhow::Result;
use std::path::Path;

const COMMANDS: [(&str, &str, &str); 11] = [
    ("scan", " [--json]", "show what differs from the fleet"),
    (
        "review",
        " [--answers <file>]",
        "go through this machine's changes",
    ),
    ("apply", "", "bring in the fleet's changes"),
    (
        "commit",
        " <message>",
        "sign and push your edits in the fleet's folder",
    ),
    ("recovery", "", "replace the fleet's recovery key"),
    (
        "trust",
        " <host> <type> <key>...",
        "let a machine in, with its --option and keys",
    ),
    ("retire", " <host>", "remove a machine's keys"),
    (
        "secret",
        " <service>... <name>",
        "encrypt a secret for one or more services",
    ),
    (
        "credential",
        " <host>",
        "encrypt the token for a host's private sources",
    ),
    (
        "install",
        " [options]",
        "set up this machine from the fleet",
    ),
    ("version", "", "print mothership's version"),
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

pub fn text() -> String {
    let width = COMMANDS
        .iter()
        .map(|(name, args, _)| name.len() + args.len())
        .max()
        .unwrap_or(0);
    let mut text = String::from("usage: sudo mothership <command>\n");
    for (name, args, about) in COMMANDS {
        text.push_str(&format!("  {:width$}  {about}\n", format!("{name}{args}")));
    }
    text.push_str("`mothership install --help` lists install's options.");
    text
}

pub fn of(name: &str) -> String {
    let (_, args, _) = COMMANDS
        .iter()
        .find(|(command, ..)| *command == name)
        .expect("only a known command has the wrong arguments");
    format!("sudo mothership {name}{args}")
}

pub fn install() -> String {
    let mut text = String::from("usage: sudo mothership install [options]\n");
    text.push_str("Each option answers one of install's questions:\n");
    for (flag, value) in INSTALL_FLAGS {
        match value.is_empty() {
            true => text.push_str(&format!("  --{flag}\n")),
            false => text.push_str(&format!("  --{flag} {value}\n")),
        }
    }
    text.push_str(
        "--option repeats, and --timezone, --disk and --layout work only from the Arch ISO.",
    );
    text
}

pub fn fish() -> String {
    let mut lines = vec!["complete -c mothership -f".to_owned()];
    for (name, _, about) in COMMANDS {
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
