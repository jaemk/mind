//! Manifest commits and journal recovery.

use super::*;

/// Commit the command transaction with these manifest writes (LIFE-60):
/// record every home's intended manifest, record the commit decision, publish
/// them, and empty the trash. Returns `false` when no command transaction is
/// open, so the caller publishes on its own (STO-87).
pub(crate) fn commit_manifests(writes: &[(PathBuf, Vec<u8>)]) -> Result<bool> {
    let mut guard = active();
    let Some(tx) = guard.as_mut().filter(|tx| tx.durable.is_some()) else {
        return Ok(false);
    };
    if tx.poisoned {
        return Err(poisoned_error(tx.journal_path()));
    }
    for (destination, contents) in writes {
        let destination = normalize_home(destination);
        let prior = Prior::of(&destination).map_err(|e| MindError::io(&destination, e))?;
        tx.record(
            Intent::Manifest {
                staged: destination.clone(),
                destination,
                contents: contents.clone(),
                prior: Some(prior),
            },
            None,
        )?;
    }
    if tx.journal.is_none() {
        // Nothing recorded and no manifest changed: nothing to commit.
        return Ok(true);
    }
    let file = tx.journal_path();
    let mut journal = tx.journal.take().expect("checked above");
    // From the decision on, failure leaves the journal for recovery to finish.
    tx.poisoned = true;
    journal.commit().map_err(|e| MindError::io(&file, e))?;
    crash_point();
    journal
        .finish_prevalidated_manifests()
        .map_err(|e| MindError::io(&file, e))?;
    empty_trash(&journal.intents);
    crash_point();
    journal.remove().map_err(|e| MindError::io(&file, e))?;
    crash_point();
    tx.poisoned = false;
    Ok(true)
}

// ---------------------------------------------------------------------------
// Recovery (LIFE-61)
// ---------------------------------------------------------------------------

