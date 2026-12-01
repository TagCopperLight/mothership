use super::*;

const PASSWD_TEXT: &str = "root:x:0:0::/root:/bin/sh\nnode:x:1000:1001::/home/node:/bin/sh\n";
const GROUP_TEXT: &str = "root:x:0:\nstaff:x:50:\n";

fn files(path: &str) -> Result<String> {
    Ok(match path {
        PASSWD => PASSWD_TEXT,
        _ => GROUP_TEXT,
    }
    .to_owned())
}

fn unread(path: &str) -> Result<String> {
    panic!("read {path} for a numeric user")
}

fn owner(uid: u32, gid: u32) -> Option<Owner> {
    Some(Owner { uid, gid })
}

#[test]
fn a_user_resolves_as_docker_runs_it() {
    for root in ["", "0", "root", "root:staff", "0:1000"] {
        assert_eq!(resolve(root, unread).unwrap(), None, "{root}");
    }
    assert_eq!(resolve("1000", unread).unwrap(), owner(1000, 0));
    assert_eq!(resolve("1000:1000", unread).unwrap(), owner(1000, 1000));
    assert_eq!(resolve("node", files).unwrap(), owner(1000, 1001));
    assert_eq!(resolve("node:staff", files).unwrap(), owner(1000, 50));
    assert_eq!(resolve("1000:staff", files).unwrap(), owner(1000, 50));
    let err = format!("{:#}", resolve("nginx", files).unwrap_err());
    assert!(err.contains("/etc/passwd has no nginx"), "{err}");
}

#[test]
fn two_users_can_t_share_a_mount() {
    let data = Path::new("/srv/app");
    let config = serde_json::json!({ "services": {
        "app": { "image": "app", "user": "1000", "volumes": [
            { "type": "bind", "source": "/srv/app", "target": "/data" },
        ]},
        "db": { "image": "db", "user": "999", "volumes": [
            { "type": "bind", "source": "/srv/app/db", "target": "/db" },
        ]},
        "proxy": { "image": "proxy", "volumes": [
            { "type": "bind", "source": "/srv/app/db", "target": "/db" },
        ]},
    }});
    let owners = wanted(&config, data, |_| Ok("root".into()), |_, p| unread(p)).unwrap();
    assert_eq!(
        owners.into_iter().collect::<Vec<_>>(),
        [
            (PathBuf::new(), owner(1000, 0).unwrap()),
            (PathBuf::from("db"), owner(999, 0).unwrap()),
        ]
    );

    let mut clash = config.clone();
    clash["services"]["proxy"]["user"] = "1000".into();
    let err = format!(
        "{:#}",
        wanted(&clash, data, |_| Ok("".into()), |_, p| unread(p)).unwrap_err()
    );
    assert!(
        err.contains("run as different users and both mount /srv/app/db"),
        "{err}"
    );
}
