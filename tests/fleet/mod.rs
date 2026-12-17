use super::*;
use tempfile::TempDir;

const SYSTEM: &str = r#"
packages = ["base"]
services = ["sshd.service"]

[hardware.intel]
detect = { cpu = "GenuineIntel" }
packages = ["intel-ucode"]

[hardware.fingerprint]
detect = { acpi = "GXFP5130" }
packages = ["fprintd"]
built_packages = ["libfprint-gxfp"]
etc = ["pam.d/sudo"]

[options.dual-boot]
packages = ["os-prober"]
services = ["prober.service"]
"#;

fn checkout(system: &str) -> TempDir {
    let dir = TempDir::new().unwrap();
    crate::support::name_recovery(dir.path());
    let type_dir = dir.path().join("types/workstation");
    fs::create_dir_all(type_dir.join("etc/pam.d")).unwrap();
    fs::write(type_dir.join("etc/pam.d/sudo"), "").unwrap();
    fs::write(type_dir.join("etc/locale.conf"), "").unwrap();
    fs::write(type_dir.join(SYSTEM_TOML), system).unwrap();
    dir
}

fn intel() -> Hardware {
    Hardware {
        cpu: Some("GenuineIntel".into()),
        ..Hardware::default()
    }
}

fn load(dir: &TempDir, options: &[&str], hardware: &Hardware) -> Result<Repo> {
    let options: Vec<String> = options.iter().map(|o| o.to_string()).collect();
    Repo::new(dir.path().to_path_buf(), "workstation", &options, hardware)
}

fn refused(dir: &TempDir, options: &[&str], hardware: &Hardware, why: &str) {
    let error = format!("{:#}", load(dir, options, hardware).err().unwrap());
    assert!(error.contains(why), "{error:?} doesn't say {why:?}");
}

#[test]
fn merges_the_blocks_of_the_machines_hardware_and_options() {
    let dir = checkout(SYSTEM);
    let laptop = Hardware {
        acpi: BTreeSet::from(["GXFP5130".into()]),
        ..intel()
    };
    let fleet = load(&dir, &["dual-boot"], &laptop).unwrap();
    assert_eq!(
        fleet.system.packages,
        ["base", "fprintd", "intel-ucode", "os-prober"]
    );
    assert_eq!(fleet.system.built_packages, ["libfprint-gxfp"]);
    assert_eq!(fleet.system.services, ["sshd.service", "prober.service"]);
    let etc: Vec<&Path> = fleet.etc.iter().map(PathBuf::as_path).collect();
    assert_eq!(etc, [Path::new("locale.conf"), Path::new("pam.d/sudo")]);
    assert!(fleet.etc_elsewhere.is_empty());
}

#[test]
fn templates_see_the_hardware_and_options_the_machine_turned_on() {
    let dir = checkout(SYSTEM);
    let user_dir = dir.path().join("types/workstation/users/me");
    fs::create_dir_all(user_dir.join(homes::HOME)).unwrap();
    fs::write(user_dir.join(USER_TOML), "").unwrap();
    let repo = load(&dir, &["dual-boot"], &intel()).unwrap();
    let config = chezmoi_config(
        &repo,
        "desk",
        &repo.profiles[0],
        &crate::support::current_user(),
    );
    assert_eq!(config.machine, "desk");
    assert_eq!(config.hardware, ["intel"]);
    assert_eq!(config.options, ["dual-boot"]);
}

#[test]
fn leaves_out_the_blocks_the_machine_lacks() {
    let dir = checkout(SYSTEM);
    let fleet = load(&dir, &[], &intel()).unwrap();
    assert_eq!(fleet.system.packages, ["base", "intel-ucode"]);
    assert!(fleet.system.built_packages.is_empty());
    let etc: Vec<&Path> = fleet.etc.iter().map(PathBuf::as_path).collect();
    assert_eq!(etc, [Path::new("locale.conf")]);
    assert!(fleet.etc_elsewhere.contains(Path::new("pam.d/sudo")));
}

#[test]
fn hardware_no_block_detects_brings_nothing() {
    let dir = checkout(SYSTEM);
    let amd = Hardware {
        cpu: Some("AuthenticAMD".into()),
        gpus: BTreeSet::from([0x10de]),
        ..Hardware::default()
    };
    let fleet = load(&dir, &[], &amd).unwrap();
    assert_eq!(fleet.system.packages, ["base"]);
}

#[test]
fn an_unknown_option_stops_the_load() {
    let dir = checkout(SYSTEM);
    refused(&dir, &["nvidia"], &intel(), "has no [options.nvidia]");
}

