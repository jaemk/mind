//! Filesystem helpers for undo, publish, and path confinement.

use super::*;

/// Reverse one recorded operation. Each case is idempotent: a step that never
/// ran, or was already undone, is left alone. A state matching neither the
/// before nor the after of the step fails closed.
pub(super) fn undo(intent: &Intent) -> io::Result<()> {
    match intent {
        Intent::Move { from, to, identity } => {
            match (path_present(from)?, path_present(to)?) {
                (true, false) => {} // Not started, or already undone.
                (false, false) if is_staged(from, to) => return Ok(()), // Undone and deleted.
                (false, true) => {
                    if let (Some(want), Some(found)) = (identity, identity_of(to))
                        && *want != found
                    {
                        return Err(ambiguous(format!(
                            "'{}' is no longer what this transaction moved there (another mind may have changed it)",
                            to.display()
                        )));
                    }
                    crate::paths::rename_tree(to, from)?;
                    sync_parent(from)?;
                    if from.parent() != to.parent() {
                        sync_parent(to)?;
                    }
                    crash_point();
                }
                _ => {
                    return Err(ambiguous(format!(
                        "cannot tell whether '{}' was moved to '{}'",
                        from.display(),
                        to.display()
                    )));
                }
            }
            // spec: LIFE-76
            if is_staged(from, to) {
                discard(from);
            }
            Ok(())
        }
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

/// Whether a move from `from` to `to` put a staged copy
/// (`<home>/.tmp/staging/<kind>/<name>`, `Paths::staging_path_of`) in place.
/// What went to the trash is somebody's, wherever it was.
pub(super) fn is_staged(from: &Path, to: &Path) -> bool {
    !is_trash(to)
        && from
            .parent()
            .and_then(Path::parent)
            .is_some_and(|p| p.ends_with(Path::new(".tmp").join("staging")))
}

/// Move what a hook left at `path` out of the way of the entry `trash` holds,
/// and return where it is now, for the caller to delete. That is in the staging
/// directory, which the next command empties if this one ends first (LIFE-76).
/// `None` when either is gone, so nothing is in the way.
// spec: LIFE-78
pub(super) fn clear(path: &Path, trash: &Path) -> io::Result<Option<PathBuf>> {
    if !path_present(path)? || !path_present(trash)? {
        return Ok(None);
    }
    // `trash` is `<home>/.tmp/tx/<id>/<n>`.
    let mut above = trash.ancestors().skip(1);
    let (Some(id), Some(tmp)) = (above.next().and_then(Path::file_name), above.nth(1)) else {
        return Ok(None);
    };
    let dir = tmp.join("staging").join(id);
    fs::create_dir_all(&dir)?;
    let cleared = dir.join(trash.file_name().unwrap_or_default());
    crate::paths::rename_tree(path, &cleared)?;
    crash_point();
    Ok(Some(cleared))
}

/// Delete a copy that nothing needs anymore, or warn. Returns whether it is
/// gone.
pub(super) fn discard(path: &Path) -> bool {
    let removed = remove_any(path);
    if let Err(e) = &removed {
        crate::render::warn(format!(
            "could not delete '{}', a copy that is no longer used: {e}; delete it yourself",
            crate::sanitize::display_path(path)
        ));
    }
    removed.is_ok()
}

/// Delete what a settled transaction moved to trash, then the emptied
/// per-transaction trash directories. The change is committed, so an entry that
/// cannot be deleted (a hook run as another user made it) is left with a
/// warning: keeping the journal for it would fail every later command the same
/// way.
// spec: LIFE-74
pub(super) fn empty_trash(intents: &[Intent]) {
    let mut dirs: Vec<PathBuf> = Vec::new();
    for intent in intents {
        if let Intent::Move { to, .. } = intent
            && is_trash(to)
            && discard(to)
            && let Some(dir) = to.parent()
            && !dirs.iter().any(|d| d == dir)
        {
            dirs.push(dir.to_path_buf());
        }
    }
    for dir in dirs {
        let _ = fs::remove_dir(dir);
    }
}

/// Remove a file, a symlink itself, or a directory tree; one that is not there
/// is success.
pub(crate) fn remove_any(path: &Path) -> io::Result<()> {
    let result = match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
        Ok(meta) if meta.is_dir() => crate::paths::remove_tree(path),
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
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

pub(super) fn make_symlink(target: &Path, link: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

/// Sync the directory entry after journal, manifest, or stash renames.
pub(crate) fn sync_parent(path: &Path) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no parent"))?;
    File::open(parent)?.sync_all()
}

/// Add the regular files and the directories of the tree at `root` (a file, a
/// directory, or nothing). Symlinks are not followed: the directory that holds
/// one keeps it. What this user cannot read (a hook can leave it so) is passed
/// over, as it was before installs synced their files.
pub(super) fn collect_tree(
    root: &Path,
    files: &mut BTreeSet<PathBuf>,
    dirs: &mut BTreeSet<PathBuf>,
) -> io::Result<()> {
    let mut pending = vec![root.to_path_buf()];
    while let Some(path) = pending.pop() {
        let meta = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(e) if gone_or_locked(&e) => continue,
            Err(e) => return Err(e),
        };
        if meta.is_file() {
            files.insert(path);
        } else if meta.is_dir() {
            let entries = match fs::read_dir(&path) {
                Ok(entries) => entries,
                Err(e) if gone_or_locked(&e) => continue,
                Err(e) => return Err(e),
            };
            for entry in entries {
                pending.push(entry?.path());
            }
            dirs.insert(path);
        }
    }
    Ok(())
}

/// A later step moved it on, or this user cannot read it.
fn gone_or_locked(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
    )
}

/// The most files synced at once. A sync mostly waits for the disk, and the
/// filesystem writes out the ones that wait together in one go.
const MAX_PARALLEL_SYNCS: usize = 32;

/// Sync `files`, several at once. The caller syncs their directories
/// afterwards. After a failure no further file is started.
pub(super) fn sync_files(files: &[PathBuf]) -> io::Result<()> {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let failed = Mutex::new(None);
    let work = || {
        while let Some(file) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
            if let Err(e) = sync_file(file) {
                next.store(files.len(), Ordering::Relaxed);
                let mut failed = failed
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                failed.get_or_insert(e);
            }
        }
    };
    std::thread::scope(|scope| {
        // This thread takes part, so a thread that cannot be started costs
        // only time.
        for _ in 1..files.len().min(MAX_PARALLEL_SYNCS) {
            if std::thread::Builder::new()
                .spawn_scoped(scope, work)
                .is_err()
            {
                break;
            }
        }
        work();
    });
    if let Some(e) = failed
        .into_inner()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
    {
        return Err(e);
    }
    #[cfg(test)]
    files.iter().for_each(|file| note_synced(file));
    Ok(())
}

