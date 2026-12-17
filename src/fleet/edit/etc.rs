use super::doc::{self, edit_toml, find_array};
use crate::{
    fleet::{
        Fleet, Mode,
        homes::{self, Reader},
    },
    home::template,
    secrets::{self, Storage},
    sync::preview::Seen,
    util::file,
    util::hash,
};
use anyhow::{Context, Result, bail};
use std::{
    ffi::OsStr,
    fs,
    os::unix::{ffi::OsStrExt, fs::PermissionsExt},
    path::{Path, PathBuf},
};
use toml_edit::value;

struct Copied {
    rel: PathBuf,
    dest: PathBuf,
    other: Option<PathBuf>,
    bytes: Vec<u8>,
    link: bool,
    mode: u32,
    mode_storage: Storage,
}

pub fn copy(
    fleet: &Fleet,
    from: &Path,
    rels: &[PathBuf],
    storage: Storage,
    seen: &Seen,
) -> Result<()> {
    let list = match storage {
        Storage::Clear => Vec::new(),
        Storage::Encrypted if fleet.etc_open() => {
            fleet.sealed(&[Reader::Root(fleet.type_name.clone())])?
        }
        Storage::Encrypted => {
            bail!("the fleet doesn't list root's key: `mothership trust` it first")
        }
    };
    let copied = rels
        .iter()
        .map(|rel| read(fleet, &from.join(rel), rel, storage, seen))
        .collect::<Result<Vec<_>>>()?;
    for mut file in copied {
        if storage == Storage::Encrypted {
            file.bytes = secrets::encrypt_for(&list, &file.bytes)?;
        }
        write(fleet, &file, storage)?;
    }
    Ok(())
}

fn read(fleet: &Fleet, path: &Path, rel: &Path, storage: Storage, seen: &Seen) -> Result<Copied> {
    if fleet.etc_elsewhere.contains(rel) {
        bail!(
            "etc/{} belongs to hardware or an option this machine doesn't have",
            rel.display()
        );
    }
    if fleet.template_etc.contains(rel) {
        return read_template(fleet, path, rel, storage, seen);
    }
    let clear = fleet.etc_dir(rel).join(rel);
    let mut sealed = clear.clone().into_os_string();
    sealed.push(secrets::AGE);
    let sealed = PathBuf::from(sealed);
    if fs::symlink_metadata(&sealed).is_ok_and(|meta| meta.is_symlink()) {
        bail!(
            "etc/{} is a shared secret: change {} by hand",
            rel.display(),
            homes::target(&fleet.dir, &sealed)?.display()
        );
    }
    let meta = fs::symlink_metadata(path)?;
    let bytes = file::content(path)?;
    seen.check(path, &hash::sha256(&bytes))?;
    let link = meta.is_symlink();
    if link && storage == Storage::Encrypted {
        bail!("{} is a link, which holds no secret", path.display());
    }
    let (dest, other) = match storage {
        Storage::Clear => (clear, Some(sealed)),
        Storage::Encrypted => (sealed, Some(clear)),
    };
    Ok(Copied {
        rel: rel.to_path_buf(),
        dest,
        other,
        bytes,
        link,
        mode: meta.permissions().mode() & 0o7777,
        mode_storage: storage,
    })
}

fn read_template(
    fleet: &Fleet,
    path: &Path,
    rel: &Path,
    storage: Storage,
    seen: &Seen,
) -> Result<Copied> {
    if storage == Storage::Encrypted {
        bail!("etc/{} is a template: encrypt it by hand", rel.display());
    }
    let meta = fs::symlink_metadata(path)?;
    let bytes = file::content(path)?;
    seen.check(path, &hash::sha256(&bytes))?;
    if !meta.is_file() {
        bail!("{} isn't a regular file", path.display());
    }
    let disk = String::from_utf8(bytes).context("the file on the machine isn't text")?;
    let source = fleet.etc_source(rel);
    let shown = source.strip_prefix(&fleet.dir).unwrap_or(&source);
    let text =
        fs::read_to_string(&source).with_context(|| format!("reading {}", source.display()))?;
    let real = fleet.render_etc_template(&text)?;
    let edited = template::edit_with(shown, &text, &disk, &real, |t| fleet.render_etc_template(t))?;
    let mode_storage = match fleet.secret_etc.contains(rel) {
        true => Storage::Encrypted,
        false => Storage::Clear,
    };
    Ok(Copied {
        rel: rel.to_path_buf(),
        dest: source,
        other: None,
        bytes: edited.into_bytes(),
        link: false,
        mode: meta.permissions().mode() & 0o7777,
        mode_storage,
    })
}

fn write(fleet: &Fleet, file: &Copied, storage: Storage) -> Result<()> {
    fs::create_dir_all(file.dest.parent().expect("under etc/"))?;
    if file.link {
        file::link(&file.dest, Path::new(OsStr::from_bytes(&file.bytes)))?;
    } else {
        let executable = file.mode & 0o111 != 0;
        file::write(
            &file.dest,
            &file.bytes,
            Mode::default_for(executable, Storage::Clear).0,
        )?;
        let default = Mode::default_for(executable, file.mode_storage);
        let system_path = fleet.etc_system_path(&file.rel);
        let rel = file.rel.to_string_lossy().into_owned();
        let mode = file.mode;
        edit_toml(&system_path, |doc| {
            if Mode(mode) == default {
                if let Some(modes) = doc.get_mut("etc_modes").and_then(|m| m.as_table_like_mut()) {
                    modes.remove(&rel);
                }
                return Ok(());
            }
            doc.entry("etc_modes")
                .or_insert(toml_edit::table())
                .as_table_like_mut()
                .context("`etc_modes` in system.toml is not a table")?
                .insert(&rel, value(format!("{mode:o}")));
            Ok(())
        })?;
    }
    if let Some(other) = &file.other
        && file::remove_if_found(other)?
        && storage == Storage::Encrypted
    {
        println!("  git history keeps the version in clear, so change it.");
    }
    Ok(())
}

pub fn remove(fleet: &Fleet, rels: &[PathBuf]) -> Result<()> {
    for rel in rels {
        remove_one(fleet, rel)?;
    }
    Ok(())
}

fn remove_one(fleet: &Fleet, rel: &Path) -> Result<()> {
    let dest = fleet.etc_source(rel);
    fs::remove_file(&dest).with_context(|| format!("removing {}", dest.display()))?;
    let root = fleet.etc_dir(rel);
    for dir in dest.ancestors().skip(1).take_while(|dir| *dir != root) {
        if fs::read_dir(dir)?.next().is_some() {
            break;
        }
        fs::remove_dir(dir)?;
    }
    let system_path = fleet.etc_system_path(rel);
    let rel = rel.to_string_lossy();
    edit_toml(&system_path, |doc| {
        for table in &fleet.blocks {
            if let Some(array) = find_array(doc, table, &["etc"]) {
                doc::remove(array, &rel);
            }
        }
        for table in ["etc_modes", "etc_checks"] {
            if let Some(entries) = doc.get_mut(table).and_then(|t| t.as_table_like_mut()) {
                entries.remove(&rel);
            }
        }
        Ok(())
    })
}
