use super::*;
use crate::{
    secrets::Keys,
    services::{Image, Pin, load, state::Step},
};
use std::{cell::RefCell, collections::VecDeque, os::unix::fs::MetadataExt};

const A: &str = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const B: &str = "sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn with_parts(verb: &str, parts: &[PathBuf]) -> String {
    let parts: Vec<String> = parts.iter().map(|p| p.display().to_string()).collect();
    [&[verb.to_owned()][..], &parts].concat().join(" ")
}

#[derive(Default)]
struct Fake {
    calls: RefCell<Vec<String>>,
    envs: RefCell<Vec<Vec<(String, String)>>>,
    health: RefCell<VecDeque<Health>>,
    checks: RefCell<Vec<BTreeMap<String, Check>>>,
    snapshot_fails: bool,
    restore_fails: bool,
    registry: Option<String>,
    app: serde_json::Value,
    image_user: String,
    image_files: BTreeMap<String, String>,
}

impl Fake {
    fn log(&self, call: impl Into<String>) {
        self.calls.borrow_mut().push(call.into());
    }

    fn calls(&self) -> Vec<String> {
        self.calls.take()
    }
}

impl Engine for Fake {
    fn config(&self, project: &Project) -> Result<serde_json::Value> {
        let text = fs::read_to_string(project.dir.join(OVERRIDE))?;
        self.log("config");
        let mut config: serde_json::Value = serde_json::from_str(&text)?;
        for service in config["services"].as_object_mut().unwrap().values_mut() {
            service["networks"] = serde_json::json!({ "default": null });
        }
        for (key, value) in self.app.as_object().into_iter().flatten() {
            config["services"]["app"][key] = value.clone();
        }
        Ok(config)
    }
    fn pull(&self, _: &Project) -> Result<()> {
        self.log("pull");
        Ok(())
    }
    fn up(&self, project: &Project) -> Result<()> {
        let text = fs::read_to_string(project.dir.join(OVERRIDE))?;
        let config: serde_json::Value = serde_json::from_str(&text)?;
        let image = config["services"]["app"]["image"].as_str().unwrap();
        self.envs.borrow_mut().push(project.env.clone());
        self.log(format!("up {}", image.split('@').next().unwrap()));
        Ok(())
    }
    fn stop(&self, _: &str) -> Result<()> {
        self.log("stop");
        Ok(())
    }
    fn start(&self, _: &str) -> Result<()> {
        self.log("start");
        Ok(())
    }
    fn down(&self, _: &str) -> Result<()> {
        self.log("down");
        Ok(())
    }
    fn health(&self, _: &str, checks: &BTreeMap<String, Check>) -> Result<Health> {
        self.checks.borrow_mut().push(checks.clone());
        Ok(self
            .health
            .borrow_mut()
            .pop_front()
            .unwrap_or(Health::Healthy))
    }
    fn snapshot(&self, _: &str, _: &Path, parts: &[PathBuf]) -> Result<()> {
        self.log(with_parts("snapshot", parts));
        match self.snapshot_fails {
            true => anyhow::bail!("the disk is full"),
            false => Ok(()),
        }
    }
    fn restore(&self, _: &str, _: &Path, parts: &[PathBuf]) -> Result<()> {
        self.log(with_parts("restore", parts));
        match self.restore_fails {
            true => anyhow::bail!("the machine shut down"),
            false => Ok(()),
        }
    }
    fn drop_snapshot(&self, _: &str) -> Result<()> {
        self.log("drop snapshot");
        Ok(())
    }
    fn image_user(&self, _: &str) -> Result<String> {
        Ok(self.image_user.clone())
    }
    fn image_file(&self, _: &str, path: &str) -> Result<String> {
        self.log(format!("read {path}"));
        Ok(self.image_files[path].clone())
    }
    fn give(&self, _: &Path, owners: &crate::services::owner::Owners) -> Result<()> {
        for (mount, owner) in owners {
            self.log(format!("give {} {owner}", mount.display()));
        }
        Ok(())
    }
    fn link(&self, network: &str) -> Result<()> {
        self.log(format!("link {network}"));
        Ok(())
    }
    fn confirm(&self, _: &str, _: &Image, pin: &Pin) -> Result<Option<String>> {
        self.log("confirm");
        Ok(match &self.registry {
            Some(digest) if *digest != pin.digest => Some(format!("the registry gives {digest}")),
            _ => None,
        })
    }
}

