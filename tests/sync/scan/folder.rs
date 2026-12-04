use super::*;
use crate::sync::{
    item::{Change, Item},
    kind::Kind,
};

fn item(path: &Path) -> (PathBuf, Item) {
    (
        path.to_path_buf(),
        Item::new(
            Kind::Etc,
            Change::Removed,
            path.display().to_string(),
            "deleted",
        ),
    )
}

fn make_folder(dir: &Path, files: Vec<(PathBuf, Item)>) -> Result<Item> {
    let children = files.into_iter().map(|(_, file)| file).collect();
    Ok(Item::new(
        Kind::Etc,
        Change::Removed,
        dir.display().to_string(),
        "deleted",
    )
    .holding(children, true))
}

#[test]
fn collapses_the_highest_missing_folder_whose_tracked_files_are_all_deleted() {
    let root = Path::new("/etc");
    let tracked: Vec<PathBuf> = [
        "/etc/app/a.conf",
        "/etc/app/sub/b.conf",
        "/etc/keep/c.conf",
        "/etc/keep/gone/d.conf",
        "/etc/keep/gone/e.conf",
        "/etc/top.conf",
    ]
    .into_iter()
    .map(PathBuf::from)
    .collect();
    let deleted = vec![
        item(Path::new("/etc/app/sub/b.conf")),
        item(Path::new("/etc/app/a.conf")),
        item(Path::new("/etc/keep/gone/d.conf")),
        item(Path::new("/etc/keep/gone/e.conf")),
        item(Path::new("/etc/top.conf")),
    ];
    let gone: HashSet<PathBuf> = ["/etc/app", "/etc/app/sub", "/etc/keep/gone"]
        .into_iter()
        .map(PathBuf::from)
        .collect();
    let collapsed = collapse_deleted(
        root,
        &tracked,
        deleted,
        |dirs| {
            Ok(dirs
                .iter()
                .filter(|dir| gone.contains(**dir))
                .map(|dir| dir.to_path_buf())
                .collect())
        },
        |_, _| true,
        make_folder,
    )
    .unwrap();
    let mut subjects: Vec<String> = collapsed.items.iter().map(|i| i.subject.clone()).collect();
    subjects.sort();
    assert_eq!(subjects, ["/etc/app", "/etc/keep/gone", "/etc/top.conf"]);
    let app = collapsed
        .items
        .iter()
        .find(|i| i.subject == "/etc/app")
        .unwrap();
    let children: Vec<&str> = app
        .folder
        .as_ref()
        .unwrap()
        .files
        .iter()
        .map(|f| f.subject.as_str())
        .collect();
    assert_eq!(children, ["/etc/app/a.conf", "/etc/app/sub/b.conf"]);
}

#[test]
fn does_not_collapse_a_folder_that_still_exists_or_keeps_a_tracked_file() {
    let root = Path::new("/home/me");
    let tracked: Vec<PathBuf> = [
        "/home/me/.config/app/a.conf",
        "/home/me/.config/app/b.conf",
        "/home/me/.config/part/a.conf",
        "/home/me/.config/part/b.conf",
    ]
    .into_iter()
    .map(PathBuf::from)
    .collect();
    let deleted = vec![
        item(Path::new("/home/me/.config/app/a.conf")),
        item(Path::new("/home/me/.config/app/b.conf")),
        item(Path::new("/home/me/.config/part/a.conf")),
    ];
    let gone: HashSet<PathBuf> = ["/home/me/.config/part"]
        .into_iter()
        .map(PathBuf::from)
        .collect();
    let collapsed = collapse_deleted(
        root,
        &tracked,
        deleted,
        |dirs| {
            Ok(dirs
                .iter()
                .filter(|dir| gone.contains(**dir))
                .map(|dir| dir.to_path_buf())
                .collect())
        },
        |_, _| true,
        make_folder,
    )
    .unwrap();
    let mut subjects: Vec<String> = collapsed.items.iter().map(|i| i.subject.clone()).collect();
    subjects.sort();
    assert_eq!(
        subjects,
        [
            "/home/me/.config/app/a.conf",
            "/home/me/.config/app/b.conf",
            "/home/me/.config/part/a.conf",
        ]
    );
    assert!(collapsed.dirs.is_empty());
}

#[test]
fn splits_across_different_groups_and_collapses_uniform_subfolders() {
    let root = Path::new("/etc");
    let tracked: Vec<PathBuf> = [
        "/etc/app/local.conf",
        "/etc/app/sub/a.conf",
        "/etc/app/sub/b.conf",
    ]
    .into_iter()
    .map(PathBuf::from)
    .collect();
    let mut local = item(Path::new("/etc/app/local.conf"));
    local.1.note = "type".into();
    let mut a = item(Path::new("/etc/app/sub/a.conf"));
    a.1.note = "layer".into();
    let mut b = item(Path::new("/etc/app/sub/b.conf"));
    b.1.note = "layer".into();
    let collapsed = collapse_deleted(
        root,
        &tracked,
        vec![local, a, b],
        |dirs| Ok(dirs.iter().map(|d| d.to_path_buf()).collect()),
        |x, y| x.note == y.note,
        make_folder,
    )
    .unwrap();
    let mut subjects: Vec<String> = collapsed.items.iter().map(|i| i.subject.clone()).collect();
    subjects.sort();
    assert_eq!(subjects, ["/etc/app/local.conf", "/etc/app/sub"]);
}
