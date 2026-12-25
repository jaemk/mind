//! Walking and copying item trees, including the depth caps and special files.

use super::*;

/// Maximum directory nesting inside a single item tree (LIFE-52), far above
/// any real layout. Converts a pathological or crafted deeply-nested source
/// into a structured error instead of a stack overflow. Shared with the
/// `hash_path` walk in `hash.rs`.
pub(crate) const MAX_ITEM_TREE_DEPTH: usize = 128;

/// The LIFE-52 depth-cap error, naming the path where the cap was hit.
pub(crate) fn depth_exceeded(path: &Path) -> MindError {
    MindError::io(
        path,
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("item tree exceeds {MAX_ITEM_TREE_DEPTH} nested directories"),
        ),
    )
}

/// The LIFE-65 error for an item-tree entry that is neither a regular file, a
/// directory, nor a symlink (a FIFO, socket, or device node). Raised from the
/// file type alone, before the entry is opened: opening a FIFO for reading
/// blocks until a writer appears, which would hang the verb under the lock.
pub(crate) fn not_regular_file(path: &Path) -> MindError {
    MindError::io(
        path,
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "item tree entry is not a regular file, directory, or symlink",
        ),
    )
}

/// Open `path` for reading as a regular file, refusing anything else from the
/// opened handle's own type (LIFE-65). Callers have already checked the type,
/// but the entry can be swapped between that check and this open; on unix the
/// open is `O_NONBLOCK`, so a FIFO swapped in fails the check here rather than
/// blocking the open. `O_NONBLOCK` has no effect on reading a regular file.
pub(crate) fn open_regular(path: &Path) -> Result<std::fs::File> {
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NONBLOCK);
    }
    let file = opts.open(path).map_err(|e| MindError::io(path, e))?;
    let meta = file.metadata().map_err(|e| MindError::io(path, e))?;
    if !meta.is_file() {
        return Err(not_regular_file(path));
    }
    Ok(file)
}

/// Copy the regular file `src` to `dst` with its permission bits, as
/// `fs::copy` does, but from a handle [`open_regular`] checked: `fs::copy`
/// opens `src` by path, so an entry swapped for a FIFO after the caller's type
/// check would block it (LIFE-65, HOME-18).
pub(super) fn copy_regular_file(src: &Path, dst: &Path) -> Result<()> {
    let mut from = open_regular(src)?;
    let perms = from
        .metadata()
        .map_err(|e| MindError::io(src, e))?
        .permissions();
    let mut to = std::fs::File::create(dst).map_err(|e| MindError::io(dst, e))?;
    std::io::copy(&mut from, &mut to).map_err(|e| MindError::io(dst, e))?;
    to.set_permissions(perms).map_err(|e| MindError::io(dst, e))
}

/// Every file under `dir`, recursively, depth-capped (LIFE-52).
///
/// `pub(crate)` so the LNK-18 pre-install reference scan in `commands/` walks
/// an item tree exactly the way the install path does: one capped walker that
/// surfaces a structured error, rather than a second, uncapped one whose
/// failures are silent.
pub(crate) fn collect_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) -> Result<()> {
    collect_files_at(dir, out, 0)
}

// spec: LIFE-52
pub(super) fn collect_files_at(
    dir: &Path,
    out: &mut Vec<std::path::PathBuf>,
    depth: usize,
) -> Result<()> {
    if depth > MAX_ITEM_TREE_DEPTH {
        return Err(depth_exceeded(dir));
    }
    let rd = std::fs::read_dir(dir).map_err(|e| MindError::io(dir, e))?;
    for entry in rd {
        let entry = entry.map_err(|e| MindError::io(dir, e))?;
        let path = entry.path();
        let ft = entry.file_type().map_err(|e| MindError::io(&path, e))?;
        // spec: DSC-124 -- a link is not followed: two self-links would
        // otherwise branch the walk exponentially well inside the depth cap.
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            collect_files_at(&path, out, depth + 1)?;
        } else {
            out.push(path);
        }
    }
    Ok(())
}

/// Best-effort removal of a file, dir, or symlink; "not found" is success.
pub(crate) fn remove_path(path: &Path) -> Result<()> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(MindError::io(path, e)),
    };
    let res = if meta.is_dir() {
        crate::paths::remove_tree(path)
    } else {
        std::fs::remove_file(path)
    };
    res.map_err(|e| MindError::io(path, e))
}

/// Copy a source item tree into `dst`, refusing any symlink entry (LIFE-42).
///
/// Uses `symlink_metadata` (no-follow) to determine whether each entry is a
/// directory, a regular file, or a symlink. A symlink anywhere in the tree is
/// rejected with an `ItemSymlink` error naming it, so a crafted source
/// cannot exfiltrate secrets or cause unbounded recursion via a directory cycle.
///
/// `pub(crate)` so `link-project --snapshot`'s frozen copy reuses the same
/// symlink rejection.
pub(crate) fn copy_recursive(src: &Path, dst: &Path) -> Result<()> {
    copy_recursive_at(src, dst, 0, src, &crate::ignore::IgnoreSet::default())
}

