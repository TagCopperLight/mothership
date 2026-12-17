use super::*;
use crate::release::{Binary, File};
use std::cell::RefCell;

struct Machine {
    dir: tempfile::TempDir,
    states: RefCell<BTreeMap<Scope, Vec<(&'static str, u64)>>>,
    restarted: RefCell<Vec<(Scope, String)>>,
}

impl Machine {
    fn new(states: &[(&'static str, u64)]) -> Machine {
        Machine::with_scopes([(Scope::System, states)])
    }

    fn with_scopes<const N: usize>(scopes: [(Scope, &[(&'static str, u64)]); N]) -> Machine {
        Machine {
            dir: tempfile::tempdir().unwrap(),
            states: RefCell::new(
                scopes
                    .into_iter()
                    .map(|(scope, states)| (scope, states.to_vec()))
                    .collect(),
            ),
            restarted: RefCell::default(),
        }
    }

    fn path(&self) -> PathBuf {
        self.dir.path().join("psst-relay")
    }

    fn show(&self, scope: &Scope, units: &[&str]) -> Result<Vec<Shown>> {
        let mut all = self.states.borrow_mut();
        let Some(states) = all.get_mut(scope) else {
            return Ok(Vec::new());
        };
        if states.is_empty() {
            return Ok(Vec::new());
        }
        let (active, restarts) = if states.len() > 1 {
            states.remove(0)
        } else {
            states[0]
        };
        if active.is_empty() {
            return Ok(Vec::new());
        }
        Ok(units
            .iter()
            .map(|unit| Shown {
                unit: (*unit).to_owned(),
                active: active.to_owned(),
                restarts,
                programs: match *unit {
                    "psst-relay.service" | "psst.service" => vec![self.path()],
                    _ => vec![PathBuf::from("/usr/bin/sshd")],
                },
            })
            .collect())
    }
}

fn releases(sha256: &str) -> BTreeMap<String, Release> {
    BTreeMap::from([(
        "psst".to_owned(),
        Release {
            repo: "me/psst".into(),
            version: "1.3.0".into(),
            private: false,
            binaries: BTreeMap::from([(
                "psst-relay".to_owned(),
                Binary::single("psst-relay-x86_64", sha256),
            )]),
        },
    )])
}

fn run_with(
    machine: &Machine,
    services: &[(Scope, &[String])],
    failed: &mut State,
    changes: &[&Change],
) -> Result<(Vec<String>, Vec<String>, Option<String>)> {
    let releases = releases(&crate::util::hash::sha256(b"new"));
    let get = |release: &Release, file: &File| {
        assert_eq!(
            (release.version.as_str(), file.asset.as_str()),
            ("1.3.0", "psst-relay-x86_64")
        );
        Ok(b"new".to_vec())
    };
    let units = Units {
        show: &|scope, units| machine.show(scope, units),
        restart: &|scope, units| {
            machine
                .restarted
                .borrow_mut()
                .extend(units.iter().map(|u| (scope.clone(), u.to_string())));
            Ok(())
        },
        pause: &|_| {},
    };
    let swapped = swap(&releases, services, changes, &get, &units, failed)?;
    let names = swapped
        .releases
        .iter()
        .map(|name| name.to_string())
        .collect();
    Ok((names, swapped.restarted, swapped.failure))
}

fn run(
    machine: &Machine,
    failed: &mut State,
    changes: &[&Change],
) -> Result<(Vec<String>, Option<String>)> {
    let system = ["psst-relay.service".to_owned(), "sshd.service".to_owned()];
    let (names, _, failure) = run_with(machine, &[(Scope::System, &system)], failed, changes)?;
    Ok((names, failure))
}

#[test]
fn a_new_binary_restarts_only_the_running_units_that_run_it() {
    let machine = Machine::new(&[("active", 0)]);
    fs::write(machine.path(), b"old").unwrap();
    let mut failed = State::default();
    let swapped = run(&machine, &mut failed, &[&Change::Write(machine.path())]).unwrap();
    assert_eq!(swapped, (vec!["psst".to_owned()], None));
    assert_eq!(fs::read(machine.path()).unwrap(), b"new");
    assert_eq!(
        *machine.restarted.borrow(),
        [(Scope::System, "psst-relay.service".to_owned())]
    );
    assert!(!failed.holds(
        "psst",
        &releases(&crate::util::hash::sha256(b"new"))["psst"]
    ));
}

#[test]
fn a_unit_that_fails_after_the_update_gets_the_old_binary_back() {
    for states in [
        vec![("active", 0), ("failed", 0)],
        vec![("active", 0), ("active", 0), ("active", 1)],
    ] {
        let machine = Machine::new(&states);
        fs::write(machine.path(), b"old").unwrap();
        let mut failed = State::default();
        let (names, failure) =
            run(&machine, &mut failed, &[&Change::Write(machine.path())]).unwrap();
        assert_eq!(names, ["psst"]);
        assert!(failure.unwrap().contains("psst-relay.service"));
        assert_eq!(fs::read(machine.path()).unwrap(), b"old");
        assert_eq!(machine.restarted.borrow().len(), 2);
        assert!(failed.holds(
            "psst",
            &releases(&crate::util::hash::sha256(b"new"))["psst"]
        ));
    }
}

#[test]
fn a_first_install_restarts_nothing_stopped() {
    let machine = Machine::new(&[("inactive", 0)]);
    let mut failed = State::default();
    run(&machine, &mut failed, &[&Change::Write(machine.path())]).unwrap();
    assert_eq!(fs::read(machine.path()).unwrap(), b"new");
    assert!(machine.restarted.borrow().is_empty());
}

#[test]
fn a_dropped_binary_restarts_nothing() {
    let machine = Machine::new(&[("active", 0)]);
    fs::write(machine.path(), b"old").unwrap();
    let changes = [&Change::Delete(machine.path())];
    run(&machine, &mut State::default(), &changes).unwrap();
    assert!(!machine.path().exists());
    assert!(machine.restarted.borrow().is_empty());
}

#[test]
fn a_new_binary_restarts_running_user_units_and_lists_their_user() {
    let machine = Machine::with_scopes([
        (Scope::System, &[("active", 0)]),
        (Scope::User("alice".into()), &[("active", 0)]),
        (Scope::User("bob".into()), &[("inactive", 0)]),
    ]);
    fs::write(machine.path(), b"old").unwrap();
    let system = ["psst-relay.service".to_owned(), "sshd.service".to_owned()];
    let user = ["psst.service".to_owned(), "other.service".to_owned()];
    let services = [
        (Scope::System, system.as_slice()),
        (Scope::User("alice".into()), user.as_slice()),
        (Scope::User("bob".into()), user.as_slice()),
        (Scope::User("carol".into()), user.as_slice()),
    ];
    let mut failed = State::default();
    let (names, restarted, failure) = run_with(
        &machine,
        &services,
        &mut failed,
        &[&Change::Write(machine.path())],
    )
    .unwrap();
    assert_eq!(names, ["psst"]);
    assert_eq!(restarted, ["psst-relay.service", "psst.service (alice)"]);
    assert_eq!(failure, None);
    assert_eq!(fs::read(machine.path()).unwrap(), b"new");
    assert_eq!(
        *machine.restarted.borrow(),
        [
            (Scope::System, "psst-relay.service".to_owned()),
            (Scope::User("alice".into()), "psst.service".to_owned()),
        ]
    );
}

#[test]
fn a_user_unit_that_fails_after_the_update_rolls_back_all_units() {
    for states in [
        vec![("active", 0), ("failed", 0)],
        vec![("active", 0), ("active", 0), ("active", 1)],
        vec![("active", 0), ("", 0)],
    ] {
        let machine = Machine::with_scopes([
            (Scope::System, &[("active", 0)]),
            (Scope::User("alice".into()), &states),
        ]);
        fs::write(machine.path(), b"old").unwrap();
        let system = ["psst-relay.service".to_owned()];
        let user = ["psst.service".to_owned()];
        let services = [
            (Scope::System, system.as_slice()),
            (Scope::User("alice".into()), user.as_slice()),
        ];
        let mut failed = State::default();
        let (names, _, failure) = run_with(
            &machine,
            &services,
            &mut failed,
            &[&Change::Write(machine.path())],
        )
        .unwrap();
        assert_eq!(names, ["psst"]);
        assert!(failure.unwrap().contains("psst.service (alice)"));
        assert_eq!(fs::read(machine.path()).unwrap(), b"old");
        assert_eq!(
            *machine.restarted.borrow(),
            [
                (Scope::System, "psst-relay.service".to_owned()),
                (Scope::User("alice".into()), "psst.service".to_owned()),
                (Scope::System, "psst-relay.service".to_owned()),
                (Scope::User("alice".into()), "psst.service".to_owned()),
            ]
        );
        assert!(failed.holds(
            "psst",
            &releases(&crate::util::hash::sha256(b"new"))["psst"]
        ));
    }
}

#[test]
fn a_program_title_says_what_moved_from_the_version_it_ran() {
    assert_eq!(
        said(None, "1.3.0", None),
        (Level::Info, "Installed 1.3.0".to_owned())
    );
    assert_eq!(
        said(Some("1.2.0"), "1.3.0", None),
        (Level::Info, "Updated 1.2.0 → 1.3.0".to_owned())
    );
    assert_eq!(
        said(Some("1.2.0"), "1.3.0", Some("psst.service stopped")),
        (
            Level::Warn,
            "Update to 1.3.0 failed and rolled back: psst.service stopped".to_owned()
        )
    );
}
