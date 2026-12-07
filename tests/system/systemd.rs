use super::*;
use std::os::unix::fs::symlink;

fn unit(dir: &Path, name: &str, text: &str) {
    fs::write(dir.join(name), text).unwrap();
}

#[test]
fn an_enabled_instance_keeps_its_name_and_a_mask_enables_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let wants = dir.path().join("getty.target.wants");
    fs::create_dir(&wants).unwrap();
    symlink("/usr/lib/getty@.service", wants.join("getty@tty1.service")).unwrap();
    symlink("/dev/null", dir.path().join("a.service")).unwrap();
    let units = enabled(&[&dir.path().to_path_buf()], &[]).unwrap();
    assert_eq!(units, BTreeSet::from(["getty@tty1.service".to_owned()]));
}

#[test]
fn a_requires_folder_and_an_alias_enable_their_units() {
    let dir = tempfile::tempdir().unwrap();
    let requires = dir.path().join("multi-user.target.requires");
    fs::create_dir(&requires).unwrap();
    symlink("/usr/lib/a.service", requires.join("a.service")).unwrap();
    symlink(
        "/usr/lib/gdm3.service",
        dir.path().join("display-manager.service"),
    )
    .unwrap();
    let units = enabled(&[&dir.path().to_path_buf()], &[]).unwrap();
    let expected = ["a.service", "gdm3.service"].map(str::to_owned);
    assert_eq!(units, BTreeSet::from(expected));
}

#[test]
fn a_link_named_like_its_target_or_with_no_file_name_enables_nothing() {
    let dir = tempfile::tempdir().unwrap();
    symlink("/opt/app/app.service", dir.path().join("app.service")).unwrap();
    symlink("..", dir.path().join("x")).unwrap();
    let units = enabled(&[&dir.path().to_path_buf()], &[]).unwrap();
    assert!(units.is_empty());
}

#[test]
fn an_alias_resolves_to_the_unit_it_names() {
    let (etc, lib) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    unit(lib.path(), "ssh.service", "[Install]\n");
    symlink("ssh.service", lib.path().join("sshd.service")).unwrap();
    symlink(
        lib.path().join("sshd.service"),
        etc.path().join("ssh-alias.service"),
    )
    .unwrap();
    let dirs = [etc.path().to_path_buf(), lib.path().to_path_buf()];
    assert_eq!(real_name("sshd.service", &dirs).unwrap(), "ssh.service");
    assert_eq!(
        real_name("ssh-alias.service", &dirs).unwrap(),
        "ssh.service"
    );
    assert_eq!(real_name("ssh.service", &dirs).unwrap(), "ssh.service");
    assert_eq!(real_name("gone.service", &dirs).unwrap(), "gone.service");
}

#[test]
fn an_instance_takes_its_templates_file() {
    let dir = tempfile::tempdir().unwrap();
    unit(dir.path(), "getty@.service", "[Install]\n");
    let dirs = [dir.path().to_path_buf()];
    assert_eq!(
        unit_file("getty@tty1.service", &dirs),
        Some(dir.path().join("getty@.service"))
    );
}

#[test]
fn show_reads_each_units_programs_and_state() {
    let text = "Id=psst-relay.service\nActiveState=active\nNRestarts=2\nExecStart={ path=/usr/local/bin/psst-relay ; argv[]=/usr/local/bin/psst-relay /etc/psst/relay.toml ; ignore_errors=no ; start_time=[n/a] ; stop_time=[n/a] ; pid=0 ; code=(null) ; status=0/0 }\nExecStartPre={ path=/usr/bin/true ; argv[]=/usr/bin/true ; ignore_errors=no } { path=/usr/bin/env ; argv[]=/usr/bin/env ; ignore_errors=no }\nExecStartPost=\n\nId=sshd.service\nActiveState=inactive\nNRestarts=0\nExecStart=\nExecStartPre=\nExecStartPost=\n";
    let shown = parse_show(text).unwrap();
    assert_eq!(
        shown,
        [
            Shown {
                unit: "psst-relay.service".into(),
                active: "active".into(),
                restarts: 2,
                programs: ["/usr/local/bin/psst-relay", "/usr/bin/true", "/usr/bin/env"]
                    .map(PathBuf::from)
                    .to_vec(),
            },
            Shown {
                unit: "sshd.service".into(),
                active: "inactive".into(),
                restarts: 0,
                programs: Vec::new(),
            },
        ]
    );
    assert!(shown[0].running() && !shown[1].running());
}

#[test]
fn a_changed_timer_or_drop_in_names_its_timer() {
    let changed = [
        Path::new("/etc/systemd/system/backup.timer"),
        Path::new("/etc/systemd/system/clean.timer.d/when.conf"),
        Path::new("/etc/systemd/system/backup.service"),
        Path::new("/etc/systemd/system/timers.target.wants/backup.timer"),
        Path::new("/etc/hosts.timer"),
    ];
    assert_eq!(changed_timers(&changed), ["backup.timer", "clean.timer"]);
}
