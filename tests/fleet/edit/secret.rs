use super::*;
use crate::{
    fleet::{Repo, SYSTEM_TOML},
    secrets::Keys,
    services::tests::toml,
    support,
};

fn fleet(dir: &std::path::Path, root: &age::x25519::Identity) -> (Fleet, age::x25519::Identity) {
    let server = dir.join("types/server");
    fs::create_dir_all(server.join("etc")).unwrap();
    fs::write(server.join(SYSTEM_TOML), "").unwrap();
    support::machine(
        dir,
        "minipc",
        &format!(
            "type = \"server\"\n[keys]\nage = \"{}\"\n",
            root.to_public()
        ),
    );
    for service in ["app", "web"] {
        let dir = server.join(SERVICES).join(service);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(SERVICE_TOML), toml("1.0.0")).unwrap();
        fs::write(dir.join("compose.yaml"), "services: {app: {}}\n").unwrap();
    }
    let recovery = support::name_recovery(dir);
    let repo = Repo::new(dir.to_path_buf(), "server", &[], &Default::default()).unwrap();
    (Fleet::of(repo, &support::current_user()), recovery)
}

fn opens(key: &age::x25519::Identity, path: &std::path::Path) -> String {
    let mut keys = Keys::default();
    keys.push(key.clone());
    String::from_utf8(keys.decrypt(path).unwrap()).unwrap()
}

#[test]
fn a_secret_is_for_the_types_root_list_and_the_recovery_key() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = age::x25519::Identity::generate();
    let (fleet, recovery) = fleet(dir.path(), &root);
    let wanted = Wanted::parse("app", "db-password", "server").unwrap();
    set(&fleet, &wanted, &mut Prompt::answering("hunter2\n")).unwrap();
    let path = dir
        .path()
        .join("types/server/services/app/secrets/db-password.age");
    assert_eq!(opens(&root, &path), "hunter2");
    assert_eq!(opens(&recovery, &path), "hunter2");
}

#[test]
fn a_secret_names_a_service_the_fleet_has() {
    let dir = tempfile::TempDir::new().unwrap();
    let (fleet, _) = fleet(dir.path(), &age::x25519::Identity::generate());
    let wanted = Wanted::parse("server/db", "key", "workstation").unwrap();
    assert_eq!(wanted.shown(), "server/db");
    let err = set(&fleet, &wanted, &mut Prompt::answering("x\n")).unwrap_err();
    assert!(err.to_string().contains("no service server/db"), "{err}");
    assert!(Wanted::parse("app", "../key", "server").is_err());
    assert!(Wanted::parse("../app", "key", "server").is_err());
}

fn both(services: &[&str]) -> Vec<Wanted> {
    let services: Vec<String> = services.iter().map(|s| s.to_string()).collect();
    Wanted::parse_all(&services, "token", "server").unwrap()
}

fn secret_of(dir: &std::path::Path, service: &str) -> PathBuf {
    dir.join(format!("types/server/services/{service}/secrets/token.age"))
}

#[test]
fn several_services_are_parsed_once_each() {
    let wanted = both(&["app", "server/web"]);
    let shown: Vec<String> = wanted.iter().map(Wanted::shown).collect();
    assert_eq!(shown, ["server/app", "server/web"]);
    let twice = ["app".to_owned(), "server/app".to_owned()];
    let Err(err) = Wanted::parse_all(&twice, "token", "server") else {
        panic!("a service named twice");
    };
    assert!(
        err.to_string().contains("server/app is named twice"),
        "{err}"
    );
}

#[test]
fn several_services_link_one_shared_secret() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = age::x25519::Identity::generate();
    let (fleet, recovery) = fleet(dir.path(), &root);
    let wanted = both(&["app", "web"]);
    share(
        &fleet,
        &wanted,
        "token",
        &mut Prompt::answering("hunter2\n"),
    )
    .unwrap();
    let shared = dir.path().join("shared/.secrets/token.age");
    for service in ["app", "web"] {
        let link = fs::read_link(secret_of(dir.path(), service)).unwrap();
        assert_eq!(link, Path::new("../../../../../shared/.secrets/token.age"));
    }
    assert_eq!(opens(&root, &shared), "hunter2");
    assert_eq!(opens(&recovery, &shared), "hunter2");
}

#[test]
fn sharing_checks_every_service_before_the_value() {
    let dir = tempfile::TempDir::new().unwrap();
    let (fleet, _) = fleet(dir.path(), &age::x25519::Identity::generate());
    let wanted = both(&["app", "db"]);
    let err = share(&fleet, &wanted, "token", &mut Prompt::answering("")).unwrap_err();
    assert!(err.to_string().contains("no service server/db"), "{err}");
}

#[test]
fn sharing_asks_before_replacing_a_value() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = age::x25519::Identity::generate();
    let (fleet, _) = fleet(dir.path(), &root);
    let own = secret_of(dir.path(), "app");
    fs::create_dir_all(own.parent().unwrap()).unwrap();
    fs::write(&own, "old").unwrap();
    let wanted = both(&["app", "web"]);
    let err = share(&fleet, &wanted, "token", &mut Prompt::answering("n\n")).unwrap_err();
    assert!(err.to_string().contains("stays as it was"), "{err}");
    assert_eq!(fs::read_to_string(&own).unwrap(), "old");
    assert!(!secret_of(dir.path(), "web").exists());

    share(
        &fleet,
        &wanted,
        "token",
        &mut Prompt::answering("y\nfirst\n"),
    )
    .unwrap();
    assert!(is_link(&own));
    let err = share(&fleet, &wanted, "token", &mut Prompt::answering("n\n")).unwrap_err();
    assert!(
        err.to_string()
            .contains("shared/.secrets/token.age stays as it was"),
        "{err}"
    );
    share(
        &fleet,
        &wanted,
        "token",
        &mut Prompt::answering("y\nsecond\n"),
    )
    .unwrap();
    let shared = dir.path().join("shared/.secrets/token.age");
    assert_eq!(opens(&root, &shared), "second");
}
