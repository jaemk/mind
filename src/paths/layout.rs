//! Store and manifest paths, staging, and scratch directories.

use super::*;

impl Paths {
    /// The store root of a source's home.
    pub fn store_dir_of(&self, source: &str) -> PathBuf {
        self.home_of(source).join("store")
    }

    /// The allowed mind home a manifest `store` entry lives in: the extra home
    /// an absolute entry names when that home is allowed (HOME-7), else the
    /// default home. An absolute entry under no allowed home therefore stays
    /// confined to the default store root, so `uninstall` (LIFE-44) refuses to
    /// remove it rather than trusting whatever root the entry itself implies.
    // spec: HOME-7
    pub fn home_of_item_store(&self, store: &str) -> PathBuf {
        match home_of_store(store).map(|h| normalize_home(&h)) {
            Some(home) if self.extra_homes().contains(&home) => home,
            _ => self.mind_home.clone(),
        }
    }

    /// The store root a manifest `store` entry is confined to (LIFE-44,
    /// HOME-7): see [`Self::home_of_item_store`].
    pub fn store_root_of_item(&self, store: &str) -> PathBuf {
        self.home_of_item_store(store).join("store")
    }

    /// Whether an installed item's store copy is gone, so its links dangle.
    /// Only an absent path counts, not one that cannot be read.
    // spec: CLI-271
    pub fn store_copy_missing(&self, item: &crate::manifest::InstalledItem) -> bool {
        std::fs::symlink_metadata(self.mind_home.join(&item.store))
            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    }

    /// The store root of every allowed home, default first. A lobe symlink
    /// into any of them is mind's own (HOME-6).
    pub fn store_roots(&self) -> Vec<PathBuf> {
        self.all_homes().iter().map(|h| h.join("store")).collect()
    }

    /// Path to the global advisory lock file.
    // spec: STO-40
    pub fn lock_file(&self) -> PathBuf {
        self.mind_home.join(".lock")
    }

    pub fn sources_file(&self) -> PathBuf {
        self.mind_home.join("sources.json")
    }

    pub fn manifest_file(&self) -> PathBuf {
        self.mind_home.join("manifest.json")
    }

    /// The user config file (`config.toml`) under the mind home.
    pub fn config_file(&self) -> PathBuf {
        self.mind_home.join("config.toml")
    }

    /// Root under which melded repos are cloned.
    pub fn sources_dir(&self) -> PathBuf {
        self.mind_home.join("sources")
    }

    /// Root under which installed item copies live.
    pub fn store_dir(&self) -> PathBuf {
        self.mind_home.join("store")
    }

    /// The store location for one item, relative to `mind_home` (recorded in the
    /// manifest so uninstall removes exactly what was installed).
    pub fn store_rel(&self, kind: ItemKind, name: &str) -> String {
        format!("store/{}/{}", kind.as_str(), name)
    }

    /// The store location for one item of `source`: the relative form in the
    /// default home, the absolute path in an extra home (HOME-7), so
    /// `mind_home.join(store)` resolves either way.
    // spec: HOME-7
    pub fn store_rel_of(&self, source: &str, kind: ItemKind, name: &str) -> String {
        match self.source_home(source) {
            Some(home) => home
                .join(self.store_rel(kind, name))
                .to_string_lossy()
                .into_owned(),
            None => self.store_rel(kind, name),
        }
    }

    /// The store location for one installed item of `source`.
    pub fn store_item_of(&self, source: &str, kind: ItemKind, name: &str) -> PathBuf {
        self.mind_home.join(self.store_rel_of(source, kind, name))
    }

    /// Where a new item copy of `source` is built before it is swapped into the
    /// store: in the source's home, so the swap is a rename within one tree.
    pub fn staging_path_of(&self, source: &str, kind: ItemKind, name: &str) -> PathBuf {
        self.home_of(source)
            .join(".tmp")
            .join("staging")
            .join(kind.as_str())
            .join(name)
    }

    /// A `.tmp` directory for throwaway work tied to no source (`review`'s
    /// clone, the TUI preview): the first allowed home, default first, whose
    /// `.tmp` can be created and written (HOME-14). When none can, the
    /// default home's error is returned.
    // spec: HOME-14
    pub fn scratch_dir(&self) -> Result<PathBuf> {
        let mut first_err = None;
        for home in self.all_homes() {
            let tmp = home.join(".tmp");
            let probe = tmp.join(format!(".probe-{}", std::process::id()));
            let ok = mkdir_p(&tmp)
                .and_then(|()| std::fs::write(&probe, b"").map_err(|e| MindError::io(&probe, e)));
            match ok {
                Ok(()) => {
                    let _ = std::fs::remove_file(&probe);
                    return Ok(tmp);
                }
                Err(e) => {
                    first_err.get_or_insert(e);
                }
            }
        }
        Err(first_err.expect("the default home is always listed"))
    }

    /// A path of its own under [`Paths::scratch_dir`] for a throwaway clone,
    /// removed when the value drops. `what` names its use.
    // spec: HOME-14
    pub fn scratch_tree(&self, what: &str) -> Result<ScratchTree> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .subsec_nanos();
        let name = format!("{what}-{}-{nanos}", std::process::id());
        Ok(ScratchTree(self.scratch_dir()?.join(name)))
    }
}

/// See [`Paths::scratch_tree`].
pub struct ScratchTree(PathBuf);

impl std::ops::Deref for ScratchTree {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for ScratchTree {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl Drop for ScratchTree {
    fn drop(&mut self) {
        let _ = super::remove_tree(&self.0);
    }
}
