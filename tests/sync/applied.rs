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

#[test]
fn a_run_that_changes_nothing_has_no_line() {
    assert_eq!(Applied::default().line(), None);
}

#[test]
fn a_line_lists_the_update_then_the_machine_then_each_user() {
    let mut applied = Applied::default();
    applied.updated("2.1.0".into());
    applied.push(
        None,
        done_detail(
            "wrote",
            What::Counted("/etc file"),
            "/etc/psst/journal.toml",
        ),
    );
    applied.push(None, done("installed", named("psst")));
    applied.push(
        Some("tag".into()),
        done_detail("wrote", What::Counted("file"), ".zshrc"),
    );
    applied.push(
        None,
        done_detail("wrote", What::Counted("/etc file"), "/etc/hosts"),
    );
    applied.push(None, done("installed", named("git")));
    applied.push(Some("tag".into()), done("joined", named("docker")));
    applied.push(
        None,
        done_detail("deleted", What::Counted("/etc file"), "/etc/old.conf"),
    );
    assert_eq!(
        applied.line().unwrap(),
        "Updated mothership to 2.1.0; wrote 2 /etc files; installed psst, git; deleted 1 /etc file. \
         For tag: wrote 1 file; joined docker"
    );
    assert_eq!(
        applied.message().unwrap(),
        "Updated mothership to 2.1.0; wrote 2 /etc files; installed psst, git; deleted 1 /etc file. \
         For tag: wrote 1 file; joined docker\n\n\
         Wrote /etc/psst/journal.toml\n\
         tag: wrote .zshrc\n\
         Wrote /etc/hosts\n\
         Deleted /etc/old.conf"
    );
}

#[test]
fn a_change_said_whole_shows_once() {
    let mut applied = Applied::default();
    for _ in 0..2 {
        applied.push(Some("dev".into()), done("wrote the config", What::Whole));
    }
    assert_eq!(applied.line().unwrap(), "For dev: wrote the config");
}
