use super::*;
use crate::release::Binary;

fn hex(n: u8) -> String {
    format!("{n:x}").repeat(64)
}

fn watched(version: &str, mine: bool) -> Watched {
    Watched {
        type_name: "server".into(),
        name: "psst".into(),
        release: Release {
            repo: "me/psst".into(),
            version: version.into(),
            binaries: BTreeMap::from([(
                "psst".to_owned(),
                Binary {
                    asset: "psst-x86_64".into(),
                    sha256: hex(1),
                },
            )]),
        },
        mine,
    }
}

fn github(url: &str) -> Result<Vec<u8>> {
    if url == "https://api.github.com/repos/me/psst/releases?per_page=100" {
        let listed = serde_json::json!([
            { "tag_name": "v2.0.0", "draft": false, "prerelease": false },
            { "tag_name": "v1.4.0", "draft": true, "prerelease": false },
            { "tag_name": "v1.3.0-rc1", "draft": false, "prerelease": true },
            { "tag_name": "v1.3.0", "draft": false, "prerelease": false },
            { "tag_name": "v1.2.0", "draft": false, "prerelease": false },
        ]);
        return Ok(listed.to_string().into_bytes());
    }
    let version = url
        .strip_prefix("https://github.com/me/psst/releases/download/v")
        .and_then(|rest| rest.strip_suffix("/SHA256SUMS"))
        .unwrap_or_else(|| panic!("unexpected {url}"));
    let n = if version == "1.2.0" { 1 } else { 3 };
    Ok(format!("{}  psst-x86_64\n{}  other\n", hex(n), hex(9)).into_bytes())
}

#[test]
fn the_newest_release_of_the_same_major_moves_the_pin() {
    let mut state = State::default();
    let found = plan(
        &[watched("1.2.0", true)],
        &github,
        &mut state,
        0,
        Round::Mine,
    );
    assert!(found.failures.is_empty(), "{:?}", found.failures);
    assert_eq!(
        found.updates,
        [Update {
            type_name: "server".into(),
            name: "psst".into(),
            from: "1.2.0".into(),
            to: "1.3.0".into(),
            sha256: BTreeMap::from([("psst".to_owned(), hex(3))]),
        }]
    );
    assert_eq!(state.notices.len(), 1);
}

#[test]
fn a_public_release_waits_two_days() {
    let mut state = State::default();
    let item = [watched("1.2.0", false)];
    assert!(
        plan(&item, &github, &mut state, 0, Round::Everything)
            .updates
            .is_empty()
    );
    assert!(
        plan(&item, &github, &mut state, 0, Round::Mine)
            .updates
            .is_empty()
    );
    let later = plan(
        &item,
        &github,
        &mut state,
        plan::PUBLIC_WAIT,
        Round::Everything,
    );
    assert_eq!(later.updates.len(), 1);
}

#[test]
fn a_current_pin_changes_nothing() {
    let mut state = State::default();
    let mut item = watched("1.3.0", true);
    item.release.binaries.get_mut("psst").unwrap().sha256 = hex(3);
    assert!(
        plan(&[item], &github, &mut state, 0, Round::Mine)
            .updates
            .is_empty()
    );
}

#[test]
fn a_release_missing_an_asset_is_skipped_and_reported() {
    let mut state = State::default();
    let mut item = watched("1.2.0", true);
    item.release.binaries.get_mut("psst").unwrap().asset = "gone".into();
    let found = plan(&[item], &github, &mut state, 0, Round::Mine);
    assert!(found.updates.is_empty());
    assert!(
        found.failures[0].contains("doesn't list gone"),
        "{:?}",
        found.failures
    );
}

#[test]
fn write_keeps_the_rest_of_system_toml() {
    let text = format!(
        "# Server\npackages = [\"base\"]\n\n[releases.psst]\nrepo = \"me/psst\"\nversion = \"1.2.0\"\nbinaries.psst = {{ asset = \"psst-x86_64\", sha256 = \"{}\" }}\n",
        hex(1)
    );
    let mut doc: toml_edit::DocumentMut = text.parse().unwrap();
    write(
        &mut doc,
        &Update {
            type_name: "server".into(),
            name: "psst".into(),
            from: "1.2.0".into(),
            to: "1.3.0".into(),
            sha256: BTreeMap::from([("psst".to_owned(), hex(3))]),
        },
    );
    let after = doc.to_string();
    assert_eq!(
        after,
        text.replace("1.2.0", "1.3.0").replace(&hex(1), &hex(3))
    );
    release::versions_only(&text, &after).unwrap();
}
