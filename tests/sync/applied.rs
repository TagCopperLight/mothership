use super::*;

fn done(verb: &'static str, what: What) -> Done {
    Done {
        verb,
        what,
        detail: None,
    }
}

fn done_detail(verb: &'static str, what: What, detail: &str) -> Done {
    Done {
        verb,
        what,
        detail: Some(detail.into()),
    }
}

fn named(name: &str) -> What {
    What::Named(name.into())
}

fn tag() -> Option<String> {
    Some("tag".into())
}

#[test]
fn a_run_that_changes_nothing_has_no_line() {
    assert_eq!(Applied::default().line(), None);
}

#[test]
fn a_line_groups_what_changed_by_verb() {
    let mut applied = Applied::default();
    applied.updated("2.1.0".into());
    applied.push(
        None,
        done_detail(
            "changed",
            What::Counted(Noun::EtcFile),
            "/etc/psst/journal.toml",
        ),
    );
    applied.push(None, done("installed", named("psst")));
    applied.push(
        tag(),
        done_detail("changed", What::Counted(Noun::File), ".zshrc"),
    );
    applied.push(
        None,
        done_detail("changed", What::Counted(Noun::EtcFile), "/etc/hosts"),
    );
    applied.push(None, done("installed", named("git")));
    applied.push(tag(), done("joined", named("docker")));
    applied.push(
        None,
        done_detail("deleted", What::Counted(Noun::EtcFile), "/etc/old.conf"),
    );
    assert_eq!(
        applied.line().unwrap(),
        "Updated mothership to 2.1.0, changed 2 files in /etc and 1 of tag's files, \
         installed psst and git, joined docker for tag and deleted /etc/old.conf"
    );
    assert_eq!(
        applied.message().unwrap(),
        "Updated mothership to 2.1.0, changed 2 files in /etc and 1 of tag's files, \
         installed psst and git, joined docker for tag and deleted /etc/old.conf\n\n\
         Changed /etc/psst/journal.toml\n\
         tag: changed .zshrc\n\
         Changed /etc/hosts\n\
         Deleted /etc/old.conf"
    );
}

#[test]
fn one_etc_file_is_named() {
    let mut applied = Applied::default();
    applied.push(
        None,
        done_detail("changed", What::Counted(Noun::EtcFile), "/etc/hosts"),
    );
    assert_eq!(applied.line().unwrap(), "Changed /etc/hosts");
}

#[test]
fn a_users_changes_name_the_user() {
    let mut applied = Applied::default();
    applied.updated("2.9.0".into());
    applied.push(tag(), done("changed", What::Own("chezmoi config")));
    applied.push(
        Some("dev".into()),
        done("changed", What::Own("chezmoi config")),
    );
    applied.push(tag(), done("installed", named("starship")));
    applied.push(tag(), done("enabled", named("psst-desktop.service")));
    assert_eq!(
        applied.line().unwrap(),
        "Updated mothership to 2.9.0, changed tag's chezmoi config and dev's chezmoi config, \
         installed starship for tag and enabled psst-desktop.service for tag"
    );
}

#[test]
fn installs_on_the_machine_list_their_names() {
    let mut applied = Applied::default();
    applied.push(None, done("installed", named("a")));
    applied.push(None, done("installed", named("b")));
    applied.push(None, done("enabled", named("bunker.timer")));
    assert_eq!(
        applied.line().unwrap(),
        "Installed a and b and enabled bunker.timer"
    );
}

#[test]
fn a_change_said_whole_shows_once() {
    let mut applied = Applied::default();
    for _ in 0..2 {
        applied.push(None, done("turned automatic apply on", What::Whole));
    }
    assert_eq!(applied.line().unwrap(), "Turned automatic apply on");
}
