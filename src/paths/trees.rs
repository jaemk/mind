//! Removing and renaming a directory tree that holds read-only directories.
//!
//! A hook can leave some in a store copy or a clone (Go's module cache is
//! read-only), and the system refuses to empty one, or to move one into another
//! directory, even for its owner.

use std::io;
use std::path::Path;

/// `fs::remove_dir_all`, for a tree that may hold read-only directories: when
/// it is refused, the tree's directories are made writable and it runs again.
// spec: LIFE-73
pub(crate) fn remove_tree(path: &Path) -> io::Result<()> {
    match std::fs::remove_dir_all(path) {
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            unlock_dirs(path);
            std::fs::remove_dir_all(path)
        }
        other => other,
    }
}

/// `fs::rename`, for a directory that may itself be read-only. Its mode is the
/// same afterwards, whether or not the rename worked.
// spec: LIFE-73
pub(crate) fn rename_tree(from: &Path, to: &Path) -> io::Result<()> {
    match std::fs::rename(from, to) {
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            let Some(mode) = unlock_dir(from) else {
                return Err(e);
            };
            let retried = std::fs::rename(from, to);
            let now_at = if retried.is_ok() { to } else { from };
            let _ = std::fs::set_permissions(now_at, mode);
            retried
        }
        other => other,
    }
}

/// Give the owner full access to every directory of the tree at `root`. A
/// symlink is not followed. One that cannot be changed is left for the caller's
/// second attempt to report.
fn unlock_dirs(root: &Path) {
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        unlock_dir(&dir);
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                pending.push(entry.path());
            }
        }
    }
}

/// Give the owner full access to the directory `dir` (not a symlink to one),
/// and return the permissions it had. `None` when nothing changed.
#[cfg(unix)]
fn unlock_dir(dir: &Path) -> Option<std::fs::Permissions> {
    use std::os::unix::fs::PermissionsExt;
    let meta = std::fs::symlink_metadata(dir).ok()?;
    let before = meta.permissions();
    if !meta.is_dir() || before.mode() & 0o700 == 0o700 {
        return None;
    }
    let mode = std::fs::Permissions::from_mode(before.mode() | 0o700);
    std::fs::set_permissions(dir, mode).ok()?;
    Some(before)
}

#[cfg(not(unix))]
fn unlock_dir(_dir: &Path) -> Option<std::fs::Permissions> {
    None
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("mind-trees-{name}-{}", std::process::id()));
        let _ = remove_tree(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn chmod(path: &Path, mode: u32) {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    fn mode(path: &Path) -> u32 {
        fs::symlink_metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn remove_tree_removes_read_only_and_unsearchable_directories() {
        // spec: LIFE-73
        let base = scratch("remove");
        let tree = base.join("tree");
        let deep = tree.join("pkg/mod/lib");
        fs::create_dir_all(&deep).unwrap();
        fs::write(deep.join("file"), "x").unwrap();
        // A link out of the tree: what it leads to is not touched.
        let outside = base.join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("kept"), "x").unwrap();
        std::os::unix::fs::symlink(&outside, tree.join("link")).unwrap();
        chmod(&outside, 0o555);
        chmod(&deep, 0o555);
        chmod(&tree.join("pkg/mod"), 0o000);
        chmod(&tree, 0o555);

        remove_tree(&tree).unwrap();
        assert!(!tree.exists());
        assert!(outside.join("kept").is_file());
        assert_eq!(mode(&outside), 0o555);
        remove_tree(&base).unwrap();
    }

    #[test]
    fn rename_tree_moves_a_read_only_directory_and_keeps_its_mode() {
        // spec: LIFE-73
        let base = scratch("rename");
        let from = base.join("a/tree");
        fs::create_dir_all(&from).unwrap();
        fs::write(from.join("file"), "x").unwrap();
        fs::create_dir_all(base.join("b")).unwrap();
        chmod(&from, 0o555);

        let to = base.join("b/tree");
        rename_tree(&from, &to).unwrap();
        assert!(!from.exists());
        assert!(to.join("file").is_file());
        assert_eq!(mode(&to), 0o555);

        // A rename that still fails leaves the mode as it was.
        let missing = base.join("no/such/tree");
        assert!(rename_tree(&to, &missing).is_err());
        assert_eq!(mode(&to), 0o555);
        remove_tree(&base).unwrap();
    }
}
