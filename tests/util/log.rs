use super::*;

#[test]
fn an_entry_carries_the_level_and_topic_as_fields() {
    let entry = entry(Level::Warn, Some("probe/majors/x"), "x 2 is out");
    assert_eq!(
        String::from_utf8(entry).unwrap(),
        "PRIORITY=4\nSYSLOG_IDENTIFIER=mothership\nMESSAGE=x 2 is out\nMOTHERSHIP_TOPIC=probe/majors/x\n"
    );
}

#[test]
fn a_value_with_a_line_break_goes_with_its_length() {
    let entry = entry(Level::Error, None, "a\nb");
    let message = [b"MESSAGE\n".as_slice(), &3u64.to_le_bytes(), b"a\nb\n"].concat();
    assert!(entry.ends_with(&message));
}
