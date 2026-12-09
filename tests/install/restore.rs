use super::*;
use tempfile::TempDir;

#[test]
fn pending_marker_tracks_whether_restore_is_due() {
    let dir = TempDir::new().unwrap();
    let marker = dir.path().join("nested/restore-pending");
    assert!(!marker.exists());
    mark_pending_at(&marker).unwrap();
    assert!(marker.exists());
    clear_pending_at(&marker).unwrap();
    assert!(!marker.exists());
    clear_pending_at(&marker).unwrap();
}

#[test]
fn bunker_timers_are_recognised() {
    assert!(is_bunker_timer("bunker.timer"));
    assert!(is_bunker_timer("bunker-maintain.timer"));
    assert!(!is_bunker_timer("bunker.service"));
    assert!(!is_bunker_timer("sshd.service"));
    assert!(!is_bunker_timer("other.timer"));
}