#[test]
fn only_hardware_blocks_detect() {
    let silent = checkout("[hardware.intel]\npackages = [\"intel-ucode\"]\n");
    refused(&silent, &[], &intel(), "[hardware.intel] of");
    refused(&silent, &[], &intel(), "says nothing to detect");
    let option = checkout("[options.laptop]\ndetect = \"battery\"\n");
    refused(&option, &[], &intel(), "[options.laptop] of");
    refused(&option, &[], &intel(), "turns it on");
}

#[test]
fn a_block_file_must_exist_and_belong_to_one_block() {
    let missing = checkout("[hardware.laptop]\ndetect = \"battery\"\netc = [\"power.conf\"]\n");
    refused(
        &missing,
        &[],
        &intel(),
        "names etc/power.conf, which isn't there",
    );
    let twice = checkout(
        "[hardware.laptop]\ndetect = \"battery\"\netc = [\"pam.d/sudo\"]\n[options.a]\netc = [\"pam.d/sudo\"]\n",
    );
    refused(&twice, &[], &intel(), "own etc/pam.d/sudo");
}

#[test]
fn a_check_needs_its_file_and_a_command() {
    let missing = checkout("[etc_checks]\nsudoers = [\"visudo\", \"-cf\"]\n");
    refused(
        &missing,
        &[],
        &intel(),
        "names etc/sudoers, which isn't there",
    );
    let empty = checkout("[etc_checks]\n\"pam.d/sudo\" = []\n");
    refused(&empty, &[], &intel(), "gives etc/pam.d/sudo no command");
    let fine = checkout("[etc_checks]\n\"pam.d/sudo\" = [\"true\"]\n");
    load(&fine, &[], &intel()).unwrap();
}

#[test]
fn each_folder_under_users_is_a_user_of_the_type() {
    let dir = checkout(SYSTEM);
    let users = dir.path().join("types/workstation/users");
    for (name, toml) in [
        ("tag", "shell = \"/usr/bin/fish\"\nlinger = true\n"),
        ("dev", ""),
    ] {
        fs::create_dir_all(users.join(name)).unwrap();
        fs::write(users.join(name).join("user.toml"), toml).unwrap();
    }
    fs::write(users.join("dev/ignore.txt"), "home ~/.cache\n").unwrap();
    let fleet = load(&dir, &[], &intel()).unwrap();
    let names: Vec<&str> = fleet.profiles.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(names, ["dev", "tag"]);
    assert!(fleet.profiles[1].config.linger);

    fs::write(users.join("dev/ignore.txt"), "package htop\n").unwrap();
    let cpu = intel();
    refused(&dir, &[], &cpu, "package lines go in the type's ignore.txt");
    fs::write(users.join("dev/ignore.txt"), "").unwrap();
    fs::write(
        dir.path().join("types/workstation/ignore.txt"),
        "home ~/.cache\n",
    )
    .unwrap();
    refused(&dir, &[], &cpu, "home lines go in a user's ignore.txt");
}

#[test]
fn etc_secrets_open_with_root_key_only() {
    let dir = checkout("");
    let (root, user) = (
        secrets::make_key(&dir.path().join("root.txt")).unwrap(),
        secrets::make_key(&dir.path().join("user.txt")).unwrap(),
    );
    let etc = dir.path().join("types/workstation/etc");
    fs::write(
        etc.join("wifi.conf.age"),
        crate::support::seal(&[&root, &user], b"psk=1"),
    )
    .unwrap();
    let mut fleet = Fleet::of(
        load(&dir, &[], &Hardware::default()).unwrap(),
        &crate::support::current_user(),
    );
    fleet.keys.push(user);
    assert!(fleet.etc_contents(Path::new("wifi.conf")).is_err());
    fleet.root_keys.push(root);
    assert_eq!(
        fleet.etc_contents(Path::new("wifi.conf")).unwrap(),
        b"psk=1"
    );
}

#[test]
fn a_name_is_one_plain_folder_name() {
    for name in ["workstation", "db-server", "dev", ".hidden"] {
        check_name(name).unwrap();
    }
    for name in [
        "",
        ".",
        "..",
        "a/b",
        "a/",
        "/a",
        "./a",
        "db-server/../workstation",
    ] {
        assert!(check_name(name).is_err(), "{name}");
    }
}

#[test]
fn a_stray_file_among_the_users_stops_the_fleet() {
    let dir = checkout(SYSTEM);
    let users = dir.path().join("types/workstation/users");
    fs::create_dir_all(users.join("me")).unwrap();
    fs::write(users.join("me").join(USER_TOML), "").unwrap();
    load(&dir, &[], &Hardware::default()).unwrap();
    fs::write(users.join("README.md"), "").unwrap();
    refused(
        &dir,
        &[],
        &Hardware::default(),
        "README.md isn't a folder: users/ holds one folder per user",
    );
}