/// Hand one file's contents to the disk.
fn sync_file(path: &Path) -> io::Result<()> {
    let opened = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path);
    let file = match opened {
        Ok(file) => file,
        Err(e) if gone_or_locked(&e) => return Ok(()),
        Err(e) => return Err(e),
    };
    // On macOS `sync_all` also makes the drive write out its whole cache, which
    // is slow. The sync of the directories does that once for every file.
    #[cfg(target_vendor = "apple")]
    {
        use std::os::fd::AsRawFd;
        // SAFETY: the descriptor is open for the duration of the call.
        if unsafe { libc::fsync(file.as_raw_fd()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    #[cfg(not(target_vendor = "apple"))]
    file.sync_all()
}

#[cfg(test)]
thread_local! {
    /// What this thread synced for a commit, in order.
    static SYNCED: std::cell::RefCell<Vec<PathBuf>> = const { std::cell::RefCell::new(Vec::new()) };
    /// Must hold at each of those syncs.
    pub(super) static SYNC_CHECK: std::cell::RefCell<Option<Box<dyn Fn() -> bool>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(super) fn note_synced(path: &Path) {
    SYNC_CHECK.with(|c| assert!(c.borrow().as_ref().is_none_or(|check| check())));
    SYNCED.with(|s| s.borrow_mut().push(path.to_path_buf()));
}

#[cfg(test)]
pub(super) fn take_synced() -> Vec<PathBuf> {
    SYNCED.with(|s| std::mem::take(&mut *s.borrow_mut()))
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
