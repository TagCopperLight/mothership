use super::*;
use crate::{
    fleet::{MANIFEST, homes},
    support,
};
use std::fs;

const RELEASE: &str = "[releases.app]\nrepo = \"me/app\"\nversion = \"1.0.0\"\nprivate = true\nbinaries.app = { asset = \"app\", sha256 = \"0000000000000000000000000000000000000000000000000000000000000000\" }\n";

fn system(dir: &Path, folder: &str, text: &str) {
    let path = dir.join(folder).join(SYSTEM_TOML);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn image(dir: &Path, type_name: &str, private: bool) {
    let service = dir.join(format!("types/{type_name}/services/app"));
    fs::create_dir_all(&service).unwrap();
    let mut text = crate::services::tests::toml("1.0.0");
    if private {
        text.push_str("private = true\n");
    }
    fs::write(service.join(crate::services::SERVICE_TOML), text).unwrap();
    fs::write(service.join("compose.yaml"), "services: {app: {}}\n").unwrap();
}

fn sample() -> tempfile::TempDir {
    let dir = tempfile::TempDir::new().unwrap();
    let path = dir.path();
    support::name_recovery(path);
    system(path, "layers/app", RELEASE);
    system(path, "types/server", "include = [\"app\"]\n");
    system(
        path,
        "types/laptop",
        &RELEASE.replace("private = true\n", ""),
    );
    system(path, "types/desktop", "");
    image(path, "server", false);
    image(path, "desktop", true);
    dir
}

#[test]
fn a_host_is_github_or_ghcr() {
    assert_eq!(Host::parse("github.com").unwrap(), Host::GitHub);
    assert_eq!(Host::parse("ghcr.io").unwrap(), Host::Ghcr);
    assert!(Host::parse("gitlab.com").is_err());
    assert_eq!(Host::of_image("ghcr.io/me/app"), Some(Host::Ghcr));
    assert_eq!(Host::of_image("docker.io/me/app"), None);
}

#[test]
fn only_types_with_a_private_source_on_the_host_open_its_credential() {
    let dir = sample();
    assert_eq!(types_using(dir.path(), Host::GitHub).unwrap(), ["server"]);
    assert_eq!(types_using(dir.path(), Host::Ghcr).unwrap(), ["desktop"]);
    assert_eq!(
        readers(dir.path(), Host::GitHub).unwrap(),
        [Reader::Root("server".into())]
    );
}

#[test]
fn the_probes_machine_opens_every_credential() {
    let dir = sample();
    let manifest = dir.path().join(MANIFEST);
    let text = fs::read_to_string(&manifest).unwrap() + "\n[probe]\nhost = \"minipc\"\n";
    fs::write(&manifest, text).unwrap();
    assert_eq!(
        readers(dir.path(), Host::Ghcr).unwrap(),
        [
            Reader::Root("desktop".into()),
            Reader::Machine("minipc".into())
        ]
    );
    let path = path(dir.path(), Host::Ghcr);
    assert_eq!(host_of(dir.path(), &path), Some(Host::Ghcr));
    assert_eq!(
        homes::owners(dir.path(), &path).unwrap(),
        readers(dir.path(), Host::Ghcr).unwrap()
    );
}