#[test]
fn readers_are_the_units_reading_a_changed_file_or_folder() {
    let dir = checkout(
        r#"
[etc_readers]
"ssh/sshd_config.d" = ["sshd.service"]
"locale.conf" = ["sshd.service", "getty@tty1.service"]
"hosts" = ["dns.service"]
"#,
    );
    let fleet = load(&dir, &[], &Hardware::default()).unwrap();
    let readers = |paths: &[&str]| {
        let paths: Vec<&Path> = paths.iter().map(Path::new).collect();
        fleet
            .readers(&paths)
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        readers(&["/etc/ssh/sshd_config.d/10-port.conf", "/etc/locale.conf"]),
        ["getty@tty1.service", "sshd.service"]
    );
    assert_eq!(readers(&["/etc/ssh"]), ["sshd.service"]);
    assert!(readers(&["/etc/ssh/sshd_config", "/etc/hostname"]).is_empty());
}

fn layer(dir: &TempDir, name: &str, system: &str, files: &[&str]) {
    let layer_dir = layer_dir(dir.path(), name);
    for file in files {
        let path = layer_dir.join(ETC_DIR).join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, name).unwrap();
    }
    fs::create_dir_all(&layer_dir).unwrap();
    fs::write(layer_dir.join(SYSTEM_TOML), system).unwrap();
}

#[test]
fn a_type_takes_in_what_its_layers_hold() {
    let dir =
        checkout("include = [\"psst\"]\npackages = [\"base\"]\nservices = [\"sshd.service\"]\n");
    let hash = "a".repeat(64);
    layer(
        &dir,
        "psst",
        &format!(
            "packages = [\"jq\"]\nservices = [\"psst-relay.service\"]\n\
             etc_readers = {{ psst = [\"psst-relay.service\"] }}\n\
             [etc_checks]\n\"psst/relay.toml\" = [\"true\"]\n\
             [releases.psst]\nrepo = \"me/psst\"\nversion = \"1.2.0\"\n\
             binaries.psst-relay = {{ asset = \"psst-relay\", sha256 = \"{hash}\" }}\n"
        ),
        &["psst/relay.toml"],
    );
    let fleet = load(&dir, &[], &intel()).unwrap();
    assert_eq!(fleet.system.packages, ["base", "jq"]);
    assert_eq!(
        fleet.system.services,
        ["sshd.service", "psst-relay.service"]
    );
    assert!(fleet.system.releases.contains_key("psst"));
    let relay = Path::new("psst/relay.toml");
    assert!(fleet.etc.contains(relay));
    assert_eq!(fleet.layer(relay), Some("psst"));
    assert_eq!(fleet.layer(Path::new("locale.conf")), None);
    assert_eq!(fs::read(fleet.etc_source(relay)).unwrap(), b"psst");
    assert_eq!(
        fleet.etc_system_path(relay),
        dir.path().join("layers/psst/system.toml")
    );
    assert_eq!(
        fleet.readers(&[&Path::new("/etc").join(relay)]),
        ["psst-relay.service"]
    );
}

#[test]
fn a_layer_shares_nothing_twice_and_holds_no_secret() {
    let including = |text: &str| checkout(&format!("include = [\"base\"]\n{text}"));
    refused(&including(""), &[], &intel(), "includes the layer base");

    let both = including("");
    layer(&both, "base", "", &["locale.conf"]);
    refused(
        &both,
        &[],
        &intel(),
        "etc/locale.conf is both in the workstation type and in the base layer",
    );

    let twice = including("etc_modes = { \"locale.conf\" = \"600\" }\n");
    layer(
        &twice,
        "base",
        "etc_modes = { \"locale.conf\" = \"640\" }\n",
        &[],
    );
    refused(
        &twice,
        &[],
        &intel(),
        "the base layer sets [etc_modes] \"locale.conf\"",
    );

    let secret = including("");
    layer(&secret, "base", "", &["token.age"]);
    refused(&secret, &[], &intel(), "a layer can't hold");

    let typed = including("");
    layer(&typed, "base", "[options.a]\npackages = [\"x\"]\n", &[]);
    refused(&typed, &[], &intel(), "which only a type sets");

    let outside = checkout("include = [\"../types\"]\n");
    refused(&outside, &[], &intel(), "isn't a plain name");
}