struct World {
    _dir: tempfile::TempDir,
    fleet: PathBuf,
    places: Places,
    unconfirmed: Unconfirmed,
    saved: Option<Deployed>,
}

impl World {
    fn new() -> World {
        let dir = tempfile::tempdir().unwrap();
        let fleet = dir.path().join("type");
        let meta = fs::metadata(dir.path()).unwrap();
        let places = Places {
            projects: dir.path().join("projects"),
            data: dir.path().join("srv"),
            owner: (meta.uid(), meta.gid()),
            lookup: |_| Ok(Vec::new()),
        };
        World {
            _dir: dir,
            fleet,
            places,
            unconfirmed: Unconfirmed::default(),
            saved: None,
        }
    }

    fn pin(&self, version: &str, digest: &str) -> Service {
        self.pin_with(version, digest, "")
    }

    fn pin_with(&self, version: &str, digest: &str, extra: &str) -> Service {
        let dir = self.fleet.join("services/app");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("service.toml"),
            format!(
                "[images.app]\nimage = \"app\"\nversion = \"{version}\"\ndigest = \"{digest}\"\n{extra}"
            ),
        )
        .unwrap();
        fs::write(dir.join(COMPOSE), "services: {app: {}}\n").unwrap();
        fs::write(dir.join("app.conf"), format!("version {version}\n")).unwrap();
        load(&self.fleet).unwrap().remove(0)
    }

    fn deploy(
        &mut self,
        engine: &Fake,
        service: &Service,
        before: Option<&Deployed>,
    ) -> (Deployed, Outcome) {
        self.attempt(engine, service, before).unwrap()
    }

    fn attempt(
        &mut self,
        engine: &Fake,
        service: &Service,
        before: Option<&Deployed>,
    ) -> Result<(Deployed, Outcome)> {
        let rendered = service.render(&Keys::default()).unwrap();
        let wanted = Wanted {
            service,
            key: "server/app".into(),
            fleet: fingerprint(service, &rendered),
            rendered: &rendered,
            overwrite: Vec::new(),
        };
        let mut saved = None;
        let result = deploy(
            engine,
            &self.places,
            &wanted,
            before,
            &mut self.unconfirmed,
            &mut |entry| {
                saved = Some(entry.clone());
                Ok(())
            },
        );
        self.saved = saved;
        result
    }
}

#[test]
fn a_new_service_gets_its_files_and_its_data_folder_then_starts() {
    let mut world = World::new();
    let engine = Fake::default();
    let service = world.pin("1.0.0", A);
    let (entry, outcome) = world.deploy(&engine, &service, None);
    assert_eq!(outcome, Outcome::Started);
    assert_eq!(engine.calls(), ["config", "pull", "up app:1.0.0"]);
    let project = world.places.project("app");
    assert_eq!(
        fs::read_to_string(project.join("app.conf")).unwrap(),
        "version 1.0.0\n"
    );
    assert_eq!(fs::metadata(&project).unwrap().mode() & 0o777, 0o750);
    assert_eq!(
        fs::metadata(world.places.data("app")).unwrap().mode() & 0o777,
        0o700
    );
    assert_eq!(entry.running, service.pins());
    assert_eq!(entry.files.len(), 2);
}

#[test]
fn a_first_start_keeps_the_data_already_in_its_folder() {
    let mut world = World::new();
    let engine = Fake::default();
    let data = world.places.data("app");
    fs::create_dir_all(data.join("db")).unwrap();
    fs::write(data.join("db/main.sqlite"), "moved").unwrap();
    std::os::unix::fs::symlink("/etc/hostname", data.join("db/elsewhere")).unwrap();
    fs::set_permissions(&data, fs::Permissions::from_mode(0o755)).unwrap();
    let (_, outcome) = world.deploy(&engine, &world.pin("1.0.0", A), None);
    assert_eq!(outcome, Outcome::Started);
    assert_eq!(
        fs::read_to_string(data.join("db/main.sqlite")).unwrap(),
        "moved"
    );
    assert!(
        fs::symlink_metadata(data.join("db/elsewhere"))
            .unwrap()
            .is_symlink()
    );
    assert_eq!(fs::metadata(&data).unwrap().mode() & 0o777, 0o700);
}