/// The first journal that awaits recovery: a command transaction's, or a
/// per-home manifest journal (STO-87).
fn pending_journal(paths: &Paths) -> Result<Option<PathBuf>> {
    let files = journal_files(paths)
        .into_iter()
        .chain(crate::manifest::manifest_journal_files(paths));
    for file in files {
        match fs::symlink_metadata(&file) {
            Ok(_) => return Ok(Some(file)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(MindError::io(&file, e)),
        }
    }
    Ok(None)
}

/// Whether any journal awaits recovery.
pub(crate) fn pending(paths: &Paths) -> Result<bool> {
    Ok(pending_journal(paths)?.is_some())
}

/// Refuse to go on while recovery is pending: a dry run must not write
/// state, and recovery does (STO-87, LIFE-61).
pub(crate) fn refuse_pending(paths: &Paths) -> Result<()> {
    match pending_journal(paths)? {
        Some(path) => Err(MindError::RecoveryPending { path }),
        None => Ok(()),
    }
}

/// Recover every unfinished journal, then delete the copies an interrupted
/// command staged and did not install. The caller holds the exclusive state
/// lock. Per-home manifest journals go first, so the manifests the command
/// journal's validation reads are whole.
pub(crate) fn recover(paths: &Paths) -> Result<()> {
    let mut notes = Vec::new();
    let result = recover_noting(paths, &mut notes);
    notes.iter().for_each(crate::render::warn);
    result
}

/// [`recover`], adding what it rolled back to `notes` in place of printing it.
pub(crate) fn recover_noting(paths: &Paths, notes: &mut Vec<String>) -> Result<()> {
    crate::manifest::recover_manifest_journal(paths)?;
    for file in journal_files(paths) {
        recover_command_journal(paths, &file, notes)?;
    }
    // spec: LIFE-76 -- the process can end before a journal names its staged
    // copy. A copy that cannot be deleted is left for the next install.
    for home in homes(paths) {
        let staging = home.join(".tmp").join("staging");
        if ancestors_confined(&staging, &home) {
            let _ = remove_any(&staging);
        }
    }
    Ok(())
}

pub(super) fn invalid(file: &Path, reason: impl ToString) -> MindError {
    MindError::TransactionJournal {
        path: file.to_path_buf(),
        reason: reason.to_string(),
    }
}

/// How a kind of journal reports one that fails validation. The file is kept.
pub(crate) type Invalid = fn(&Path, String) -> MindError;

/// Map a journal I/O failure: malformed content is an invalid journal, any
/// other failure (permissions, a full disk) stays an I/O error.
pub(crate) fn journal_error(file: &Path, error: io::Error, invalid: Invalid) -> MindError {
    if error.kind() == io::ErrorKind::InvalidData {
        invalid(file, error.to_string())
    } else {
        MindError::io(file, error)
    }
}

/// Read the journal at `file`, `None` when there is none.
pub(crate) fn open_journal(file: &Path, invalid: Invalid) -> Result<Option<Journal>> {
    match fs::symlink_metadata(file) {
        Ok(meta) if meta.file_type().is_symlink() => {
            return Err(invalid(file, "the journal must not be a symlink".into()));
        }
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(MindError::io(file, e)),
    }
    match Journal::load(file) {
        Ok(journal) => Ok(Some(journal)),
        // Replaced by a dangling symlink between the check above and the open
        // (O_NOFOLLOW): fail closed rather than treating it as absent.
        Err(e) if e.kind() == io::ErrorKind::NotFound => match fs::symlink_metadata(file) {
            Err(missing) if missing.kind() == io::ErrorKind::NotFound => Ok(None),
            Ok(_) => Err(invalid(file, "the journal is a dangling symlink".into())),
            Err(other) => Err(MindError::io(file, other)),
        },
        Err(e) => Err(journal_error(file, e, invalid)),
    }
}

pub(super) fn recover_command_journal(
    paths: &Paths,
    file: &Path,
    notes: &mut Vec<String>,
) -> Result<()> {
    let Some(mut journal) = open_journal(file, invalid)? else {
        return Ok(());
    };
    let roots = Roots::of(paths);
    for intent in &journal.intents {
        roots
            .check(intent)
            .map_err(|reason| invalid(file, reason))?;
    }
    match journal.decision {
        Decision::Commit => {
            journal
                .finish_prevalidated_manifests()
                .map_err(|e| journal_error(file, e, invalid))?;
            empty_trash(&journal.intents);
            crash_point();
        }
        Decision::Preparing => {
            let hooks = journal.interrupted_hooks();
            journal
                .undo_to(0)
                .map_err(|e| journal_error(file, e, invalid))?;
            // spec: LIFE-62 -- a hook's own effects are not undone; say so.
            let note = match hooks.as_slice() {
                [] => String::new(),
                hooks => format!(
                    "; these hooks had started, and their effects were not undone, so inspect \
                     them: {}",
                    hooks
                        .iter()
                        .map(|h| crate::sanitize::strip_ansi(h))
                        .collect::<Vec<_>>()
                        .join("; ")
                ),
            };
            notes.push(format!(
                "rolled back an interrupted change to installed items{note}"
            ));
        }
    }
    journal.remove().map_err(|e| MindError::io(file, e))
}

/// The lobes a recovered journal may act in (LIFE-61), as a check: whether
/// `path` lies under one, with no symlinked ancestor escaping it. Anything else
/// that writes at a path read from a manifest (CLI-91) trusts the same set, so
/// an extra home's manifest cannot name a lobe of its own.
pub(crate) struct TrustedLobes(Vec<PathBuf>);

impl TrustedLobes {
    pub(crate) fn of(paths: &Paths) -> Self {
        Self(Roots::of(paths).lobes)
    }

    pub(crate) fn contains(&self, path: &Path) -> bool {
        Roots::under(&normalize_home(path), &[&self.0])
    }

    pub(crate) fn paths(&self) -> &[PathBuf] {
        &self.0
    }
}

/// Where a recovered journal may act (LIFE-61): the configured homes' stores
/// and `.tmp` trees, the lobes, and each home's manifest.
pub(super) struct Roots {
    pub(super) homes: Vec<PathBuf>,
    pub(super) stores: Vec<PathBuf>,
    pub(super) tmps: Vec<PathBuf>,
    pub(super) lobes: Vec<PathBuf>,
}

impl Roots {
    pub(super) fn of(paths: &Paths) -> Self {
        let homes: Vec<PathBuf> = paths
            .all_homes()
            .iter()
            .map(|h| normalize_home(h))
            .collect();
        let stores = homes.iter().map(|h| h.join("store")).collect();
        let tmps = homes.iter().map(|h| h.join(".tmp")).collect();
        let mut lobes: Vec<PathBuf> = Vec::new();
        if let Ok(homes) = paths.agent_homes() {
            lobes.extend(homes.into_iter().map(|l| normalize_home(&l.path)));
        }
        // spec: LIFE-61 -- the lobes recorded when an install linked into an
        // extra-home source's lobe. These come from the default home's config.
        lobes.extend(paths.known_lobes());
        // spec: LIFE-61 -- a source's lobe is read only for a source in the
        // default home. An extra-home source's lobe comes from that home's
        // registry and clone (`--lobe`, `[source] lobe`). Whoever can write the
        // home can write those files, the same as the journal being checked,
        // so such a lobe is trusted only once `known-lobes` records it.
        let default_home = normalize_home(&paths.mind_home);
        if let Ok(registry) = crate::source::Registry::load(paths) {
            for source in &registry.sources {
                if normalize_home(&paths.home_of(&source.name)) != default_home {
                    continue;
                }
                if let Ok(Some(lobe)) = paths.source_lobe(&source.name) {
                    lobes.push(normalize_home(&lobe));
                }
            }
        }
        // spec: LIFE-61 -- only the DEFAULT home's manifest: its items' lobes
        // are as trusted as the config that lives beside it. An extra home's
        // `manifest.json` is written by whoever can write that home, the same
        // as the journal being checked, so its `lobe` values would let a
        // crafted journal name any directory as a lobe and have undo rename a
        // file into it.
        if let Ok(manifest) = crate::manifest::Manifest::load_file(&paths.manifest_file()) {
            lobes.extend(
                manifest
                    .items
                    .values()
                    .filter_map(|i| i.lobe.as_deref())
                    .map(|l| normalize_home(Path::new(l))),
            );
        }
        Self {
            homes,
            stores,
            tmps,
            lobes,
        }
    }

    pub(super) fn under(path: &Path, roots: &[&[PathBuf]]) -> bool {
        roots
            .iter()
            .flat_map(|r| r.iter())
            .any(|root| lexically_contained(path, root) && ancestors_confined(path, root))
    }

    pub(super) fn check(&self, intent: &Intent) -> std::result::Result<(), String> {
        let outside = |p: &Path| {
            format!(
                "'{}' is outside every store, lobe and .tmp tree",
                p.display()
            )
        };
        match intent {
            // A transaction only moves within mind's own trees (staging into
            // the store) or into its trash (a store copy, a lobe entry); undo
            // moves back. A crafted journal must not move a mind-controlled
            // file into a lobe, nor have the commit delete in one.
            Intent::Move { from, to, .. } => {
                if !Self::under(from, &[&self.stores, &self.tmps, &self.lobes]) {
                    return Err(outside(from));
                }
                if !Self::under(to, &[&self.stores, &self.tmps]) {
                    return Err(format!(
                        "'{}' is outside every store and .tmp tree",
                        to.display()
                    ));
                }
                let into_trash = Self::under(to, &[&self.tmps]) && is_trash(to);
                if is_trash(to) && !into_trash {
                    return Err(format!(
                        "trash '{}' is outside every .tmp tree",
                        to.display()
                    ));
                }
                if !Self::under(from, &[&self.stores, &self.tmps]) && !into_trash {
                    return Err(format!(
                        "lobe entry '{}' may only move into a .tmp trash",
                        from.display()
                    ));
                }
                Ok(())
            }
            Intent::CreateLink { path, target } | Intent::RemoveLink { path, target } => {
                if !Self::under(path, &[&self.lobes]) {
                    return Err(format!("link '{}' is outside every lobe", path.display()));
                }
                // A relative MIND_HOME writes link targets relative to the
                // working directory, as the store path itself was.
                let target = normalize_home(target);
                if !self.stores.iter().any(|s| lexically_contained(&target, s)) {
                    return Err(format!(
                        "link target '{}' is outside every store",
                        target.display()
                    ));
                }
                Ok(())
            }
            Intent::Manifest {
                destination,
                contents,
                ..
            } => {
                if !self
                    .homes
                    .iter()
                    .any(|h| *destination == h.join("manifest.json"))
                {
                    return Err(format!(
                        "destination '{}' is not a configured home's manifest",
                        destination.display()
                    ));
                }
                crate::manifest::check_journal_payload(contents)
            }
            Intent::Hook { .. } | Intent::HookDone => Ok(()),
        }
    }
}
