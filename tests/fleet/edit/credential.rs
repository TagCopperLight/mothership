use super::*;
use crate::{
    fleet::{Repo, SYSTEM_TOML},
    secrets::Keys,
    support,
};
use std::path::Path;

fn sample(
    dir: &Path,
    root: &age::x25519::Identity,
    private: bool,
) -> (Fleet, age::x25519::Identity) {
    let server = dir.join("types/server");
    fs::create_dir_all(server.join("etc")).unwrap();
    let release = "[releases.app]\nrepo = \"me/app\"\nversion = \"1.0.0\"\nbinaries.app = { asset = \"app\", sha256 = \"0000000000000000000000000000000000000000000000000000000000000000\" }\n";
    let release = match private {
        true => release.replace("version =", "private = true\nversion ="),
        false => release.to_owned(),
    };
    fs::write(server.join(SYSTEM_TOML), release).unwrap();
    support::machine(
        dir,
        "minipc",
        &format!(
            "type = \"server\"\n[keys]\nage = \"{}\"\n",
            root.to_public()
        ),
    );
    let recovery = support::name_recovery(dir);
    let repo = Repo::new(dir.to_path_buf(), "server", &[], &Default::default()).unwrap();
    let mut fleet = Fleet::of(repo, &support::current_user());
    fleet.root_keys.push(root.clone());
    (fleet, recovery)
}

fn opens(key: &age::x25519::Identity, path: &Path) -> String {
    let mut keys = Keys::default();
    keys.push(key.clone());
    String::from_utf8(keys.decrypt(path).unwrap()).unwrap()
}

#[test]
fn a_credential_opens_for_the_types_using_it_and_the_recovery_key() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = age::x25519::Identity::generate();
    let (fleet, recovery) = sample(dir.path(), &root, true);
    set(&fleet, Host::GitHub, &mut Prompt::answering("ghp_x\ny\n")).unwrap();
    let path = dir.path().join("credentials/github.com.age");
    assert_eq!(opens(&root, &path), "ghp_x");
    assert_eq!(opens(&recovery, &path), "ghp_x");
    set(&fleet, Host::GitHub, &mut Prompt::answering("\ny\n")).unwrap();
    assert_eq!(opens(&root, &path), "ghp_x");
    let err = set(&fleet, Host::GitHub, &mut Prompt::answering("ghp_y\nn\n")).unwrap_err();
    assert!(err.to_string().contains("stays as it was"), "{err}");
    assert_eq!(opens(&root, &path), "ghp_x");
}

#[test]
fn a_credential_needs_a_type_using_it() {
    let dir = tempfile::TempDir::new().unwrap();
    let (fleet, _) = sample(dir.path(), &age::x25519::Identity::generate(), false);
    let err = set(&fleet, Host::GitHub, &mut Prompt::answering("ghp_x\ny\n")).unwrap_err();
    assert!(err.to_string().contains("no type marks"), "{err}");
}