#[test]
fn an_update_snapshots_the_data_and_a_failed_one_rolls_back_for_good() {
    let mut world = World::new();
    let engine = Fake::default();
    let (first, _) = world.deploy(&engine, &world.pin("1.0.0", A), None);
    engine.calls();

    let (second, outcome) = world.deploy(&engine, &world.pin("1.0.1", B), Some(&first));
    assert_eq!(outcome, Outcome::Updated);
    assert_eq!(
        engine.calls(),
        [
            "config",
            "pull",
            "stop",
            "snapshot",
            "up app:1.0.1",
            "drop snapshot"
        ]
    );

    engine
        .health
        .borrow_mut()
        .push_back(Health::Unhealthy(Failure::plain("app reports unhealthy")));
    let broken = world.pin("1.0.2", A);
    let (third, outcome) = world.deploy(&engine, &broken, Some(&second));
    assert_eq!(
        outcome,
        Outcome::RolledBack(Failure::plain("app reports unhealthy"))
    );
    assert_eq!(
        engine.calls(),
        [
            "config",
            "pull",
            "stop",
            "snapshot",
            "up app:1.0.2",
            "stop",
            "restore",
            "up app:1.0.1",
            "drop snapshot"
        ]
    );
    assert_eq!(third.running, second.running);
    assert!(
        third
            .failed
            .contains(&("app".into(), broken.images["app"].pin()))
    );

    let (fourth, outcome) = world.deploy(&engine, &broken, Some(&third));
    assert_eq!(outcome, Outcome::Blocked("images.app 1.0.2".into()));
    assert!(engine.calls().is_empty());
    assert_eq!(fourth.running, second.running);
}

#[test]
fn each_version_is_watched_with_its_own_health_check() {
    let mut world = World::new();
    let engine = Fake::default();
    let old = world.pin_with("1.0.0", A, "health = \"http://localhost/old\"\n");
    let (first, _) = world.deploy(&engine, &old, None);
    engine.checks.take();
    engine
        .health
        .borrow_mut()
        .push_back(Health::Unhealthy(Failure::plain(
            "app fails its health check",
        )));
    let new = world.pin_with("1.0.1", B, "health = [\"pg_isready\"]\n");
    let (_, outcome) = world.deploy(&engine, &new, Some(&first));
    assert!(matches!(outcome, Outcome::RolledBack(_)));
    let checked = |check: Check| BTreeMap::from([("app".to_owned(), check)]);
    assert_eq!(
        engine.checks.take(),
        [
            checked(Check::Command(vec!["pg_isready".into()])),
            checked(Check::Url("http://localhost/old".into())),
        ]
    );
}

#[test]
fn a_rollback_hands_the_old_version_its_own_secrets() {
    let mut world = World::new();
    let engine = Fake::default();
    let (first, _) = world.deploy(&engine, &world.pin("1.0.0", A), None);
    let secrets = world.places.project("app").join(SECRETS);
    fs::create_dir_all(&secrets).unwrap();
    fs::write(secrets.join("db-password"), "old\n").unwrap();
    engine.envs.take();

    engine
        .health
        .borrow_mut()
        .push_back(Health::Unhealthy(Failure::plain("app reports unhealthy")));
    let (_, outcome) = world.deploy(&engine, &world.pin("1.0.1", B), Some(&first));
    assert_eq!(
        outcome,
        Outcome::RolledBack(Failure::plain("app reports unhealthy"))
    );
    let old = vec![("SECRET_DB_PASSWORD".to_owned(), "old".to_owned())];
    assert_eq!(engine.envs.take(), [Vec::new(), old]);
}

