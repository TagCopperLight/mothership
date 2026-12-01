use anyhow::{Context, Result, bail};
use std::{
    ffi::OsString,
    fs,
    io::{self, ErrorKind, Read, Write},
    os::unix::{
        ffi::OsStringExt,
        fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Component, Path, PathBuf},
};

pub const ETC: &str = "/etc";
const READ_LIMIT: u64 = 64 << 20;

pub fn plain_within<'a>(root: &Path, path: &'a Path) -> Option<&'a Path> {
    path.strip_prefix(root)
        .ok()
        .filter(|rel| rel.components().all(|c| matches!(c, Component::Normal(_))))
}

pub fn read_limited(reader: impl Read, label: &str) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader
        .take(READ_LIMIT + 1)
        .read_to_end(&mut bytes)
        .with_context(|| format!("reading {label}"))?;
    if bytes.len() as u64 > READ_LIMIT {
        bail!("{label} is over {} MB", READ_LIMIT >> 20);
    }
    Ok(bytes)
}

pub fn if_found<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        result => result.map(Some),
    }
}

pub fn remove_if_found(path: &Path) -> Result<bool> {
    Ok(if_found(fs::remove_file(path))
        .with_context(|| format!("removing {}", path.display()))?
        .is_some())
}

pub fn link(path: &Path, target: &Path) -> Result<()> {
    link_checked(path, target, |_| Ok(()))
}

pub fn link_checked(
    path: &Path,
    target: &Path,
    check: impl FnOnce(&Path) -> Result<()>,
) -> Result<()> {
    let dir = path.parent().context("no parent folder")?;
    fs::create_dir_all(dir)?;
    let name = path.file_name().context("no file name")?.to_string_lossy();
    let temp = dir.join(format!(".mothership.{name}"));
    remove_if_found(&temp)?;
    std::os::unix::fs::symlink(target, &temp)?;
    if let Err(e) = check(&temp) {
        remove_if_found(&temp)?;
        return Err(e);
    }
    fs::rename(&temp, path)?;
    Ok(())
}

pub fn read_root_only(path: &Path) -> Result<Option<Vec<u8>>> {
    let shown = path.display();
    let Some(meta) =
        if_found(fs::symlink_metadata(path)).with_context(|| format!("reading {shown}"))?
    else {
        return Ok(None);
    };
    if !meta.is_file() || meta.uid() != 0 || meta.mode() & 0o077 != 0 {
        bail!(
            "{shown} must be a file only root can read: `chown root: {shown} && chmod 600 {shown}`"
        );
    }
    read(path)?
        .with_context(|| format!("{shown} vanished"))
        .map(Some)
}

pub fn create_private(path: &Path, bytes: &[u8]) -> Result<()> {
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .and_then(|mut file| file.write_all(bytes))
        .with_context(|| format!("writing {}", path.display()))
}

pub fn read_if_any(path: &Path) -> Result<Option<String>> {
    if_found(fs::read_to_string(path)).with_context(|| format!("reading {}", path.display()))
}

pub fn write(path: &Path, bytes: &[u8], mode: u32) -> Result<()> {
    write_checked(path, bytes, mode, |_| Ok(()))
}

pub fn write_checked(
    path: &Path,
    bytes: &[u8],
    mode: u32,
    check: impl FnOnce(&Path) -> Result<()>,
) -> Result<()> {
    let dir = path.parent().context("no parent folder")?;
    fs::create_dir_all(dir)?;
    let mut suffix = OsString::from(".");
    suffix.push(path.file_name().context("no file name")?);
    let mut file = tempfile::Builder::new().suffix(&suffix).tempfile_in(dir)?;
    file.write_all(bytes)?;
    let temp = file.as_file();
    if let Some(old) = if_found(fs::symlink_metadata(path))?
        && old.is_file()
    {
        let new = temp.metadata()?;
        if (old.uid(), old.gid()) != (new.uid(), new.gid()) {
            std::os::unix::fs::fchown(temp, Some(old.uid()), Some(old.gid()))
                .with_context(|| format!("keeping the owner of {}", path.display()))?;
        }
    }
    temp.set_permissions(fs::Permissions::from_mode(mode))?;
    temp.sync_all()?;
    check(file.path())?;
    file.persist(path)?;
    Ok(())
}

pub fn read(path: &Path) -> Result<Option<Vec<u8>>> {
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path);
    let Some(file) = if_found(file).with_context(|| format!("opening {}", path.display()))? else {
        return Ok(None);
    };
    let meta = file.metadata()?;
    if !meta.is_file() {
        bail!("{} isn't a regular file", path.display());
    }
    let bytes = read_limited(file, &path.display().to_string())?;
    Ok(Some(bytes))
}

pub fn content(path: &Path) -> Result<Vec<u8>> {
    let meta = fs::symlink_metadata(path).with_context(|| format!("reading {}", path.display()))?;
    if meta.is_symlink() {
        return Ok(fs::read_link(path)?.into_os_string().into_vec());
    }
    fs::read(path).with_context(|| format!("reading {}", path.display()))
}

pub fn under(root: &Path, absolute: &str) -> PathBuf {
    root.join(absolute.trim_start_matches('/'))
}

pub fn read_json<T: serde::de::DeserializeOwned + Default>(path: &Path) -> Result<T> {
    match read_if_any(path)? {
        Some(text) => {
            serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))
        }
        None => Ok(T::default()),
    }
}

pub fn write_json(path: &Path, value: &impl serde::Serialize) -> Result<()> {
    write(path, serde_json::to_string_pretty(value)?.as_bytes(), 0o600)
        .with_context(|| format!("writing {}", path.display()))
}

#[cfg(test)]
#[path = "../../tests/util/file.rs"]
mod tests;
