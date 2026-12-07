use super::*;
use std::os::unix::fs::symlink;

#[test]
fn finds_the_links_into_a_tool_folder() {
    let dir = tempfile::TempDir::new().unwrap();
    let bin = dir.path().join("bin");
    let tools = dir.path().join("uv/tools");
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir_all(tools.join("optlog/bin")).unwrap();
    symlink(tools.join("optlog/bin/optlog"), bin.join("optlog")).unwrap();
    symlink("/usr/bin/true", bin.join("other")).unwrap();
    fs::write(bin.join("script"), "").unwrap();
    assert_eq!(links_into(&bin, &tools).unwrap(), [bin.join("optlog")]);
}

#[test]
fn tells_a_compiled_program_from_a_script_or_a_link() {
    let dir = tempfile::TempDir::new().unwrap();
    let program = dir.path().join("program");
    let script = dir.path().join("script");
    let link = dir.path().join("link");
    fs::write(&program, b"\x7fELF\x02\x01").unwrap();
    fs::write(&script, "#!/bin/sh\n").unwrap();
    symlink(&program, &link).unwrap();
    assert!(compiled(&program).unwrap());
    assert!(!compiled(&script).unwrap());
    assert!(!compiled(&link).unwrap());
}

#[test]
fn only_the_same_path_with_the_same_content_matches() {
    let found = |i: usize, subject: &str, content: &str| (i, subject.into(), content.into());
    let groups = matching(vec![
        found(0, "~/.x", "a"),
        found(1, "~/.x", "a"),
        found(2, "~/.x", "b"),
        found(3, "~/.y", "a"),
        found(4, "~/.z", "c"),
        found(5, "~/.z", "c"),
        found(6, "~/.z", "c"),
    ]);
    assert_eq!(groups, [vec![0, 1], vec![4, 5, 6]]);
}

#[test]
fn a_new_file_in_two_homes_offers_to_share_it_with_the_other() {
    let dir = tempfile::TempDir::new().unwrap();
    let home = dir.path().join("home");
    fs::create_dir_all(home.join(".config/app")).unwrap();
    fs::write(home.join(".config/app/conf"), "same").unwrap();
    fs::write(home.join(".alone"), "x").unwrap();
    let fleet_dir = dir.path().join("fleet");
    for user in ["dev", "me"] {
        let user_dir = fleet_dir.join("types/workstation/users").join(user);
        fs::create_dir_all(user_dir.join("home")).unwrap();
        fs::write(user_dir.join("user.toml"), "").unwrap();
    }
    crate::support::name_recovery(&fleet_dir);
    fs::write(fleet_dir.join("types/workstation/system.toml"), "").unwrap();
    let repo = crate::fleet::Repo::new(fleet_dir, "workstation", &[], &Default::default()).unwrap();
    let mut user = crate::support::current_user();
    user.home = home.clone();
    let fleet = Fleet::of(repo, &user);
    let new = |member: usize, rel: &str| {
        let path = home.join(rel);
        let mut item =
            Item::new(Kind::Home, Change::Added, user.tilde(&path), "new").with(Add::Track {
                path,
                storage: Storage::Clear,
            });
        item.member = Some(member);
        item
    };
    let mut items = vec![
        new(0, ".config/app"),
        new(1, ".config/app"),
        new(0, ".alone"),
        new(1, ".alone"),
        new(1, ".config/app/conf"),
    ];
    offer_sharing(&fleet, &mut items).unwrap();
    let shared_with = |item: &Item| match &item.share {
        Some(Add::Share { users, .. }) => users.clone(),
        _ => Vec::new(),
    };
    assert_eq!(shared_with(&items[0]), ["me"]);
    assert_eq!(shared_with(&items[1]), ["dev"]);
    assert_eq!(shared_with(&items[2]), ["me"]);
    assert!(items[4].share.is_none());
}