#[test]
fn an_update_snapshots_the_parts_either_version_names() {
    let mut world = World::new();
    let engine = Fake::default();
    let snapshotting = |world: &World, parts: &str, version: &str| {
        world.pin(version, A);
        let toml = world.fleet.join("services/app/service.toml");
        let text = fs::read_to_string(&toml).unwrap();
        fs::write(&toml, format!("snapshot = [{parts}]\n{text}")).unwrap();
        load(&world.fleet).unwrap().remove(0)
    };
    let (first, _) = world.deploy(&engine, &world.pin("1.0.0", A), None);
    let (second, _) = world.deploy(
        &engine,
        &snapshotting(&world, "\"db\", \"conf/keys\"", "1.0.1"),
        Some(&first),
    );
    assert!(engine.calls().contains(&"snapshot".to_owned()));

    engine
        .health
        .borrow_mut()
        .push_back(Health::Unhealthy(Failure::plain("app reports unhealthy")));
    world.deploy(
        &engine,
        &snapshotting(&world, "\"db\"", "1.0.2"),
        Some(&second),
    );
    let calls = engine.calls();
    assert!(
        calls.contains(&"snapshot conf/keys db".to_owned()),
        "{calls:?}"
    );
    assert!(
        calls.contains(&"restore conf/keys db".to_owned()),
        "{calls:?}"
    );
}

#[test]
fn an_update_that_didn_t_finish_rolls_back_from_what_it_kept() {
    let mut world = World::new();
    let mut engine = Fake {
        restore_fails: true,
        ..Fake::default()
    };
    let (first, _) = world.deploy(&engine, &world.pin("1.0.0", A), None);
    engine.calls();
    engine
        .health
        .borrow_mut()
        .push_back(Health::Unhealthy(Failure::plain("app reports unhealthy")));
    let broken = world.pin("1.0.1", B);
    assert!(world.attempt(&engine, &broken, Some(&first)).is_err());
    let unfinished = world.saved.clone().unwrap();
    assert_eq!(unfinished.running, first.running);
    let update = unfinished.update.clone().unwrap();
    assert_eq!(update.to, broken.pins());
    assert_eq!(update.step, Step::Snapshotted);
    engine.calls();

    engine.restore_fails = false;
    let (entry, outcome) = world.deploy(&engine, &broken, Some(&unfinished));
    assert_eq!(
        outcome,
        Outcome::RolledBack(Failure::plain("its last update didn't finish"))
    );
    assert_eq!(
        engine.calls(),
        ["stop", "restore", "up app:1.0.0", "drop snapshot"]
    );
    assert_eq!(
        fs::read_to_string(world.places.project("app").join("app.conf")).unwrap(),
        "version 1.0.0\n"
    );
    assert!(!world.places.previous("app").exists());
    assert_eq!(entry.running, first.running);
    assert_eq!(entry.update, None);
    assert!(
        entry
            .failed
            .contains(&("app".into(), broken.images["app"].pin()))
    );
    let (_, outcome) = world.deploy(&engine, &broken, Some(&entry));
    assert_eq!(outcome, Outcome::Blocked("images.app 1.0.1".into()));
}

#[test]
fn an_edited_file_stays_and_a_dropped_service_leaves_its_data() {
    let mut world = World::new();
    let engine = Fake::default();
    let (first, _) = world.deploy(&engine, &world.pin("1.0.0", A), None);
    let conf = world.places.project("app").join("app.conf");
    fs::write(&conf, "mine\n").unwrap();
    assert_eq!(
        edited(&world.places, "app", &first).unwrap(),
        [PathBuf::from("app.conf")]
    );
    let (second, _) = world.deploy(&engine, &world.pin("1.0.1", B), Some(&first));
    assert_eq!(fs::read_to_string(&conf).unwrap(), "mine\n");

    fs::remove_file(&conf).unwrap();
    remove(&engine, &world.places, "app", &second).unwrap();
    assert!(
        engine
            .calls()
            .ends_with(&["down".to_owned(), "drop snapshot".to_owned()])
    );
    assert!(!world.places.project("app").exists());
    assert!(world.places.data("app").is_dir());
}

#[test]
fn a_pin_the_probe_set_waits_for_the_registry_to_agree() {
    let mut world = World::new();
    let mut engine = Fake {
        registry: Some(A.into()),
        ..Fake::default()
    };
    let (first, _) = world.deploy(&engine, &world.pin("1.0.0", A), None);
    engine.calls();
    let lying = world.pin("1.0.1", B);
    world.unconfirmed.note(
        "server/app",
        vec![("app".into(), lying.images["app"].pin())],
        true,
    );
    let (second, outcome) = world.deploy(&engine, &lying, Some(&first));
    assert_eq!(outcome, Outcome::Refused(format!("the registry gives {A}")));
    assert_eq!(engine.calls(), ["confirm"]);
    assert_eq!(second.running, first.running);

    engine.registry = Some(B.into());
    let (_, outcome) = world.deploy(&engine, &lying, Some(&second));
    assert_eq!(outcome, Outcome::Updated);
    assert!(
        !world
            .unconfirmed
            .waits("server/app", "app", &lying.images["app"].pin())
    );
}

