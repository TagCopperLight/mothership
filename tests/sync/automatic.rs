use super::*;

fn applied(remote: &str) -> State {
    State {
        boot: "boot-1".into(),
        remote: Some(remote.into()),
        ..State::default()
    }
}

#[test]
fn applies_once_per_remote_commit() {
    let state = applied("aaa");
    assert!(!state.due("boot-1", Some("aaa"), 100));
    assert!(state.due("boot-1", Some("bbb"), 100));
}

#[test]
fn an_unreachable_remote_waits() {
    assert!(!applied("aaa").due("boot-1", None, 100));
}

#[test]
fn applies_after_each_start() {
    assert!(applied("aaa").due("boot-2", None, 100));
    assert!(State::default().due("boot-1", None, 100));
}

#[test]
fn retries_a_failed_apply_after_an_hour() {
    let state = State {
        failed_at: Some(1000),
        ..applied("aaa")
    };
    assert!(!state.due("boot-1", Some("aaa"), 1000 + RETRY_AFTER - 1));
    assert!(state.due("boot-1", Some("aaa"), 1000 + RETRY_AFTER));
}

#[test]
fn timer_triggers_poll_which_starts_apply() {
    assert!(TIMER_TEXT.contains("Unit=mothership-poll.service\n"));
    assert!(poll_service().contains("poll --trigger\n"));
    assert!(service().contains("poll --apply\n"));
    assert!(known().contains(&PathBuf::from(POLL_SERVICE)));
}
