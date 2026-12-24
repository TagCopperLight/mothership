use super::*;

#[test]
fn a_duration_keeps_its_two_largest_units() {
    let shown = |seconds| lasted(Duration::from_secs(seconds));
    assert_eq!(shown(54), "54s");
    assert_eq!(shown(78), "1m 18s");
    assert_eq!(shown(3720), "1h 2m");
}
