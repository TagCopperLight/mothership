use super::*;
use crate::sync::item::Section;
use std::fs;
use tempfile::TempDir;

#[test]
fn a_browser_that_never_started_has_no_prefs_to_report() {
    let dir = tempfile::tempdir().unwrap();
    let user_js = dir.path().join("user.js");
    fs::write(&user_js, "user_pref(\"a\", 1);\n").unwrap();
    let me = crate::support::current_user();
    assert!(prefs(&me, &user_js).unwrap().is_empty());
}

fn map(pairs: &[(&str, &str)]) -> dconf::Entries {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

#[test]
fn diff_dconf_reports_added_edited_and_removed_keys() {
    let wanted = map(&[
        ("/org/gnome/desktop/interface/color-scheme", "'prefer-dark'"),
        ("/org/gnome/desktop/interface/font-name", "'Cantarell 11'"),
        ("/org/gnome/shell/enabled-extensions", "[]"),
    ]);
    let actual = map(&[
        ("/org/gnome/desktop/interface/color-scheme", "'prefer-dark'"),
        ("/org/gnome/desktop/interface/font-name", "'Inter 10'"),
        ("/org/gnome/desktop/interface/clock-show-weekday", "true"),
    ]);
    let items = diff_dconf(&wanted, &actual);
    let summary: Vec<(&str, Change)> = items
        .iter()
        .map(|item| (item.subject.as_str(), item.change))
        .collect();
    assert_eq!(
        summary,
        vec![
            ("/org/gnome/desktop/interface/font-name", Change::Edited),
            ("/org/gnome/shell/enabled-extensions", Change::Removed),
            (
                "/org/gnome/desktop/interface/clock-show-weekday",
                Change::Added
            ),
        ]
    );
}

fn fleet_with(dconf_ini: Option<&str>, ignore: Option<&str>) -> (TempDir, Fleet) {
    let dir = TempDir::new().unwrap();
    let type_dir = dir.path().join("types/workstation");
    let user_dir = type_dir.join("users/me");
    fs::create_dir_all(&user_dir).unwrap();
    fs::write(type_dir.join(crate::fleet::SYSTEM_TOML), "").unwrap();
    fs::write(user_dir.join(crate::fleet::USER_TOML), "").unwrap();
    if let Some(dconf_ini) = dconf_ini {
        fs::write(user_dir.join(dconf::FILE), dconf_ini).unwrap();
    }
    if let Some(ignore) = ignore {
        fs::write(user_dir.join("ignore.txt"), ignore).unwrap();
    }
    crate::support::name_recovery(dir.path());
    let repo = crate::fleet::Repo::new(
        dir.path().to_path_buf(),
        "workstation",
        &[],
        &Default::default(),
    )
    .unwrap();
    let fleet = Fleet::of(repo, &crate::system::user::by_uid(0).unwrap());
    (dir, fleet)
}

#[test]
fn collapse_dconf_groups_untracked_sections_and_leaves_mixed_or_single_keys() {
    let (_dir, fleet) = fleet_with(
        Some("[org/gnome/tracked]\nk1=true\n"),
        Some("dconf /org/gnome/partial/ignored\n"),
    );
    let actual = map(&[
        ("/org/gnome/clean/a", "1"),
        ("/org/gnome/clean/b", "2"),
        ("/org/gnome/single/only", "true"),
        ("/org/gnome/tracked/k1", "true"),
        ("/org/gnome/tracked/k2", "false"),
        ("/org/gnome/tracked/k3", "false"),
        ("/org/gnome/partial/ignored", "1"),
        ("/org/gnome/partial/kept", "2"),
        ("/org/gnome/dropped/from-fleet", "1"),
        ("/org/gnome/dropped/local", "2"),
    ]);
    let mut items = diff_dconf(&fleet.members[0].dconf, &actual);
    for item in &mut items {
        item.member = Some(0);
        if item.subject == "/org/gnome/dropped/from-fleet" {
            item.section = Section::Fleet;
        }
    }
    collapse_dconf(&fleet, &mut items);

    let mut subjects: Vec<&str> = items.iter().map(|i| i.subject.as_str()).collect();
    subjects.sort();
    assert_eq!(
        subjects,
        vec![
            "/org/gnome/clean",
            "/org/gnome/dropped/from-fleet",
            "/org/gnome/dropped/local",
            "/org/gnome/partial/ignored",
            "/org/gnome/partial/kept",
            "/org/gnome/single/only",
            "/org/gnome/tracked/k2",
            "/org/gnome/tracked/k3",
        ]
    );
    let clean = items
        .iter()
        .find(|i| i.subject == "/org/gnome/clean")
        .unwrap();
    let folder = clean.folder.as_ref().unwrap();
    assert_eq!(folder.noun, "key");
    assert_eq!(folder.files.len(), 2);
    assert_eq!(clean.reverts().len(), 2);
}
