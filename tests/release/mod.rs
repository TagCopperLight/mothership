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
    assert_eq!(release.binaries["psst-relay"].asset, "psst-relay-x86_64");
    assert_eq!(
        release.url("psst-relay-x86_64"),
        "https://github.com/me/psst/releases/download/v1.2.0/psst-relay-x86_64"
    );
    check(&releases).unwrap();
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

#[test]
fn sums_reads_what_sha256sum_prints() {
    let text = format!("{}  psst-x86_64\n{} *snitch-x86_64\n", hex(1), hex(2));
    let sums = sums(&text).unwrap();
    assert_eq!(sums["psst-x86_64"], hex(1));
    assert_eq!(sums["snitch-x86_64"], hex(2));
    assert!(super::sums("nothing\n").is_err());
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
    ] {
        assert!(versions_only(&before, &after).is_err(), "{after}");
    }
}

#[test]
fn system_toml_is_the_types_own() {
    assert!(is_system_toml(Path::new("types/server/system.toml")));
    assert!(!is_system_toml(Path::new("types/server/users/system.toml")));
    assert!(!is_system_toml(Path::new("system.toml")));
}
