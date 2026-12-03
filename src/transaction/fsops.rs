//! Filesystem helpers for undo, publish, and path confinement.

use super::*;

/// Reverse one recorded operation. Each case is idempotent: a step that never
/// ran, or was already undone, is left alone. A state matching neither the
/// before nor the after of the step fails closed.
pub(super) fn undo(intent: &Intent) -> io::Result<()> {
    match intent {
        Intent::Move { from, to, identity } => match (path_present(from)?, path_present(to)?) {
            (true, false) => Ok(()), // Not started, or already undone.
            (false, true) => {
                if let (Some(want), Some(found)) = (identity, identity_of(to))
                    && *want != found
                {
                    return Err(ambiguous(format!(
                        "'{}' is no longer what this transaction moved there (another mind may have changed it)",
                        to.display()
                    )));
                }
                fs::rename(to, from)?;
                sync_parent(from)?;
                if from.parent() != to.parent() {
                    sync_parent(to)?;
                }
                Ok(())
            }
            _ => Err(ambiguous(format!(
                "cannot tell whether '{}' was moved to '{}'",
                from.display(),
                to.display()
            ))),
        },
        Intent::CreateLink { path, target } => match fs::symlink_metadata(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
            Ok(meta) if meta.file_type().is_symlink() && fs::read_link(path)? == *target => {
                fs::remove_file(path)?;
                sync_parent(path)
            }
            Ok(_) => Err(ambiguous(format!(
                "'{}' is no longer the link this transaction created",
                path.display()
            ))),
        },
        Intent::RemoveLink { path, target } => match fs::symlink_metadata(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                make_symlink(target, path)?;
                sync_parent(path)
            }
            Err(e) => Err(e),
            Ok(meta) if meta.file_type().is_symlink() && fs::read_link(path)? == *target => Ok(()),
            Ok(_) => Err(ambiguous(format!(
                "'{}' is occupied; cannot restore its link to '{}'",
                path.display(),
                target.display()
            ))),
        },
        Intent::Manifest { .. } | Intent::Hook { .. } | Intent::HookDone => Ok(()),
    }
}

pub(super) fn ambiguous(msg: String) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("{msg}; retained for diagnosis"),
    )
}

/// Fail closed unless `destination` holds `contents` already or is still as
/// `prior` records (LIFE-64).
pub(super) fn check_unchanged(
    destination: &Path,
    contents: &[u8],
    prior: &Prior,
) -> io::Result<()> {
    let now = match fs::read(destination) {
        Ok(existing) if existing == *contents => return Ok(()),
        Ok(existing) => Prior::Contents(crate::hash::fingerprint_bytes(&existing)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Prior::Absent,
        Err(e) => return Err(e),
    };
    if now == *prior {
        return Ok(());
    }
    Err(ambiguous(format!(
        "'{}' changed after this transaction began (another mind may have written it); publishing would overwrite that change",
        destination.display()
    )))
}

/// Write `contents` to `destination` atomically, unless it already holds them.
pub(super) fn publish(destination: &Path, contents: &[u8]) -> io::Result<()> {
    match fs::read(destination) {
        Ok(existing) if existing == *contents => {
            // A previous process may have renamed this file and crashed
            // before its parent directory was synced.
            return sync_parent(destination);
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let temp = temp_path(destination)?;
    let result = (|| {
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        output.write_all(contents)?;
        output.sync_all()?;
        fs::rename(&temp, destination)?;
        sync_parent(destination)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

/// A trash entry is `<home>/.tmp/tx/<id>/<n>`.
pub(super) fn is_trash(path: &Path) -> bool {
    path.parent()
        .and_then(Path::parent)
        .is_some_and(|p| p.ends_with(Path::new(".tmp").join("tx")))
}

/// Delete what a settled transaction moved to trash, then the emptied
/// per-transaction trash directories.
pub(super) fn empty_trash(intents: &[Intent]) -> io::Result<()> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    for intent in intents {
        if let Intent::Move { to, .. } = intent
            && is_trash(to)
        {
            remove_any(to)?;
            if let Some(dir) = to.parent()
                && !dirs.iter().any(|d| d == dir)
            {
                dirs.push(dir.to_path_buf());
            }
        }
    }
    for dir in dirs {
        let _ = fs::remove_dir(dir);
    }
    Ok(())
}

pub(super) fn remove_any(path: &Path) -> io::Result<()> {
    let result = match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
        Ok(meta) if meta.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
    };
    match result {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

pub(super) fn path_present(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

pub(super) fn temp_path(file: &Path) -> io::Result<PathBuf> {
    let parent = file
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "journal has no parent"))?;
    let mut name = file
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "journal has no name"))?
        .to_os_string();
    name.push(format!(
        ".tmp.{}.{}",
        std::process::id(),
        TEMP_ID.fetch_add(1, Ordering::Relaxed)
    ));
    Ok(parent.join(name))
}

pub(super) fn open_private_new(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

#[cfg(unix)]
pub(super) fn make_symlink(target: &Path, link: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(windows)]
pub(super) fn make_symlink(target: &Path, link: &Path) -> io::Result<()> {
    if target.is_dir() {
        std::os::windows::fs::symlink_dir(target, link)
    } else {
        std::os::windows::fs::symlink_file(target, link)
    }
}

/// Sync the directory entry after journal, manifest, or stash renames.
pub(crate) fn sync_parent(path: &Path) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no parent"))?;
    File::open(parent)?.sync_all()
}

/// Check lexical containment only. Recovery additionally checks each path's
/// operation type and symlink ancestors ([`ancestors_confined`]).
pub(crate) fn lexically_contained(path: &Path, root: &Path) -> bool {
    path.is_absolute()
        && root.is_absolute()
        && path
            .components()
            .all(|c| !matches!(c, Component::ParentDir | Component::CurDir))
        && root
            .components()
            .all(|c| !matches!(c, Component::ParentDir | Component::CurDir))
        && path != root
        && path.starts_with(root)
}

/// True when the nearest existing ancestor of `path`, with every symlink
/// resolved, is still under `root` (also resolved): no ancestor redirects the
/// path elsewhere. A root that does not exist cannot redirect anything.
pub(super) fn ancestors_confined(path: &Path, root: &Path) -> bool {
    let Ok(root) = root.canonicalize() else {
        return true;
    };
    path.ancestors()
        .skip(1)
        .find_map(|a| a.canonicalize().ok())
        .is_some_and(|existing| existing.starts_with(&root))
}

// ---------------------------------------------------------------------------
// Crash injection (LIFE-63)
// ---------------------------------------------------------------------------
