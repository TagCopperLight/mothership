use super::*;

#[test]
fn writes_prefs_into_user_js() {
    let dir = tempfile::TempDir::new().unwrap();
    let user_js = dir.path().join("user.js");
    fs::write(&user_js, "user_pref(\"a\",1);\nuser_pref(\"ab\", 2);\n").unwrap();
    set_pref(&user_js, "a", "3").unwrap();
    set_pref(&user_js, "c", "\"text\"").unwrap();
    assert_eq!(
        fs::read_to_string(&user_js).unwrap(),
        "user_pref(\"a\", 3);\nuser_pref(\"ab\", 2);\nuser_pref(\"c\", \"text\");\n"
    );
}

#[test]
fn encrypting_keeps_a_group_readable_file_private_and_follows_no_link() {
    let dir = tempfile::TempDir::new().unwrap();
    let outside = dir.path().join("outside");
    fs::write(&outside, "x").unwrap();
    fs::set_permissions(&outside, fs::Permissions::from_mode(0o644)).unwrap();
    let folder = dir.path().join("folder");
    fs::create_dir(&folder).unwrap();
    let file = folder.join("token");
    fs::write(&file, "x").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
    std::os::unix::fs::symlink(&outside, folder.join("link")).unwrap();
    keep_owner_only(&folder).unwrap();
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&file), 0o600);
    assert_eq!(mode(&outside), 0o644);
}

#[test]
fn writes_and_removes_dconf_ini() {
    let dir = tempfile::TempDir::new().unwrap();
    let type_dir = dir.path().join("types/workstation");
    let user_dir = type_dir.join("users/me");
    fs::create_dir_all(&user_dir).unwrap();
    fs::write(type_dir.join(crate::fleet::SYSTEM_TOML), "").unwrap();
    fs::write(user_dir.join(crate::fleet::USER_TOML), "").unwrap();
    crate::support::name_recovery(dir.path());
    let repo = crate::fleet::Repo::new(
        dir.path().to_path_buf(),
        "workstation",
        &[],
        &Default::default(),
    )
    .unwrap();
    let fleet = Fleet::of(repo, &crate::system::user::by_uid(0).unwrap());
    let member = &fleet.members[0];

    let entries = dconf::Entries::from([(
        "/org/gnome/desktop/interface/color-scheme".into(),
        "'prefer-dark'".into(),
    )]);
    set_dconf(member, &entries).unwrap();
    assert_eq!(
        fs::read_to_string(member.dconf_path()).unwrap(),
        "[org/gnome/desktop/interface]\ncolor-scheme='prefer-dark'\n"
    );

    remove_dconf(
        member,
        &["/org/gnome/desktop/interface/color-scheme".into()],
    )
    .unwrap();
    assert!(!member.dconf_path().exists());
}
