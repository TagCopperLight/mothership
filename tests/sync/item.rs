use super::*;
use crate::{secrets::Storage, support::in_section, sync::item::Item, sync::revert};

#[test]
fn a_fleet_secret_is_not_guessed_again() {
    let item = Item::new(Kind::Etc, Change::Edited, "/etc/x", "edited")
        .guessing(Path::new("/etc/x"))
        .secret(Secret::Fleet);
    assert!(item.guess.is_none());
    assert_eq!(item.secret, Secret::Fleet);
}

#[test]
fn a_token_is_added_encrypted_and_a_guess_keeps_both_choices() {
    let storage = |secret| {
        let item = Item::new(Kind::Home, Change::Added, "x", "new")
            .with(Add::Track {
                path: "/x".into(),
                storage: Storage::Clear,
            })
            .secret(secret);
        match item.add {
            Adding::Offered(Add::Track { storage, .. }) => storage,
            _ => panic!("the add went away"),
        }
    };
    assert_eq!(storage(Secret::Token), Storage::Encrypted);
    assert_eq!(storage(Secret::Guessed), Storage::Clear);
}

#[test]
fn the_sign_shows_what_the_machine_gained_or_what_apply_brings_it() {
    let installed = Item::plain(Kind::Package, Change::Added, "htop")
        .reverting(revert::Machine::Uninstall("htop".into()));
    assert_eq!(installed.mark(), Mark::Gained);
    assert_eq!(installed.beyond_sign(), None);
    assert_eq!(installed.verb(), "installed");
    let dropped = in_section(installed, Section::Fleet);
    assert_eq!(dropped.mark(), Mark::Lost);
    assert_eq!(dropped.beyond_sign(), None);
    assert_eq!(dropped.verb(), "uninstall");
}

#[test]
fn the_fleet_writing_a_file_says_whether_it_creates_changes_or_deletes_it() {
    let file = |change| {
        let revert = revert::User::ApplyFile {
            path: "/home/me/x".into(),
            edited: false,
        };
        let item = Item::new(Kind::File, change, "~/x", "").reverting(revert);
        in_section(item, Section::Fleet)
    };
    assert_eq!(file(Change::Removed).verb(), "create");
    assert_eq!(file(Change::Edited).verb(), "update");
    assert_eq!(file(Change::Added).verb(), "delete");
    assert_eq!(file(Change::Added).mark(), Mark::Lost);
}

#[test]
fn problems_need_attention_and_changes_start_on_the_machine() {
    let section = |change| Item::new(Kind::Home, change, "x", "").section;
    assert_eq!(section(Change::Unreadable), Section::Attention);
    assert_eq!(section(Change::Edited), Section::Machine);
}

#[test]
fn part_of_a_folder_ignores_and_deletes_its_own_files() {
    let file = |path: &str| {
        Item::new(Kind::Etc, Change::Added, path, "new").reverting(revert::Etc::Delete(path.into()))
    };
    let folder = |whole| {
        Item::new(Kind::Etc, Change::Added, "/etc/vpn", "new")
            .reverting(revert::Etc::Delete("/etc/vpn".into()))
            .holding(vec![file("/etc/vpn/a"), file("/etc/vpn/b")], whole)
    };
    let subjects = |item: &Item| -> Vec<String> {
        item.reverts()
            .iter()
            .map(|(subject, _)| subject.to_string())
            .collect()
    };
    assert_eq!(folder(true).ignore_lines(), ["etc /etc/vpn"]);
    assert_eq!(subjects(&folder(true)), ["/etc/vpn"]);
    assert_eq!(
        folder(false).ignore_lines(),
        ["etc /etc/vpn/a", "etc /etc/vpn/b"]
    );
    assert_eq!(subjects(&folder(false)), ["/etc/vpn/a", "/etc/vpn/b"]);
}

#[test]
fn a_whole_folder_without_its_own_revert_ignores_as_a_folder_and_reverts_each_file() {
    let file = |path: &str| {
        Item::new(Kind::Etc, Change::Removed, path, "deleted")
            .reverting(revert::Etc::Write(path.into()))
    };
    let folder = Item::new(Kind::Etc, Change::Removed, "/etc/app", "deleted")
        .holding(vec![file("/etc/app/a"), file("/etc/app/b")], true);
    let subjects: Vec<&str> = folder
        .reverts()
        .iter()
        .map(|(subject, _)| *subject)
        .collect();
    assert_eq!(folder.ignore_lines(), ["etc /etc/app"]);
    assert_eq!(subjects, ["/etc/app/a", "/etc/app/b"]);
}

#[test]
fn a_row_says_only_what_its_sign_cannot() {
    let shell = Item::new(Kind::Account, Change::Edited, "shell /bin/sh", "changed")
        .reverting(revert::User::Shell("/usr/bin/fish".into()));
    assert_eq!(shell.beyond_sign().as_deref(), Some("changed"));
    let shell = in_section(shell, Section::Fleet);
    assert_eq!(
        shell.beyond_sign().as_deref(),
        Some("make /usr/bin/fish the login shell")
    );
}
