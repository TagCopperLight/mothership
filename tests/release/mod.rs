use super::*;

fn hex(n: u8) -> String {
    format!("{n:x}").repeat(64)
}

fn system(version: &str, sha256: &str, extra: &str) -> String {
    format!(
        "packages = [\"base\"]\n{extra}\n[releases.psst]\nrepo = \"me/psst\"\nversion = \"{version}\"\nbinaries.psst-relay = {{ asset = \"psst-relay-x86_64\", sha256 = \"{sha256}\" }}\n"
    )
}

#[test]
fn a_release_names_its_binaries_by_asset_and_hash() {
    let releases = parse(&system("1.2.0", &hex(1), "")).unwrap();
    let release = &releases["psst"];
    assert_eq!(
        release.binaries["psst-relay"].here().unwrap().asset,
        "psst-relay-x86_64"
    );
    assert_eq!(
        release.url("psst-relay-x86_64"),
        "https://github.com/me/psst/releases/download/v1.2.0/psst-relay-x86_64"
    );
    check(&releases).unwrap();
    assert!(!release.private);
    let private = system("1.2.0", &hex(1), "").replace("version =", "private = true\nversion =");
    assert!(parse(&private).unwrap()["psst"].private);
}

#[test]
fn check_refuses_what_could_land_elsewhere_or_twice() {
    let refused = |text: &str| check(&parse(text).unwrap()).unwrap_err().to_string();
    let mothership = system("1.2.0", &hex(1), "").replace("psst-relay =", "mothership =");
    assert!(refused(&mothership).contains("[releases.psst]"));
    let traversal = system("1.2.0", &hex(1), "").replace("psst-relay =", "\"../sbin/x\" =");
    assert!(check(&parse(&traversal).unwrap()).is_err());
    assert!(check(&parse(&system("1.2.0", "abc", "")).unwrap()).is_err());
    assert!(
        check(&parse(&system("1.2.0", &hex(1), "").replace("me/psst", "me")).unwrap()).is_err()
    );
    let twice = format!(
        "{}[releases.other]\nrepo = \"me/other\"\nversion = \"1.0.0\"\nbinaries.psst-relay = {{ asset = \"a\", sha256 = \"{}\" }}\n",
        system("1.2.0", &hex(1), ""),
        hex(2)
    );
    assert!(refused(&twice).contains("both install psst-relay"));
}

type Asked = Vec<(String, Vec<String>)>;

fn served(private: bool, sha256: &str) -> (Result<Vec<u8>>, Asked) {
    let mut releases = parse(&system("1.2.0", sha256, "")).unwrap();
    let release = releases.get_mut("psst").unwrap();
    release.private = private;
    let release = &*release;
    let asked = std::cell::RefCell::new(Vec::new());
    let get = |url: &str, headers: &[String]| {
        asked.borrow_mut().push((url.to_owned(), headers.to_vec()));
        Ok(match url {
            "https://api.github.com/repos/me/psst/releases/tags/v1.2.0" => {
                br#"{"assets": [{"name": "other", "url": "https://api.github.com/x/1", "digest": null},
                {"name": "psst-relay-x86_64", "url": "https://api.github.com/x/2", "digest": null}]}"#
                    .to_vec()
            }
            _ => b"binary".to_vec(),
        })
    };
    let token = || match private {
        true => Ok("ghp_x".to_owned()),
        false => panic!("a public release opens no credential"),
    };
    let bytes = download(
        &get,
        &token,
        release,
        release.binaries["psst-relay"].here().unwrap(),
    );
    (bytes, asked.into_inner())
}

#[test]
fn a_public_release_downloads_without_the_api() {
    let (bytes, asked) = served(false, &hash::sha256(b"binary"));
    assert_eq!(bytes.unwrap(), b"binary");
    assert_eq!(
        asked,
        [(
            "https://github.com/me/psst/releases/download/v1.2.0/psst-relay-x86_64".to_owned(),
            Vec::new()
        )]
    );
}

