use super::*;
use crate::release::Binary;
use std::fs;

fn hex(n: u8) -> String {
    format!("{n:x}").repeat(64)
}

fn watched(version: &str, mine: bool) -> Watched {
    Watched {
        folder: "types/server".into(),
        name: "psst".into(),
        release: Release {
            repo: "me/psst".into(),
            version: version.into(),
            private: false,
            binaries: BTreeMap::from([("psst".to_owned(), Binary::single("psst-x86_64", hex(1)))]),
        },
        mine,
    }
}

fn github(url: &str) -> Result<Vec<u8>> {
    assert_eq!(
        url,
        "https://api.github.com/repos/me/psst/releases?per_page=100"
    );
    let assets = |n: u8| {
        serde_json::json!([
            { "name": "psst-x86_64", "url": "https://api.github.com/a/1", "digest": format!("sha256:{}", hex(n)) },
            { "name": "other", "url": "https://api.github.com/a/2", "digest": format!("sha256:{}", hex(9)) },
        ])
    };
    let listed = serde_json::json!([
        { "tag_name": "v2.0.0", "draft": false, "prerelease": false, "assets": assets(4) },
        { "tag_name": "v1.4.0", "draft": true, "prerelease": false, "assets": assets(5) },
        { "tag_name": "v1.3.0-rc1", "draft": false, "prerelease": true, "assets": assets(6) },
        { "tag_name": "v1.3.0", "draft": false, "prerelease": false, "assets": assets(3) },
        { "tag_name": "v1.2.0", "draft": false, "prerelease": false, "assets": assets(1) },
    ]);
    Ok(listed.to_string().into_bytes())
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
            folder: "types/server".into(),
            name: "psst".into(),
            from: "1.2.0".into(),
            to: "1.3.0".into(),
            sha256: BTreeMap::from([("psst".to_owned(), Hashes::Single(hex(3)))]),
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
    item.release
        .binaries
        .insert("psst".to_owned(), Binary::single("psst-x86_64", hex(3)));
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
    item.release
        .binaries
        .insert("psst".to_owned(), Binary::single("gone", hex(1)));
    let found = plan(&[item], &github, &mut state, 0, Round::Mine);
    assert!(found.updates.is_empty());
    assert!(
        found.failures[0].contains("it has no asset gone"),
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
            folder: "types/server".into(),
            name: "psst".into(),
            from: "1.2.0".into(),
            to: "1.3.0".into(),
            sha256: BTreeMap::from([("psst".to_owned(), Hashes::Single(hex(3)))]),
        },
    );
    let after = doc.to_string();
    assert_eq!(
        after,
        text.replace("1.2.0", "1.3.0").replace(&hex(1), &hex(3))
    );
    release::versions_only(&text, &after).unwrap();
}

#[test]
fn per_arch_binaries_update_every_architecture_together() {
    let text = format!(
        "[releases.psst]\nrepo = \"me/psst\"\nversion = \"1.2.0\"\n[releases.psst.binaries.psst]\nx86_64 = {{ asset = \"psst-x86_64\", sha256 = \"{}\" }}\naarch64 = {{ asset = \"psst-aarch64\", sha256 = \"{}\" }}\n",
        hex(1),
        hex(2),
    );
    let release = release::parse(&text).unwrap().remove("psst").unwrap();
    let item = Watched {
        folder: "layers/psst".into(),
        name: "psst".into(),
        release,
        mine: true,
    };
    let get = |_: &str| {
        let listed = serde_json::json!([{
            "tag_name": "v1.3.0",
            "draft": false,
            "prerelease": false,
            "assets": [
                { "name": "psst-x86_64", "url": "https://api.github.com/a/1", "digest": format!("sha256:{}", hex(3)) },
                { "name": "psst-aarch64", "url": "https://api.github.com/a/2", "digest": format!("sha256:{}", hex(4)) },
            ]
        }]);
        Ok(listed.to_string().into_bytes())
    };
    let mut state = State::default();
    let found = plan(&[item], &get, &mut state, 0, Round::Mine);
    assert!(found.failures.is_empty(), "{:?}", found.failures);
    assert_eq!(found.updates.len(), 1);
    let mut doc: toml_edit::DocumentMut = text.parse().unwrap();
    write(&mut doc, &found.updates[0]);
    let after = doc.to_string();
    assert_eq!(
        after,
        text.replace("1.2.0", "1.3.0")
            .replace(&hex(1), &hex(3))
            .replace(&hex(2), &hex(4))
    );
    release::versions_only(&text, &after).unwrap();
}

#[test]
fn watches_the_releases_of_types_and_layers() {
    let dir = tempfile::TempDir::new().unwrap();
    let release = |repo: &str| {
        format!(
            "[releases.{repo}]\nrepo = \"me/{repo}\"\nversion = \"1.0.0\"\nbinaries.{repo} = {{ asset = \"{repo}\", sha256 = \"{}\" }}\n",
            hex(1)
        )
    };
    for (folder, repo) in [("types/server", "tool"), ("layers/psst", "psst")] {
        fs::create_dir_all(dir.path().join(folder)).unwrap();
        fs::write(dir.path().join(folder).join(SYSTEM_TOML), release(repo)).unwrap();
    }
    crate::support::git(dir.path(), &["init", "-q"]);
    crate::support::git(dir.path(), &["add", "."]);
    crate::support::git(dir.path(), &["commit", "-qm", "fleet"]);
    let found = super::watched(&Git::at(dir.path().join(".git")), "HEAD", None).unwrap();
    let paths: Vec<String> = found.iter().map(Watched::path).collect();
    assert_eq!(
        paths,
        ["types/server/system.toml", "layers/psst/system.toml"]
    );
    assert_eq!(found[1].key(), "release layers/psst/psst");
}
