use crate::home::{chezmoi::Root, snapshot::Snapshot};
use anyhow::{Context, Result, anyhow, bail};
use similar::{Algorithm, DiffTag, capture_diff_slices};
use std::{
    collections::{BTreeMap, hash_map::RandomState},
    ffi::OsStr,
    fs,
    hash::BuildHasher,
    io::Write,
    ops::Range,
    path::Path,
};

const OPEN: &str = "{{";
const CLOSE: &str = "}}";
const SPACE: [char; 4] = [' ', '\t', '\r', '\n'];
const DELIMITERS: [&str; 2] = [
    "chezmoi:template:left-delimiter",
    "chezmoi:template:right-delimiter",
];

pub fn edit(
    root: &Root,
    snapshot: &Snapshot,
    target: &Path,
    shown: &Path,
    template: &str,
) -> Result<String> {
    let disk = machine_text(&snapshot.path(root.user(), target)?)?;
    let real = root.output(snapshot, &[OsStr::new("cat"), target.as_os_str()])?;
    edit_with(shown, template, &disk, &real, |text| {
        render(root, snapshot, text)
    })
}

pub fn edit_with<F>(
    shown: &Path,
    template: &str,
    disk: &str,
    real: &[u8],
    render: F,
) -> Result<String>
where
    F: Fn(&str) -> Result<Vec<u8>>,
{
    let shown = shown.display();
    if DELIMITERS.iter().any(|d| template.contains(d)) {
        bail!("{shown} sets its own template delimiters: edit it by hand");
    }
    let lines: Vec<&str> = template.split('\n').collect();
    let plain = plain_lines(template).with_context(|| format!("reading {shown}"))?;
    let marker = Marker::new();
    let tagged = marker.tag(&lines, &plain);
    let rendered = String::from_utf8(render(&tagged.join("\n"))?)?;
    let (text, owners) = marker.read(&tagged, &rendered);
    if text.join("\n").as_bytes() != real {
        bail!("{shown} is a template mothership can't follow line by line: edit it by hand");
    }
    let disk_lines: Vec<&str> = disk.split('\n').collect();
    let touches_actions = || {
        anyhow!(
            "{shown} is a template, and this change touches its {{{{ }}}} parts: edit it by hand"
        )
    };
    let edited = rewrite(&lines, &owners, &text, &disk_lines).ok_or_else(touches_actions)?;
    if render(&edited)? != disk.as_bytes() {
        return Err(touches_actions());
    }
    Ok(edited)
}

fn machine_text(path: &Path) -> Result<String> {
    if !fs::symlink_metadata(path)?.is_file() {
        bail!("{} isn't a regular file", path.display());
    }
    String::from_utf8(fs::read(path)?).context("the file on the machine isn't text")
}

fn render(root: &Root, snapshot: &Snapshot, template: &str) -> Result<Vec<u8>> {
    let mut file = tempfile::NamedTempFile::new()?;
    file.write_all(template.as_bytes())?;
    let args = [
        OsStr::new("execute-template"),
        OsStr::new("--file"),
        file.path().as_os_str(),
    ];
    root.output(snapshot, &args)
}

struct Action {
    start: usize,
    end: usize,
    trims_left: bool,
    trims_right: bool,
}

fn actions(text: &str) -> Result<Vec<Action>> {
    let bytes = text.as_bytes();
    let space = |at: usize| {
        bytes
            .get(at)
            .is_some_and(|b| SPACE.contains(&char::from(*b)))
    };
    let unclosed = || anyhow!("a {{{{ }}}} part doesn't close");
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(found) = text[at..].find(OPEN) {
        let start = at + found;
        let mut i = start + OPEN.len();
        let trims_left = bytes.get(i) == Some(&b'-') && space(i + 1);
        if trims_left {
            i += 2;
        }
        let close = if text[i..].starts_with("/*") {
            let ends = i + 2 + text[i + 2..].find("*/").ok_or_else(unclosed)? + 2;
            let rest = text[ends..].trim_start_matches(SPACE);
            if text[ends..].starts_with(CLOSE) {
                ends
            } else if rest.len() < text.len() - ends && rest.starts_with("-}}") {
                text.len() - rest.len() + 1
            } else {
                bail!("a {{{{/* */}}}} comment doesn't end at its }}}}");
            }
        } else {
            close_of(bytes, i).ok_or_else(unclosed)?
        };
        let trims_right = close >= i + 2 && bytes[close - 1] == b'-' && space(close - 2);
        out.push(Action {
            start,
            end: close + CLOSE.len(),
            trims_left,
            trims_right,
        });
        at = close + CLOSE.len();
    }
    Ok(out)
}

fn close_of(bytes: &[u8], from: usize) -> Option<usize> {
    let mut i = from;
    while i < bytes.len() {
        match bytes[i] {
            b'"' | b'\'' => i = quoted_end(bytes, i)?,
            b'`' => i += 1 + bytes[i + 1..].iter().position(|b| *b == b'`')?,
            b'}' if bytes.get(i + 1) == Some(&b'}') => return Some(i),
            _ => {}
        }
        i += 1;
    }
    None
}

