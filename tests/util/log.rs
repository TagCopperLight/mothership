use super::*;

#[test]
fn an_entry_carries_the_level_and_topic_as_fields() {
    let topic = Topic {
        source: Source::Mothership,
        key: "services/x",
    };
    let entry = entry(Level::Warn, Some(topic), "Started");
    assert_eq!(
        String::from_utf8(entry).unwrap(),
        "PRIORITY=4\nSYSLOG_IDENTIFIER=mothership\nMESSAGE=Started\nMOTHERSHIP_TOPIC=services/x\n"
    );
}

#[test]
fn the_probe_writes_its_topics_under_its_own_identifier() {
    let topic = Topic {
        source: Source::Probe,
        key: "updates",
    };
    let entry = String::from_utf8(entry(Level::Info, Some(topic), "New version: x 2")).unwrap();
    assert!(entry.contains("SYSLOG_IDENTIFIER=mothership-probe\n"));
    assert!(entry.ends_with("MOTHERSHIP_TOPIC=updates\n"));
}

#[test]
fn a_value_with_a_line_break_goes_with_its_length() {
    let entry = entry(Level::Error, None, "a\nb");
    let message = [b"MESSAGE\n".as_slice(), &3u64.to_le_bytes(), b"a\nb\n"].concat();
    assert!(entry.ends_with(&message));
}

#[test]
fn a_terminal_line_names_its_topic() {
    let topic = Topic {
        source: Source::Mothership,
        key: "services/x",
    };
    assert_eq!(shown(Some(topic), "Started"), "services/x: Started");
    assert_eq!(shown(None, "Started"), "Started");
}
