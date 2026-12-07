use super::*;

fn marker() -> Marker {
    Marker("@m:".into())
}

fn saved(template: &str, rendered: &str, disk: &str) -> Option<String> {
    let lines: Vec<&str> = template.split('\n').collect();
    let tagged = marker().tag(&lines, &plain_lines(template).unwrap());
    let (text, owners) = marker().read(&tagged, rendered);
    let disk: Vec<&str> = disk.split('\n').collect();
    rewrite(&lines, &owners, &text, &disk)
}

#[test]
fn a_line_is_plain_only_outside_every_action() {
    let template = "a\n{{ if .x }}\nb {{ .y }}\n{{ end }}\n";
    assert_eq!(
        plain_lines(template).unwrap(),
        [true, false, false, false, true]
    );
}

#[test]
fn actions_span_lines_and_hide_braces_in_strings_and_comments() {
    let template = "a\n{{ `x\n}}\ny` }}\nb\n{{ \"}}\" }}\n{{/* c }}\n */}}\nc";
    assert_eq!(
        plain_lines(template).unwrap(),
        [true, false, false, false, true, false, false, false, true]
    );
}

#[test]
fn a_blank_line_a_trim_marker_eats_is_not_plain() {
    let template = "a\n{{ .x -}}\n\n  \nb\n\n{{- .y }}\n\nc";
    assert_eq!(
        plain_lines(template).unwrap(),
        [true, false, false, false, true, false, false, true, true]
    );
    assert!(plain_lines("{{ -3 }}\n").unwrap()[1]);
}

#[test]
fn an_action_that_never_closes_is_refused() {
    assert!(plain_lines("a {{ .x\n").is_err());
    assert!(plain_lines("{{/* note */ x }}").is_err());
}

#[test]
fn markers_go_after_the_indent() {
    let lines = ["  a", "{{ .x }}", ""];
    assert_eq!(
        marker().tag(&lines, &[true, false, true]),
        ["  @m:0@a", "{{ .x }}", "@m:2@"]
    );
}

#[test]
fn a_plain_line_next_to_an_action_is_saved() {
    let template = "name = {{ .user }}\ncolor = blue\n";
    let rendered = "name = me\n@m:1@color = blue\n@m:2@";
    assert_eq!(
        saved(template, rendered, "name = me\ncolor = red\n").as_deref(),
        Some("name = {{ .user }}\ncolor = red\n")
    );
}

#[test]
fn an_edit_to_a_line_with_an_action_is_refused() {
    let template = "name = {{ .user }}\ncolor = blue\n";
    let rendered = "name = me\n@m:1@color = blue\n@m:2@";
    assert_eq!(
        saved(template, rendered, "name = you\ncolor = blue\n"),
        None
    );
}

#[test]
fn an_insertion_across_an_if_is_refused() {
    let template = "a\n{{- if .x }}\nb\n{{- end }}\nc\n";
    let rendered = "@m:0@a\n@m:2@b\n@m:4@c\n@m:5@";
    assert_eq!(saved(template, rendered, "a\nnew\nb\nc\n"), None);
    assert_eq!(
        saved(template, rendered, "a\nb\nc\nnew\n").as_deref(),
        Some("a\n{{- if .x }}\nb\n{{- end }}\nc\nnew\n")
    );
}

#[test]
fn a_line_a_range_repeats_is_refused() {
    let template = "{{- range .xs }}\nitem\n{{- end }}\nlast\n";
    let rendered = "\n@m:1@item\n@m:1@item\n@m:3@last\n@m:4@";
    assert_eq!(saved(template, rendered, "\nitem\nthing\nlast\n"), None);
    assert_eq!(
        saved(template, rendered, "\nitem\nitem\nfinal\n").as_deref(),
        Some("{{- range .xs }}\nitem\n{{- end }}\nfinal\n")
    );
}

#[test]
fn a_line_a_trim_marker_joins_is_not_owned() {
    let template = "{{ .x -}}\n\n  b\nc\n";
    let rendered = "X@m:2@b\n@m:3@c\n@m:4@";
    let lines: Vec<&str> = template.split('\n').collect();
    let tagged = marker().tag(&lines, &plain_lines(template).unwrap());
    let (text, owners) = marker().read(&tagged, rendered);
    assert_eq!(text.join("\n"), "Xb\nc\n");
    assert_eq!(owners, [None, Some(3), Some(4)]);
    assert_eq!(
        saved(template, rendered, "Xb\nd\n").as_deref(),
        Some("{{ .x -}}\n\n  b\nd\n")
    );
    assert_eq!(saved(template, rendered, "Xc\nc\n"), None);
}

#[test]
fn the_last_newline_is_a_line_of_its_own() {
    let template = "a {{ .x }}\nb\n";
    let rendered = "a X\n@m:1@b\n@m:2@";
    assert_eq!(
        saved(template, rendered, "a X\nb").as_deref(),
        Some("a {{ .x }}\nb")
    );
    assert_eq!(
        saved(template, rendered, "a X\nb\nc\n").as_deref(),
        Some("a {{ .x }}\nb\nc\n")
    );
}

#[test]
fn new_text_with_an_action_is_refused() {
    let template = "a {{ .x }}\nb\n";
    let rendered = "a X\n@m:1@b\n@m:2@";
    assert_eq!(saved(template, rendered, "a X\nb {{ .y }}\n"), None);
}

#[test]
fn an_insertion_before_the_first_line_needs_it_owned() {
    let template = "a\n{{ .x }}\n";
    let rendered = "@m:0@a\nX\n@m:2@";
    assert_eq!(
        saved(template, rendered, "new\na\nX\n").as_deref(),
        Some("new\na\n{{ .x }}\n")
    );
    let template = "{{ .x }}\na\n";
    let rendered = "X\n@m:1@a\n@m:2@";
    assert_eq!(saved(template, rendered, "new\nX\na\n"), None);
}
