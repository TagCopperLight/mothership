use super::*;

#[test]
fn parses_and_formats_sections_including_root() {
    let text = r#"
# theme settings
[/]
top='a=b'

[org/gnome/desktop/interface]
color-scheme='prefer-dark'
clock-show-weekday=true
"#;
    let parsed = parse(text).unwrap();
    assert_eq!(
        parsed,
        BTreeMap::from([
            ("/top".into(), "'a=b'".into()),
            (
                "/org/gnome/desktop/interface/clock-show-weekday".into(),
                "true".into()
            ),
            (
                "/org/gnome/desktop/interface/color-scheme".into(),
                "'prefer-dark'".into()
            ),
        ])
    );
    assert_eq!(
        format(&parsed),
        "[/]\ntop='a=b'\n\n[org/gnome/desktop/interface]\nclock-show-weekday=true\ncolor-scheme='prefer-dark'\n"
    );
}

#[test]
fn rejects_invalid_dconf_ini() {
    assert!(parse("orphan=true\n").is_err());
    assert!(parse("[]\na=1\n").is_err());
    assert!(parse("[/leading]\na=1\n").is_err());
    assert!(parse("[trailing/]\na=1\n").is_err());
    assert!(parse("[a//b]\na=1\n").is_err());
    assert!(parse("[a/b]\nbad/key=1\n").is_err());
    assert!(parse("[a/b]\nno-equals\n").is_err());
    assert!(parse("[a/b]\nempty=\n").is_err());
    assert!(parse("[a/b]\nx=1\nx=2\n").is_err());
}

#[test]
fn set_updates_in_place_and_keeps_comments() {
    let before = "# my desktop\n[org/gnome/desktop/interface]\n# dark mode\ncolor-scheme='default'\nfont-name='Cantarell 11'\n";
    let updates = BTreeMap::from([
        (
            "/org/gnome/desktop/interface/color-scheme".into(),
            "'prefer-dark'".into(),
        ),
        (
            "/org/gnome/desktop/interface/clock-show-weekday".into(),
            "true".into(),
        ),
        (
            "/org/gnome/shell/favorite-apps".into(),
            "['firefox.desktop']".into(),
        ),
    ]);
    let after = set(before, &updates);
    assert_eq!(
        after,
        "# my desktop\n\
         [org/gnome/desktop/interface]\n\
         # dark mode\n\
         color-scheme='prefer-dark'\n\
         font-name='Cantarell 11'\n\
         clock-show-weekday=true\n\
         \n\
         [org/gnome/shell]\n\
         favorite-apps=['firefox.desktop']\n"
    );
    assert_eq!(parse(&after).unwrap().len(), 4);
}

#[test]
fn remove_drops_keys_and_empty_sections() {
    let before = "[a/b]\nk1=1\nk2=2\n\n[c/d]\nk3=3\n";
    let after = remove(before, &["/a/b/k1".into(), "/c/d/k3".into()]);
    assert_eq!(after, "[a/b]\nk2=2\n");
    let empty = remove(&after, &["/a/b/k2".into()]);
    assert_eq!(empty, "");
}