#[test]
fn a_snapshot_that_fails_puts_the_old_version_back_without_touching_the_data() {
    let mut world = World::new();
    let engine = Fake {
        snapshot_fails: true,
        ..Fake::default()
    };
    let (first, _) = world.deploy(&engine, &world.pin("1.0.0", A), None);
    engine.calls();
    let (second, outcome) = world.deploy(&engine, &world.pin("1.0.1", B), Some(&first));
    assert_eq!(
        outcome,
        Outcome::RolledBack(Failure::plain("the disk is full"))
    );
    assert_eq!(
        engine.calls(),
        [
            "config",
            "pull",
            "stop",
            "snapshot",
            "stop",
            "up app:1.0.0",
            "drop snapshot"
        ]
    );
    assert_eq!(second.running, first.running);
    assert_eq!(second.files, first.files);
}

#[test]
fn overwriting_an_edited_file_writes_the_fleets_version() {
    let mut world = World::new();
    let engine = Fake::default();
    let service = world.pin("1.0.0", A);
    let (first, _) = world.deploy(&engine, &service, None);
    let conf = world.places.project("app").join("app.conf");
    fs::write(&conf, "mine\n").unwrap();
    let rendered = service.render(&Keys::default()).unwrap();
    let wanted = Wanted {
        service: &service,
        key: "server/app".into(),
        fleet: fingerprint(&service, &rendered),
        rendered: &rendered,
        overwrite: vec![PathBuf::from("app.conf")],
    };
    deploy(
        &engine,
        &world.places,
        &wanted,
        Some(&first),
        &mut world.unconfirmed,
        &mut |_| Ok(()),
    )
    .unwrap();
    assert_eq!(fs::read_to_string(&conf).unwrap(), "version 1.0.0\n");
}

#[test]
fn a_service_facing_an_interface_follows_its_addresses_and_waits_without_one() {
    let mut world = World::new();
    let engine = Fake::default();
    world.pin("1.0.0", A);
    let toml = world.fleet.join("services/app/service.toml");
    let text = fs::read_to_string(&toml).unwrap();
    fs::write(&toml, format!("{text}ports.wg0 = [\"53/udp\"]\n")).unwrap();
    let service = load(&world.fleet).unwrap().remove(0);
    let (waiting, outcome) = world.deploy(&engine, &service, None);
    assert_eq!(outcome, Outcome::Waiting("wg0".into()));
    assert!(engine.calls().is_empty());
    assert!(waiting.running.is_empty());
    let recorded = waiting.waiting.clone().unwrap();
    assert_eq!(
        (recorded.interface.as_str(), &recorded.to),
        ("wg0", &service.pins())
    );

    world.places.lookup = |_| Ok(vec!["100.64.0.1".parse()?]);
    let (entry, outcome) = world.deploy(&engine, &service, Some(&waiting));
    assert_eq!(outcome, Outcome::Started);
    assert_eq!(entry.waiting, None);
    let host = |world: &World| {
        let text = fs::read_to_string(world.places.project("app").join(OVERRIDE)).unwrap();
        let config: serde_json::Value = serde_json::from_str(&text).unwrap();
        config["services"]["app"]["ports"][0]["host_ip"].clone()
    };
    assert_eq!(host(&world), "100.64.0.1");
    let mut state = crate::services::state::State::default();
    state.services.insert("app".into(), entry.clone());
    let start = |world: &World, facing: Option<&str>| {
        engine.calls();
        let started =
            crate::services::start::services(&engine, &world.places, &state, facing, &|_| true);
        assert!(started.failed.is_empty(), "{:?}", started.failed);
        engine.calls()
    };
    assert_eq!(start(&world, None), ["start"]);
    assert!(start(&world, Some("eth0")).is_empty());

    world.places.lookup = |_| Ok(vec!["100.64.0.2".parse()?]);
    assert_eq!(start(&world, Some("wg0")), ["up app:1.0.0"]);
    assert_eq!(host(&world), "100.64.0.2");

    world.places.lookup = |_| Ok(Vec::new());
    assert!(start(&world, None).is_empty());
    assert_eq!(host(&world), "100.64.0.2");

    world.pin("1.0.1", B);
    let text = fs::read_to_string(&toml).unwrap();
    fs::write(&toml, format!("{text}ports.wg0 = [\"53/udp\"]\n")).unwrap();
    let newer = load(&world.fleet).unwrap().remove(0);
    let (held, outcome) = world.deploy(&engine, &newer, Some(&entry));
    assert_eq!(outcome, Outcome::Waiting("wg0".into()));
    assert!(engine.calls().is_empty());
    assert_eq!(held.running, entry.running);
    world.places.lookup = |_| Ok(vec!["100.64.0.2".parse()?]);
    let (_, outcome) = world.deploy(&engine, &newer, Some(&held));
    assert_eq!(outcome, Outcome::Updated);
    assert_eq!(
        engine.calls(),
        [
            "config",
            "pull",
            "stop",
            "snapshot",
            "up app:1.0.1",
            "drop snapshot"
        ]
    );
}