#[test]
fn a_private_release_downloads_through_the_api_with_the_credential() {
    let (bytes, asked) = served(true, &hash::sha256(b"binary"));
    assert_eq!(bytes.unwrap(), b"binary");
    let urls: Vec<&str> = asked.iter().map(|(url, _)| url.as_str()).collect();
    assert_eq!(
        urls,
        [
            "https://api.github.com/repos/me/psst/releases/tags/v1.2.0",
            "https://api.github.com/x/2"
        ]
    );
    for (_, headers) in &asked {
        assert!(headers.contains(&"Authorization: Bearer ghp_x".to_owned()));
    }
    assert!(
        asked[1]
            .1
            .contains(&"Accept: application/octet-stream".to_owned())
    );
    let (bytes, _) = served(true, &hex(1));
    assert!(bytes.is_err());
}

#[test]
fn fetch_refuses_bytes_with_another_hash() {
    let get = |_: &str| Ok(b"binary".to_vec());
    let good = hash::sha256(b"binary");
    assert_eq!(fetch(&get, "u", &good).unwrap(), b"binary");
    assert!(fetch(&get, "u", &hex(1)).is_err());
}

#[test]
fn the_probe_may_move_only_versions_and_hashes() {
    let before = system("1.2.0", &hex(1), "");
    versions_only(&before, &system("1.3.0", &hex(2), "")).unwrap();
    versions_only(&before, &system("1.2.0", &hex(2), "")).unwrap();
    for after in [
        system("1.1.0", &hex(2), ""),
        system("2.0.0", &hex(2), ""),
        system("1.3.0", "abc", ""),
        system("1.3.0", &hex(2), "services = [\"sshd.service\"]"),
        system("1.3.0", &hex(2), "").replace("me/psst", "thief/psst"),
        system("1.3.0", &hex(2), "").replace("psst-relay-x86_64", "other"),
        system("1.3.0", &hex(2), "").replace("psst-relay =", "psst ="),
        system("1.3.0", &hex(2), "").replace("version =", "private = true\nversion ="),
    ] {
        assert!(versions_only(&before, &after).is_err(), "{after}");
    }
}

#[test]
fn a_release_may_list_a_binary_per_architecture() {
    let text = format!(
        "[releases.bunker]\nrepo = \"me/bunker\"\nversion = \"0.2.1\"\n[releases.bunker.binaries.bunker]\nx86_64 = {{ asset = \"bunker-x86_64\", sha256 = \"{}\" }}\naarch64 = {{ asset = \"bunker-aarch64\", sha256 = \"{}\" }}\n",
        hex(1),
        hex(2),
    );
    let releases = parse(&text).unwrap();
    check(&releases).unwrap();
    let binary = &releases["bunker"].binaries["bunker"];
    assert_eq!(binary.for_arch("x86_64").unwrap().asset, "bunker-x86_64");
    assert_eq!(binary.for_arch("aarch64").unwrap().asset, "bunker-aarch64");
    assert!(binary.for_arch("riscv64").is_err());

    let updated = text
        .replace("0.2.1", "0.2.2")
        .replace(&hex(1), &hex(3))
        .replace(&hex(2), &hex(4));
    versions_only(&text, &updated).unwrap();
    assert!(versions_only(&text, &updated.replace("bunker-aarch64", "other")).is_err());
    let dropped_arch = format!(
        "[releases.bunker]\nrepo = \"me/bunker\"\nversion = \"0.2.2\"\n[releases.bunker.binaries.bunker]\nx86_64 = {{ asset = \"bunker-x86_64\", sha256 = \"{}\" }}\n",
        hex(3),
    );
    assert!(versions_only(&text, &dropped_arch).is_err());
}

#[test]
fn system_toml_is_a_types_or_a_layers_own() {
    assert!(is_system_toml(Path::new("types/server/system.toml")));
    assert!(is_system_toml(Path::new("layers/psst/system.toml")));
    assert!(!is_system_toml(Path::new("layers/psst/etc/system.toml")));
    assert!(!is_system_toml(Path::new("types/server/users/system.toml")));
    assert!(!is_system_toml(Path::new("system.toml")));
}
