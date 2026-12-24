use super::*;
use crate::support::PLAIN;
use anyhow::anyhow;

fn block(rows: Vec<Row>) -> Block {
    Block {
        title: "Changed",
        paint: Paint::Yellow,
        rows,
    }
}

#[test]
fn a_label_shows_once_and_notes_line_up_across_blocks() {
    let blocks = [
        block(vec![
            Row::marked("packages", Mark::Gained, "beta").noting("An app"),
            Row::marked("packages", Mark::Lost, "gamma"),
        ]),
        block(Vec::new()),
        block(vec![
            Row::marked("files", Mark::Changed, "/etc/fleet.conf").saying("restored", None),
        ]),
    ];
    assert_eq!(
        lines(&blocks, PLAIN, None),
        [
            "Changed",
            "  packages   + beta             An app",
            "             - gamma",
            "",
            "Changed",
            "  files      ~ /etc/fleet.conf  restored",
        ]
    );
}

#[test]
fn a_long_name_leaves_the_other_notes_where_they_are() {
    let long = "/etc/".to_owned() + &"x".repeat(60);
    let rows = lines(
        &[block(vec![
            Row::marked("files", Mark::Changed, &long).noting("secret"),
            Row::marked("files", Mark::Changed, "/etc/a").noting("secret"),
        ])],
        PLAIN,
        None,
    );
    assert_eq!(rows[1], format!("  files      ~ {long}  secret"));
    assert_eq!(rows[2], "             ~ /etc/a  secret");
}

#[test]
fn a_long_note_wraps_between_words_under_itself() {
    let note = "one two three four five six seven eight nine ten";
    let rows = lines(
        &[block(vec![
            Row::marked("files", Mark::Changed, "/etc/a").noting(note),
        ])],
        PLAIN,
        Some(40),
    );
    assert!(rows.len() > 2, "{rows:?}");
    assert!(rows.iter().all(|row| style::visible(row) <= 40), "{rows:?}");
    assert!(rows[2].starts_with(&" ".repeat(23)));
    let words: Vec<&str> = rows[1..]
        .iter()
        .flat_map(|row| row.split_whitespace())
        .collect();
    assert_eq!(words[3..].join(" "), note);
}

#[test]
fn a_word_wider_than_the_terminal_still_shows() {
    let word = "x".repeat(50);
    let rows = lines(
        &[block(vec![
            Row::marked("files", Mark::Changed, "/etc/a").noting(&word),
        ])],
        PLAIN,
        Some(40),
    );
    assert!(rows.concat().contains(&word));
}

#[test]
fn an_error_keeps_one_line_until_it_overflows_the_terminal() {
    let long = anyhow!("the check says line 1 is wrong")
        .context("the fleet's version fails its check")
        .context("/etc/sudoers stays as it was");
    assert_eq!(
        error(&long, PLAIN, None),
        "✗ /etc/sudoers stays as it was: the fleet's version fails its check: \
         the check says line 1 is wrong"
    );
    assert_eq!(
        error(&long, PLAIN, Some(70)),
        "✗ /etc/sudoers stays as it was: the fleet's version fails its check\n  \
         the check says line 1 is wrong"
    );
    let hostile = anyhow!("a\x1b[2Jb");
    assert!(!error(&hostile, PLAIN, None).contains('\x1b'));
}