#[test]
fn a_link_puts_the_reached_container_and_its_caller_container_on_one_network() {
    let mut world = World::new();
    let engine = Fake::default();
    world.pin("1.0.0", A);
    let app = world.fleet.join("services/app");
    let text = fs::read_to_string(app.join("service.toml")).unwrap();
    fs::write(
        app.join("service.toml"),
        format!("{text}callers = [\"gate/web\"]\n"),
    )
    .unwrap();
    let gate = world.fleet.join("services/gate");
    fs::create_dir_all(&gate).unwrap();
    fs::write(
        gate.join("service.toml"),
        text.replace("[images.app]", "[images.web]"),
    )
    .unwrap();
    fs::write(gate.join(COMPOSE), "services: {web: {}}\n").unwrap();
    let services = load(&world.fleet).unwrap();
    let override_of = |world: &World, name: &str| -> serde_json::Value {
        let text = fs::read_to_string(world.places.project(name).join(OVERRIDE)).unwrap();
        serde_json::from_str(&text).unwrap()
    };
    let unlinked = world.pin("1.0.0", A);
    let (before, _) = world.deploy(&engine, &unlinked, None);
    assert!(override_of(&world, "app").get("networks").is_none());
    engine.calls();

    let network = "link.app.app.gate.web";
    let (entry, outcome) = world.deploy(&engine, &services[0], Some(&before));
    assert_eq!(outcome, Outcome::Updated);
    assert_ne!(
        entry.fleet, before.fleet,
        "a new link redeploys the service"
    );
    let config = override_of(&world, "app");
    assert_eq!(config["networks"][network]["external"], true);
    assert_eq!(
        config["services"]["app"]["networks"][network]["aliases"],
        serde_json::json!(["app.app"])
    );
    let calls = engine.calls();
    let link = calls
        .iter()
        .position(|c| *c == format!("link {network}"))
        .unwrap();
    let up = calls.iter().position(|c| c.starts_with("up")).unwrap();
    assert!(
        link < up,
        "the network exists before the service starts: {calls:?}"
    );

    let mut state = crate::services::state::State::default();
    state.services.insert("app".into(), entry);
    let started = crate::services::start::services(&engine, &world.places, &state, None, &|_| true);
    assert!(started.failed.is_empty(), "{:?}", started.failed);
    assert_eq!(started.names, ["app"]);
    assert_eq!(engine.calls(), [format!("link {network}"), "start".into()]);
}

#[test]
fn the_data_a_non_root_image_mounts_goes_to_its_user() {
    let mut world = World::new();
    let data = world.places.data("app");
    let engine = Fake {
        app: serde_json::json!({ "volumes": [
            { "type": "bind", "source": data.join("db"), "target": "/db" },
            { "type": "bind", "source": world.places.project("app").join("app.conf"), "target": "/app.conf" },
        ]}),
        image_user: "node".into(),
        image_files: BTreeMap::from([(
            "/etc/passwd".into(),
            "root:x:0:0::/root:/bin/sh\nnode:x:1000:1001::/home/node:/bin/sh\n".into(),
        )]),
        ..Fake::default()
    };
    let (first, outcome) = world.deploy(&engine, &world.pin("1.0.0", A), None);
    assert_eq!(outcome, Outcome::Started);
    assert_eq!(
        engine.calls(),
        [
            "config",
            "pull",
            "read /etc/passwd",
            "give db 1000:1001",
            "up app:1.0.0"
        ]
    );

    world.deploy(&engine, &world.pin("1.0.1", B), Some(&first));
    let calls = engine.calls();
    let at = |call: &str| calls.iter().position(|c| c == call).unwrap();
    assert!(
        at("snapshot") < at("give db 1000:1001") && at("give db 1000:1001") < at("up app:1.0.1"),
        "an update gives the data once the old version stopped: {calls:?}"
    );
}