/// Copy an item tree, skipping what its ignore set excludes (IGN-10).
///
/// `root` stays the item root across the recursion so a pattern is matched
/// against the ITEM-relative path, which is how they are written in
/// `mind.toml`. An ignored directory is not descended into, so its subtree
/// costs nothing to skip and cannot contribute a file by another route.
pub(crate) fn copy_recursive_ignoring(
    src: &Path,
    dst: &Path,
    ignore: &crate::ignore::IgnoreSet,
) -> Result<()> {
    copy_recursive_at(src, dst, 0, src, ignore)
}

// spec: LIFE-52 -- depth-capped; LIFE-42's symlink rejection already blocks
// cycle-driven recursion, the cap covers plain deep nesting.
pub(super) fn copy_recursive_at(
    src: &Path,
    dst: &Path,
    depth: usize,
    root: &Path,
    ignore: &crate::ignore::IgnoreSet,
) -> Result<()> {
    if depth > MAX_ITEM_TREE_DEPTH {
        return Err(depth_exceeded(src));
    }
    let meta = std::fs::symlink_metadata(src).map_err(|e| MindError::io(src, e))?;
    if meta.file_type().is_symlink() {
        return Err(MindError::ItemSymlink {
            path: src.to_path_buf(),
        });
    }
    if meta.is_dir() {
        mkdir_p(dst)?;
        let rd = std::fs::read_dir(src).map_err(|e| MindError::io(src, e))?;
        for entry in rd {
            let entry = entry.map_err(|e| MindError::io(src, e))?;
            let from = entry.path();
            // spec: IGN-10 -- excluded here, and by the identical test in the
            // hash walk, so what is not installed is not hashed. Classified with
            // `symlink_metadata` (no-follow), same as the hash walk, so a
            // symlink pointing at a directory is never a directory to either: a
            // directory-only rule (all four built-ins, and any `name/` entry)
            // does not match it, so it hard-fails LIFE-42's symlink rejection
            // instead of being silently skipped; a no-slash rule matches it in
            // both walks and it is skipped by both.
            let rel = from.strip_prefix(root).unwrap_or(&from);
            let from_meta =
                std::fs::symlink_metadata(&from).map_err(|e| MindError::io(&from, e))?;
            let is_dir = from_meta.is_dir();
            if ignore.is_ignored(rel, is_dir) {
                continue;
            }
            let to = dst.join(entry.file_name());
            copy_recursive_at(&from, &to, depth + 1, root, ignore)?;
        }
    } else {
        // spec: LIFE-65 -- checked from the type alone before anything opens
        // the source, since opening a FIFO for reading blocks.
        if !meta.is_file() {
            return Err(not_regular_file(src));
        }
        if let Some(parent) = dst.parent() {
            mkdir_p(parent)?;
        }
        copy_regular_file(src, dst)?;
    }
    Ok(())
}

/// Every symlink [`copy_recursive_ignoring`] would refuse in the item tree at
/// `root`, sorted: `root` itself when it is one, else those under it that
/// `ignore` does not exclude.
// spec: LIFE-68
pub(crate) fn symlinks_in(
    root: &Path,
    ignore: &crate::ignore::IgnoreSet,
) -> Result<Vec<std::path::PathBuf>> {
    let mut found = Vec::new();
    let mut pending = vec![(root.to_path_buf(), 0usize)];
    while let Some((path, depth)) = pending.pop() {
        if depth > MAX_ITEM_TREE_DEPTH {
            return Err(depth_exceeded(&path));
        }
        let meta = std::fs::symlink_metadata(&path).map_err(|e| MindError::io(&path, e))?;
        // spec: IGN-10
        let rel = path.strip_prefix(root).unwrap_or(&path);
        if depth > 0 && ignore.is_ignored(rel, meta.is_dir()) {
            continue;
        }
        if meta.file_type().is_symlink() {
            found.push(path);
        } else if meta.is_dir() {
            for entry in std::fs::read_dir(&path).map_err(|e| MindError::io(&path, e))? {
                let entry = entry.map_err(|e| MindError::io(&path, e))?;
                pending.push((entry.path(), depth + 1));
            }
        }
    }
    found.sort();
    Ok(found)
}

/// Refuse a batch in which an item contains a symlink. Runs before anything is
/// installed, so the items ahead of it are not left installed without the rest.
// spec: LIFE-68
pub(crate) fn refuse_item_symlinks<'a>(
    batch: impl IntoIterator<Item = &'a CatalogItem>,
) -> Result<()> {
    for item in batch {
        if let Some(path) = symlinks_in(&item.path, &item.ignore_set()?)?
            .into_iter()
            .next()
        {
            return Err(MindError::ItemSymlink { path });
        }
    }
    Ok(())
}