#[test]
fn a_linked_etc_secret_is_not_treated_as_a_symlink() {
    let dir = checkout("");
    let etc = dir.path().join("types/workstation/etc");
    fs::create_dir_all(etc.join("bunker")).unwrap();
    fs::create_dir_all(dir.path().join("shared/.secrets")).unwrap();
    fs::write(dir.path().join("shared/.secrets/password.age"), "sealed").unwrap();
    std::os::unix::fs::symlink(
        "../../../../shared/.secrets/password.age",
        etc.join("bunker/password.age"),
    )
    .unwrap();
    std::os::unix::fs::symlink(
        "/run/systemd/resolve/stub-resolv.conf",
        etc.join("resolv.conf"),
    )
    .unwrap();

    let repo = Repo::new(dir.path().to_path_buf(), "workstation", &[], &intel()).unwrap();
    assert!(!repo.etc_is_link(Path::new("bunker/password")).unwrap());
    assert!(repo.etc_is_link(Path::new("resolv.conf")).unwrap());
}

#[test]
fn etc_templates_and_root_secrets_are_tracked_and_checked() {
    let dir = checkout("");
    let etc = dir.path().join("types/workstation/etc");
    fs::create_dir_all(etc.join(".secrets")).unwrap();
    fs::write(etc.join(".secrets/snitch-desk.key.age"), "sealed").unwrap();
    fs::write(etc.join("snitch.toml.tmpl"), "name = \"{{ .machine }}\"\n").unwrap();
    fs::write(
        etc.join("snitch.key.tmpl"),
        "{{ include \".secrets/snitch-desk.key.age\" | decrypt }}",
    )
    .unwrap();

    let repo = Repo::new(dir.path().to_path_buf(), "workstation", &[], &intel()).unwrap();
    assert!(repo.etc.contains(Path::new("snitch.toml")));
    assert!(repo.etc.contains(Path::new("snitch.key")));
    assert!(!repo.etc.contains(Path::new(".secrets/snitch-desk.key")));
    assert!(repo.template_etc.contains(Path::new("snitch.toml")));
    assert!(repo.template_etc.contains(Path::new("snitch.key")));
    assert!(!repo.secret_etc.contains(Path::new("snitch.toml")));
    assert!(repo.secret_etc.contains(Path::new("snitch.key")));
    assert_eq!(
        repo.etc_source(Path::new("snitch.toml")),
        etc.join("snitch.toml.tmpl")
    );
    assert_eq!(
        repo.etc_source(Path::new("snitch.key")),
        etc.join("snitch.key.tmpl")
    );
    assert_eq!(repo.etc_mode(Path::new("snitch.toml")).unwrap().0, 0o644);
    assert_eq!(repo.etc_mode(Path::new("snitch.key")).unwrap().0, 0o600);
    assert_eq!(
        etc_secrets(&dir.path().join("types/workstation")).unwrap(),
        vec![etc.join(".secrets/snitch-desk.key.age")]
    );

    fs::write(etc.join(".secrets/plain.txt"), "oops").unwrap();
    refused(&dir, &[], &intel(), "isn't encrypted");
    fs::remove_file(etc.join(".secrets/plain.txt")).unwrap();

    fs::write(etc.join("snitch.toml"), "plain").unwrap();
    refused(&dir, &[], &intel(), "declared more than once");
}

#[test]
fn layers_allow_etc_templates_but_not_dot_secrets() {
    let dir = checkout("include = [\"psst\"]\n");
    let layer_etc = dir.path().join("layers/psst/etc");
    fs::create_dir_all(&layer_etc).unwrap();
    fs::write(dir.path().join("layers/psst/system.toml"), "").unwrap();
    fs::write(
        layer_etc.join("snitch.toml.tmpl"),
        "name = \"{{ .machine }}\"\n",
    )
    .unwrap();
    fs::write(
        layer_etc.join("snitch.key.tmpl"),
        "{{ include \".secrets/snitch.key.age\" | decrypt }}",
    )
    .unwrap();

    let repo = Repo::new(dir.path().to_path_buf(), "workstation", &[], &intel()).unwrap();
    assert!(repo.template_etc.contains(Path::new("snitch.toml")));
    assert!(repo.template_etc.contains(Path::new("snitch.key")));
    assert!(repo.secret_etc.contains(Path::new("snitch.key")));
    assert_eq!(repo.layer(Path::new("snitch.toml")), Some("psst"));

    fs::create_dir_all(layer_etc.join(".secrets")).unwrap();
    fs::write(layer_etc.join(".secrets/key.age"), "sealed").unwrap();
    refused(&dir, &[], &intel(), "a layer can't hold");
}