#[test]
fn prepare_only_stages_files_data_and_images_without_starting() {
    let world = World::new();
    let data = world.places.data("app");
    let engine = Fake {
        app: serde_json::json!({ "volumes": [
            { "type": "bind", "source": data.join("db"), "target": "/db" },
        ]}),
        image_user: "node".into(),
        image_files: BTreeMap::from([(
            "/etc/passwd".into(),
            "root:x:0:0::/root:/bin/sh\nnode:x:1000:1001::/home/node:/bin/sh\n".into(),
        )]),
        ..Fake::default()
    };
    let service = world.pin("1.0.0", A);
    let rendered = service.render(&Keys::default()).unwrap();
    let wanted = Wanted {
        service: &service,
        key: "server/app".into(),
        rendered: &rendered,
        fleet: fingerprint(&service, &rendered),
        overwrite: Vec::new(),
    };
    let mut unconfirmed = Unconfirmed::default();
    prepare_only(&engine, &world.places, &wanted, &mut unconfirmed).unwrap();
    assert_eq!(
        engine.calls(),
        ["config", "pull", "read /etc/passwd", "give db 1000:1001"]
    );
    assert!(world.places.project("app").join(COMPOSE).is_file());
    assert!(world.places.project("app").join(OVERRIDE).is_file());
    assert!(world.places.data("app").is_dir());
}

fn running(images: &[(&str, &str, &str)]) -> Deployed {
    Deployed {
        running: images
            .iter()
            .map(|(image, version, digest)| {
                let pin = Pin {
                    version: (*version).into(),
                    digest: (*digest).into(),
                };
                ((*image).to_owned(), pin)
            })
            .collect(),
        ..Deployed::default()
    }
}

fn title(outcome: &Outcome, before: Option<&Deployed>, after: &Deployed) -> String {
    report_text(outcome, before, after)
        .lines()
        .next()
        .unwrap()
        .to_owned()
}

#[test]
fn a_service_title_says_what_moved_without_naming_the_service() {
    let one = running(&[("app", "1.0.0", A)]);
    let moved = running(&[("app", "1.0.1", B)]);
    let rebuilt = running(&[("app", "1.0.0", B)]);
    assert_eq!(title(&Outcome::Started, None, &one), "Installed 1.0.0");
    assert_eq!(
        title(&Outcome::Updated, Some(&one), &moved),
        "Updated 1.0.0 → 1.0.1"
    );
    assert_eq!(
        title(&Outcome::Updated, Some(&one), &rebuilt),
        "Refreshed app 1.0.0 (new build, same version)"
    );
    assert_eq!(
        title(&Outcome::Updated, Some(&one), &one),
        "Applied new settings"
    );
    let two = running(&[("app", "1.0.0", A), ("db", "16", A)]);
    let both = running(&[("app", "1.0.1", B), ("db", "16", A)]);
    assert_eq!(
        title(&Outcome::Updated, Some(&two), &both),
        "Updated app 1.0.0 → 1.0.1"
    );
}

#[test]
fn a_failed_start_puts_the_full_reason_in_the_body() {
    let one = running(&[("app", "1.0.0", A)]);
    let failure = Failure::compose(&anyhow::anyhow!("docker compose up failed"));
    let text = report_text(&Outcome::RolledBack(failure), Some(&one), &one);
    assert_eq!(
        text.lines().take(3).collect::<Vec<_>>(),
        [
            "Update failed and rolled back: docker compose couldn't start it",
            "",
            "docker compose up failed"
        ]
    );
    let crashed = Failure {
        said: "server crashed and restarted".into(),
        full: "app-server-1 crashed and restarted".into(),
    };
    assert_eq!(
        title(&Outcome::Unhealthy(crashed), None, &one),
        "Started, but server crashed and restarted"
    );
}