fn quoted_end(bytes: &[u8], open: usize) -> Option<usize> {
    let quote = bytes[open];
    let mut i = open + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 1,
            b if b == quote => return Some(i),
            _ => {}
        }
        i += 1;
    }
    None
}

fn plain_lines(text: &str) -> Result<Vec<bool>> {
    let actions = actions(text)?;
    let mut start = 0;
    Ok(text
        .split('\n')
        .map(|line| {
            let (from, to) = (start, start + line.len());
            start = to + 1;
            let inside = actions.iter().any(|a| a.start <= to && a.end > from);
            let blank = line.trim_matches(SPACE).is_empty();
            !inside && !(blank && trimmed_away(text, &actions, from))
        })
        .collect())
}

fn trimmed_away(text: &str, actions: &[Action], at: usize) -> bool {
    let before = text[..at].trim_end_matches(SPACE).len();
    let after = text.len() - text[at..].trim_start_matches(SPACE).len();
    actions
        .iter()
        .any(|a| (a.trims_right && a.end == before) || (a.trims_left && a.start == after))
}

struct Marker(String);

impl Marker {
    fn new() -> Marker {
        Marker(format!("@{:016x}:", RandomState::new().hash_one(0u8)))
    }

    fn of(&self, line: usize) -> String {
        format!("{}{line}@", self.0)
    }

    fn tag(&self, lines: &[&str], plain: &[bool]) -> Vec<String> {
        lines
            .iter()
            .zip(plain)
            .enumerate()
            .map(|(n, (line, plain))| {
                if !plain {
                    return line.to_string();
                }
                let indent = line.len() - line.trim_start_matches([' ', '\t']).len();
                format!("{}{}{}", &line[..indent], self.of(n), &line[indent..])
            })
            .collect()
    }

    fn found(&self, line: &str) -> (String, Vec<usize>) {
        let mut text = String::new();
        let mut found = Vec::new();
        let mut rest = line;
        while let Some(at) = rest.find(&self.0) {
            let after = &rest[at + self.0.len()..];
            let digits = after.len() - after.trim_start_matches(|c: char| c.is_ascii_digit()).len();
            match (after[..digits].parse(), after[digits..].strip_prefix('@')) {
                (Ok(n), Some(tail)) => {
                    text.push_str(&rest[..at]);
                    found.push(n);
                    rest = tail;
                }
                _ => {
                    text.push_str(&rest[..at + self.0.len()]);
                    rest = after;
                }
            }
        }
        text.push_str(rest);
        (text, found)
    }

    fn read(&self, tagged: &[String], rendered: &str) -> (Vec<String>, Vec<Option<usize>>) {
        let lines: Vec<(String, Vec<usize>)> =
            rendered.split('\n').map(|l| self.found(l)).collect();
        let mut counts = BTreeMap::new();
        for n in lines.iter().flat_map(|(_, found)| found) {
            *counts.entry(*n).or_insert(0) += 1;
        }
        rendered
            .split('\n')
            .zip(lines)
            .map(|(raw, (text, found))| {
                let owner = match found[..] {
                    [n] if counts[&n] == 1 && tagged.get(n).is_some_and(|t| t == raw) => Some(n),
                    _ => None,
                };
                (text, owner)
            })
            .unzip()
    }
}

fn rewrite(
    template: &[&str],
    owners: &[Option<usize>],
    rendered: &[String],
    disk: &[&str],
) -> Option<String> {
    let rendered: Vec<&str> = rendered.iter().map(String::as_str).collect();
    let mut edits = Vec::new();
    for (old, new) in hunks(&rendered, disk) {
        let added = &disk[new];
        if added.iter().any(|line| line.contains(OPEN)) {
            return None;
        }
        edits.push((place(owners, old, template.len())?, added));
    }
    edits.sort_by_key(|(at, _)| (at.start, at.end));
    let mut lines = template.to_vec();
    for (at, added) in edits.into_iter().rev() {
        lines.splice(at, added.iter().copied());
    }
    Some(lines.join("\n"))
}

fn place(owners: &[Option<usize>], old: Range<usize>, len: usize) -> Option<Range<usize>> {
    if old.is_empty() {
        let after_previous = match old.start {
            0 => 0,
            at => owners[at - 1]? + 1,
        };
        let next = match owners.get(old.start) {
            Some(owner) => (*owner)?,
            None => len,
        };
        return (after_previous == next).then_some(next..next);
    }
    let first = owners[old.start]?;
    for (k, owner) in owners[old.clone()].iter().enumerate() {
        if *owner != Some(first + k) {
            return None;
        }
    }
    Some(first..first + old.len())
}

fn hunks(old: &[&str], new: &[&str]) -> Vec<(Range<usize>, Range<usize>)> {
    let mut out: Vec<(Range<usize>, Range<usize>)> = Vec::new();
    let mut open = false;
    for op in capture_diff_slices(Algorithm::Myers, old, new) {
        let (tag, o, n) = op.as_tag_tuple();
        if tag == DiffTag::Equal {
            open = false;
            continue;
        }
        match out.last_mut() {
            Some(last) if open => {
                last.0.end = o.end;
                last.1.end = n.end;
            }
            _ => out.push((o, n)),
        }
        open = true;
    }
    out
}

#[cfg(test)]
#[path = "../../tests/home/template.rs"]
mod tests;
