use crate::sync::item::{Adding, Change, Item, Section};
use crate::sync::kind::Kind;
use crate::sync::revert;
use crate::{
    fleet::edit::Add,
    fleet::{Fleet, Member},
    home::{dconf, pref},
    sync::preview::Preview,
    system::user::User,
    util::style,
};
use anyhow::Result;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

pub fn scan_dconf(member: &Member) -> Result<Vec<Item>> {
    if member.dconf.is_empty() && !member.user().home.join(".config/dconf/user").exists() {
        return Ok(Vec::new());
    }
    let actual = dconf::dump(member.user())?;
    Ok(diff_dconf(&member.dconf, &actual))
}

pub fn diff_dconf(wanted: &dconf::Entries, actual: &dconf::Entries) -> Vec<Item> {
    let mut items = Vec::new();
    for (key, wanted_val) in wanted {
        match actual.get(key) {
            None => items.push(
                Item::new(Kind::Dconf, Change::Removed, key, "not set")
                    .noting(format!("= {wanted_val}"))
                    .with(Add::RemoveDconf(vec![key.clone()]))
                    .reverting(revert::User::WriteDconf {
                        key: key.clone(),
                        value: wanted_val.clone(),
                        actual: None,
                    }),
            ),
            Some(actual_val) if actual_val != wanted_val => items.push(
                Item::new(Kind::Dconf, Change::Edited, key, "changed")
                    .noting(format!("{wanted_val} → {actual_val}"))
                    .with(Add::SetDconf(BTreeMap::from([(
                        key.clone(),
                        actual_val.clone(),
                    )])))
                    .reverting(revert::User::WriteDconf {
                        key: key.clone(),
                        value: wanted_val.clone(),
                        actual: Some(actual_val.clone()),
                    }),
            ),
            Some(_) => {}
        }
    }
    for (key, actual_val) in actual {
        if wanted.contains_key(key) {
            continue;
        }
        items.push(
            Item::new(Kind::Dconf, Change::Added, key, "set")
                .noting(format!("= {actual_val}"))
                .with(Add::SetDconf(BTreeMap::from([(
                    key.clone(),
                    actual_val.clone(),
                )])))
                .reverting(revert::User::ResetDconf {
                    key: key.clone(),
                    actual: actual_val.clone(),
                }),
        );
    }
    items
}

pub fn collapse_dconf(fleet: &Fleet, items: &mut Vec<Item>) {
    let mut tracked_sections: BTreeSet<(usize, String)> = BTreeSet::new();
    for (i, member) in fleet.members.iter().enumerate() {
        for key in member.dconf.keys() {
            if let Some((section, _)) = dconf::split_key(key) {
                tracked_sections.insert((i, section.to_owned()));
            }
        }
    }

    let mut groups: BTreeMap<(usize, String), Vec<usize>> = BTreeMap::new();
    let mut blocked: BTreeSet<(usize, String)> = BTreeSet::new();
    for (idx, item) in items.iter().enumerate() {
        if item.kind != Kind::Dconf {
            continue;
        }
        let Some(member_idx) = item.member else {
            continue;
        };
        let Some((section, _)) = dconf::split_key(&item.subject) else {
            continue;
        };
        let group_key = (member_idx, section.to_owned());
        if item.change != Change::Added || item.section != Section::Machine {
            blocked.insert(group_key);
            continue;
        }
        groups.entry(group_key).or_default().push(idx);
    }

    let mut collapse_indices: BTreeSet<usize> = BTreeSet::new();
    let mut collapsed_groups: Vec<(usize, String, Vec<usize>)> = Vec::new();
    for ((member_idx, section), indices) in groups {
        if indices.len() <= 1
            || blocked.contains(&(member_idx, section.clone()))
            || tracked_sections.contains(&(member_idx, section.clone()))
        {
            continue;
        }
        let member = &fleet.members[member_idx];
        let section_ignored = member.ignore.matches(Kind::Dconf, &section);
        let child_ignored = indices
            .iter()
            .any(|&idx| member.ignore.matches(Kind::Dconf, &items[idx].subject));
        if !section_ignored && child_ignored {
            continue;
        }
        collapse_indices.extend(&indices);
        collapsed_groups.push((member_idx, section, indices));
    }

    if collapse_indices.is_empty() {
        return;
    }

    let mut slots: Vec<Option<Item>> = items.drain(..).map(Some).collect();
    for (idx, slot) in slots.iter_mut().enumerate() {
        if !collapse_indices.contains(&idx)
            && let Some(item) = slot.take()
        {
            items.push(item);
        }
    }

    for (member_idx, section, indices) in collapsed_groups {
        let mut children: Vec<Item> = indices
            .into_iter()
            .filter_map(|idx| slots[idx].take())
            .collect();
        children.sort_by(|a, b| a.subject.cmp(&b.subject));
        let mut entries = dconf::Entries::new();
        let mut preview = Vec::with_capacity(children.len());
        for child in &children {
            if let Adding::Offered(Add::SetDconf(map)) = &child.add {
                for (k, v) in map {
                    entries.insert(k.clone(), v.clone());
                    if let Some((_, name)) = dconf::split_key(k) {
                        preview.push(format!("{name}={v}"));
                    }
                }
            }
        }
        let keys = style::count(children.len(), "key");
        let mut item = Item::new(Kind::Dconf, Change::Added, &section, "set")
            .noting(keys)
            .with(Add::SetDconf(entries))
            .showing(Preview::Dconf(preview))
            .holding_keys(children, true);
        item.member = Some(member_idx);
        items.push(item);
    }
}

pub fn scan_prefs(member: &Member, managed: &[PathBuf]) -> Result<Vec<Item>> {
    let mut items = Vec::new();
    for user_js in managed.iter().filter(|path| path.ends_with("user.js")) {
        items.extend(prefs(member.user(), user_js)?);
    }
    Ok(items)
}

fn prefs(user: &User, user_js: &Path) -> Result<Vec<Item>> {
    let prefs_js = user_js.with_file_name("prefs.js");
    let (wanted, actual) = user.with_rights(|| {
        let wanted = crate::util::file::read(user_js)?
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
        let actual = match wanted {
            Some(_) => crate::util::file::read(&prefs_js)?
                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned()),
            None => None,
        };
        Ok((wanted, actual))
    })?;
    let (Some(wanted), Some(actual)) = (wanted, actual) else {
        return Ok(Vec::new());
    };
    let (wanted, actual) = (pref::parse(&wanted), pref::parse(&actual));
    Ok(actual
        .iter()
        .filter_map(|(key, value)| {
            let (change, detail, note) = match wanted.get(key) {
                None => (Change::Added, "set in the app", format!("= {value}")),
                Some(w) if w != value => (
                    Change::Edited,
                    "changed in the app",
                    format!("{w} → {value}, user.js resets it"),
                ),
                Some(_) => return None,
            };
            Some(
                Item::new(Kind::Pref, change, key, detail)
                    .noting(note)
                    .with(Add::Pref {
                        user_js: user_js.to_path_buf(),
                        key: key.clone(),
                        value: value.clone(),
                    }),
            )
        })
        .collect())
}

#[cfg(test)]
#[path = "../../../tests/sync/scan/settings.rs"]
mod tests;
