use crate::{
    system::user::User,
    util::cmd::{self, As},
};
use anyhow::{Result, bail};
use std::collections::{BTreeMap, BTreeSet};

pub const FILE: &str = "dconf.ini";

pub type Entries = BTreeMap<String, String>;

pub fn dump(user: &User) -> Result<Entries> {
    if !user.home.join(".config/dconf/user").exists() {
        return Ok(Entries::new());
    }
    parse(&cmd::stdout(As::User(user), "dconf", &["dump", "/"])?)
}

pub fn parse(text: &str) -> Result<Entries> {
    let mut entries = Entries::new();
    let mut section: Option<String> = None;
    for (i, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line_no = i + 1;
        if let Some(header) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            section = Some(parse_section(header, line_no)?);
            continue;
        }
        let Some(current) = section.as_deref() else {
            bail!("line {line_no}: key before any [section]");
        };
        let Some((key, value)) = line.split_once('=') else {
            bail!("line {line_no}: expected `key=value`");
        };
        let key = key.trim();
        let value = value.trim();
        if key.is_empty() || key.contains('/') || key.chars().any(char::is_whitespace) {
            bail!("line {line_no}: invalid dconf key `{key}`");
        }
        if value.is_empty() {
            bail!("line {line_no}: `{key}` has no value");
        }
        let full = join_key(current, key);
        if entries.insert(full.clone(), value.to_owned()).is_some() {
            bail!("line {line_no}: duplicate dconf key `{full}`");
        }
    }
    Ok(entries)
}

fn parse_section(header: &str, line_no: usize) -> Result<String> {
    if header == "/" {
        return Ok("/".into());
    }
    if header.is_empty()
        || header.starts_with('/')
        || header.ends_with('/')
        || header.contains("//")
        || header.chars().any(char::is_whitespace)
    {
        bail!("line {line_no}: invalid dconf section `[{header}]`");
    }
    Ok(format!("/{header}"))
}

pub fn join_key(section: &str, key: &str) -> String {
    match section {
        "/" => format!("/{key}"),
        _ => format!("{section}/{key}"),
    }
}

pub fn split_key(full: &str) -> Option<(&str, &str)> {
    let rest = full.strip_prefix('/')?;
    match rest.rsplit_once('/') {
        Some((dir, key)) if !dir.is_empty() && !key.is_empty() => {
            Some((&full[..dir.len() + 1], key))
        }
        None if !rest.is_empty() => Some(("/", rest)),
        _ => None,
    }
}

pub fn section_header(section: &str) -> &str {
    match section {
        "/" => "/",
        _ => section.strip_prefix('/').unwrap_or(section),
    }
}

pub fn format(entries: &Entries) -> String {
    let mut sections: BTreeMap<&str, Vec<(&str, &str)>> = BTreeMap::new();
    for (full, value) in entries {
        if let Some((section, key)) = split_key(full) {
            sections
                .entry(section)
                .or_default()
                .push((key, value.as_str()));
        }
    }
    let mut out = String::new();
    for (i, (section, keys)) in sections.into_iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out.push('[');
        out.push_str(section_header(section));
        out.push_str("]\n");
        for (key, value) in keys {
            out.push_str(key);
            out.push('=');
            out.push_str(value);
            out.push('\n');
        }
    }
    out
}

pub fn set(text: &str, updates: &Entries) -> String {
    if updates.is_empty() {
        return text.to_owned();
    }
    let mut by_section: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    for (full, value) in updates {
        if let Some((section, key)) = split_key(full) {
            by_section
                .entry(section.to_owned())
                .or_default()
                .insert(key.to_owned(), value.clone());
        }
    }

    let mut out: Vec<String> = Vec::new();
    let mut current: Option<String> = None;
    let flush = |section: &Option<String>,
                 pending: &mut BTreeMap<String, BTreeMap<String, String>>,
                 out: &mut Vec<String>| {
        let Some(name) = section.as_deref() else {
            return;
        };
        let Some(remaining) = pending.remove(name) else {
            return;
        };
        if remaining.is_empty() {
            return;
        }
        let trailing_blanks = out.iter().rev().take_while(|l| l.trim().is_empty()).count();
        let insert_at = out.len() - trailing_blanks;
        let lines = remaining
            .into_iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>();
        out.splice(insert_at..insert_at, lines);
    };

    for raw in text.lines() {
        let line = raw.trim();
        if let Some(header) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            flush(&current, &mut by_section, &mut out);
            current = parse_section(header, 0).ok();
            out.push(raw.to_owned());
            continue;
        }
        if !line.starts_with('#')
            && let Some(section) = current.as_deref()
            && let Some((key, _)) = line.split_once('=')
            && let Some(section_updates) = by_section.get_mut(section)
            && let Some(new_val) = section_updates.remove(key.trim())
        {
            out.push(format!("{}={new_val}", key.trim()));
            continue;
        }
        out.push(raw.to_owned());
    }
    flush(&current, &mut by_section, &mut out);

    for (section, keys) in by_section {
        if keys.is_empty() {
            continue;
        }
        if !out.is_empty() && !out.last().is_some_and(|l| l.trim().is_empty()) {
            out.push(String::new());
        }
        out.push(format!("[{}]", section_header(&section)));
        for (key, value) in keys {
            out.push(format!("{key}={value}"));
        }
    }

    if out.is_empty() {
        String::new()
    } else {
        out.join("\n") + "\n"
    }
}

pub fn remove(text: &str, keys: &[String]) -> String {
    let drop: BTreeSet<&str> = keys.iter().map(String::as_str).collect();
    if drop.is_empty() {
        return text.to_owned();
    }

    struct Block {
        section: Option<String>,
        lines: Vec<String>,
        has_keys: bool,
    }

    let mut blocks: Vec<Block> = Vec::new();
    let mut current = Block {
        section: None,
        lines: Vec::new(),
        has_keys: false,
    };

    for raw in text.lines() {
        let line = raw.trim();
        if let Some(header) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            blocks.push(current);
            current = Block {
                section: parse_section(header, 0).ok(),
                lines: vec![raw.to_owned()],
                has_keys: false,
            };
            continue;
        }
        if !line.starts_with('#')
            && let Some(section) = current.section.as_deref()
            && let Some((key, _)) = line.split_once('=')
        {
            let full = join_key(section, key.trim());
            if drop.contains(full.as_str()) {
                continue;
            }
            current.has_keys = true;
        }
        current.lines.push(raw.to_owned());
    }
    blocks.push(current);

    let mut out: Vec<String> = Vec::new();
    for block in blocks {
        if block.section.is_some() && !block.has_keys {
            continue;
        }
        let mut lines = block.lines;
        while lines.last().is_some_and(|l| l.trim().is_empty()) {
            lines.pop();
        }
        if lines.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push(String::new());
        }
        out.extend(lines);
    }

    if out.is_empty() {
        String::new()
    } else {
        out.join("\n") + "\n"
    }
}

#[cfg(test)]
#[path = "../../tests/home/dconf.rs"]
mod tests;