/// Maximum directory nesting in a whole source clone copied by
/// [`copy_tree_keeping_links`] (HOME-18).
///
/// Far deeper than [`MAX_ITEM_TREE_DEPTH`], because a clone is a whole
/// repository rather than one item: vendored dependency trees
/// (`node_modules`, `vendor/`, generated code) nest well past what an item
/// layout does, and real repositories stay under a hundred levels or so. At
/// 1024 levels a path is past Linux's 4096-byte `PATH_MAX` for any components
/// longer than three bytes, so the cap only fires on a tree that is
/// pathological on purpose (on macOS, whose `PATH_MAX` is 1024 bytes, the
/// path limit fails such a walk first). The walk is iterative, so the cap
/// bounds the work, not the stack.
pub(crate) const MAX_CLONE_TREE_DEPTH: usize = 1024;

/// Copy a whole tree (a source clone) to `dst`, recreating each symlink as a
/// symlink rather than following it. For moving a clone between mind homes
/// on different filesystems (HOME-8), where a rename fails.
///
/// spec: HOME-18 -- an entry that is not a regular file, directory, or symlink
/// is never opened: opening a FIFO for reading blocks until a writer appears.
/// A FIFO is recreated at the destination with its permission bits; a socket
/// or device node cannot be (a socket is dead once its listener is gone, a
/// device node needs root) and is skipped. Git stores none of these, so each
/// was made locally (a hook, a tool) and a fresh clone would not have it
/// either. The skipped paths are returned for the caller to report. The walk is
/// depth-capped at [`MAX_CLONE_TREE_DEPTH`].
pub(crate) fn copy_tree_keeping_links(src: &Path, dst: &Path) -> Result<Vec<std::path::PathBuf>> {
    let mut skipped = Vec::new();
    let mut pending = vec![(src.to_path_buf(), dst.to_path_buf(), 0usize)];
    while let Some((from, to, depth)) = pending.pop() {
        let meta = std::fs::symlink_metadata(&from).map_err(|e| MindError::io(&from, e))?;
        let ft = meta.file_type();
        if ft.is_symlink() {
            let target = std::fs::read_link(&from).map_err(|e| MindError::io(&from, e))?;
            symlink(&target, &to)?;
        } else if ft.is_dir() {
            if depth > MAX_CLONE_TREE_DEPTH {
                return Err(MindError::io(
                    &from,
                    std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        format!("source clone exceeds {MAX_CLONE_TREE_DEPTH} nested directories"),
                    ),
                ));
            }
            mkdir_p(&to)?;
            for entry in std::fs::read_dir(&from).map_err(|e| MindError::io(&from, e))? {
                let entry = entry.map_err(|e| MindError::io(&from, e))?;
                pending.push((entry.path(), to.join(entry.file_name()), depth + 1));
            }
        } else if ft.is_file() {
            copy_regular_file(&from, &to)?;
        } else if is_fifo(&ft) {
            make_fifo(&to, &meta)?;
        } else {
            skipped.push(from);
        }
    }
    Ok(skipped)
}

#[cfg(unix)]
pub(super) fn is_fifo(ft: &std::fs::FileType) -> bool {
    use std::os::unix::fs::FileTypeExt;
    ft.is_fifo()
}

#[cfg(not(unix))]
pub(super) fn is_fifo(_ft: &std::fs::FileType) -> bool {
    false
}

/// Create a FIFO at `path` with the permission bits of `like`.
#[cfg(unix)]
pub(super) fn make_fifo(path: &Path, like: &std::fs::Metadata) -> Result<()> {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::PermissionsExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).map_err(|_| {
        MindError::io(
            path,
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "path holds a NUL byte"),
        )
    })?;
    let mode = (like.permissions().mode() & 0o7777) as libc::mode_t;
    // SAFETY: `c` is a valid NUL-terminated path for the duration of the call.
    if unsafe { libc::mkfifo(c.as_ptr(), mode) } != 0 {
        return Err(MindError::io(path, std::io::Error::last_os_error()));
    }
    // mkfifo applies the umask; set the recorded bits exactly.
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode as u32))
        .map_err(|e| MindError::io(path, e))
}

#[cfg(not(unix))]
pub(super) fn make_fifo(_path: &Path, _like: &std::fs::Metadata) -> Result<()> {
    unreachable!("is_fifo is false off unix")
}

#[cfg(unix)]
pub(super) fn symlink(target: &Path, link: &Path) -> Result<()> {
    std::os::unix::fs::symlink(target, link).map_err(|e| MindError::io(link, e))
}

#[cfg(not(unix))]
pub(super) fn symlink(target: &Path, link: &Path) -> Result<()> {
    // On non-unix, fall back to a copy so the layout still works. Known
    // limitation: a copied link is not recognized as mind's own by the clobber
    // guard (`ensure_unoccupied` keys on "symlink into the store"), so reinstall
    // / upgrade over it reports `LinkOccupied`. mind is unix-first; see the
    // platform-limitation note in spec/lifecycle.md.
    copy_recursive(target, link)
}
