use super::*;

fn done(verb: &'static str, what: What) -> Done {
    Done { verb, what }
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
    applied.push(None, done("wrote", What::Counted("/etc file")));
    applied.push(None, done("installed", named("psst")));
    applied.push(Some("tag".into()), done("wrote", What::Counted("file")));
    applied.push(None, done("wrote", What::Counted("/etc file")));
    applied.push(None, done("installed", named("git")));
    applied.push(Some("tag".into()), done("joined", named("docker")));
    applied.push(None, done("deleted", What::Counted("/etc file")));
    assert_eq!(
        applied.line().unwrap(),
        "Updated mothership to 2.1.0; wrote 2 /etc files; installed psst, git; deleted 1 /etc file. \
         For tag: wrote 1 file; joined docker"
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
