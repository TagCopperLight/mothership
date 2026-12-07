use super::*;
use crate::release::Binary;
use std::cell::RefCell;

struct Machine {
    dir: tempfile::TempDir,
    states: RefCell<Vec<(&'static str, u64)>>,
    restarted: RefCell<Vec<String>>,
}

impl Machine {
    fn new(states: &[(&'static str, u64)]) -> Machine {
        Machine {
            dir: tempfile::tempdir().unwrap(),
            states: RefCell::new(states.to_vec()),
            restarted: RefCell::default(),
        }
    }

    fn path(&self) -> PathBuf {
        self.dir.path().join("psst-relay")
    }

    fn show(&self, units: &[&str]) -> Result<Vec<Shown>> {
        let mut states = self.states.borrow_mut();
        let (active, restarts) = if states.len() > 1 {
            states.remove(0)
        } else {
            states[0]
        };
        Ok(units
            .iter()
            .map(|unit| Shown {
                unit: (*unit).to_owned(),
                active: active.to_owned(),
                restarts,
                programs: match *unit {
                    "psst-relay.service" => vec![self.path()],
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
                Binary {
                    asset: "psst-relay-x86_64".into(),
                    sha256: sha256.to_owned(),
                },
            )]),
        },
    )])
}

fn run(
    machine: &Machine,
    failed: &mut Failed,
    changes: &[&Change],
) -> Result<(Vec<String>, Option<String>)> {
    let releases = releases(&crate::util::hash::sha256(b"new"));
    let services = ["psst-relay.service".to_owned(), "sshd.service".to_owned()];
    let get = |release: &Release, binary: &Binary| {
        assert_eq!(
            (release.version.as_str(), binary.asset.as_str()),
            ("1.3.0", "psst-relay-x86_64")
        );
        Ok(b"new".to_vec())
    };
    let units = Units {
        show: &|units| machine.show(units),
        restart: &|units| {
            machine
                .restarted
                .borrow_mut()
                .extend(units.iter().map(|u| u.to_string()));
            Ok(())
        },
        pause: &|_| {},
    };
    let swapped = swap(&releases, &services, changes, &get, &units, failed)?;
    let names = swapped
        .releases
        .iter()
        .map(|name| name.to_string())
        .collect();
    Ok((names, swapped.failure))
}

#[test]
fn a_new_binary_restarts_only_the_running_units_that_run_it() {
    let machine = Machine::new(&[("active", 0)]);
    fs::write(machine.path(), b"old").unwrap();
    let mut failed = Failed::default();
    let swapped = run(&machine, &mut failed, &[&Change::Write(machine.path())]).unwrap();
    assert_eq!(swapped, (vec!["psst".to_owned()], None));
    assert_eq!(fs::read(machine.path()).unwrap(), b"new");
    assert_eq!(*machine.restarted.borrow(), ["psst-relay.service"]);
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
        let mut failed = Failed::default();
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
    let mut failed = Failed::default();
    run(&machine, &mut failed, &[&Change::Write(machine.path())]).unwrap();
    assert_eq!(fs::read(machine.path()).unwrap(), b"new");
    assert!(machine.restarted.borrow().is_empty());
}

#[test]
fn a_dropped_binary_restarts_nothing() {
    let machine = Machine::new(&[("active", 0)]);
    fs::write(machine.path(), b"old").unwrap();
    let changes = [&Change::Delete(machine.path())];
    run(&machine, &mut Failed::default(), &changes).unwrap();
    assert!(!machine.path().exists());
    assert!(machine.restarted.borrow().is_empty());
}
