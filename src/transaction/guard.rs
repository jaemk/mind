//! Guards and scopes around the active transaction.

use super::*;

/// The configured homes, normalized, the default first.
pub(super) fn homes(paths: &Paths) -> Vec<PathBuf> {
    let mut homes: Vec<PathBuf> = Vec::new();
    for home in paths.all_homes() {
        let home = normalize_home(&home);
        if !homes.contains(&home) {
            homes.push(home);
        }
    }
    homes
}

/// Where a command transaction's journal may be: one per configured home.
/// A transaction keeps its journal in the home of its first change, so work
/// confined to an extra home writes nothing in the default one (HOME-1).
pub(crate) fn journal_files(paths: &Paths) -> Vec<PathBuf> {
    homes(paths).iter().map(|h| h.join(TX_JOURNAL)).collect()
}

/// A command's transaction (LIFE-59): opened while the exclusive state lock is
/// held, after [`recover`]. [`Guard::finish`] commits what is still pending;
/// dropping it unfinished (an error, a panic) rolls back everything recorded
/// since the last manifest save.
#[must_use]
pub(crate) struct Guard {
    owned: bool,
}

/// Open the command transaction. A transaction already open (a TUI action
/// inside a session) is joined instead.
pub(crate) fn begin(paths: &Paths) -> Guard {
    let mut guard = active();
    if guard.is_some() {
        return Guard { owned: false };
    }
    *guard = Some(Active::new(Some(homes(paths))));
    Guard { owned: true }
}

impl Guard {
    /// Settle the transaction by the command's outcome: commit on success,
    /// roll back on failure. Returns the settlement error, if any.
    pub(crate) fn settle<T>(self, outcome: &Result<T>) -> Result<()> {
        if outcome.is_ok() {
            self.finish()
        } else {
            drop(self);
            Ok(())
        }
    }

    /// Commit anything still pending and close the transaction.
    pub(crate) fn finish(mut self) -> Result<()> {
        if !self.owned {
            return Ok(());
        }
        self.owned = false;
        let Some(mut tx) = active().take() else {
            return Ok(());
        };
        if tx.poisoned {
            return Err(poisoned_error(tx.journal_path()));
        }
        tx.commit_without_manifests()
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        if !self.owned {
            return;
        }
        let Some(mut tx) = active().take() else {
            return;
        };
        if tx.poisoned {
            return;
        }
        match tx.rollback_to(0) {
            Ok(()) => {
                if let Some(journal) = tx.journal.take() {
                    let _ = journal.remove();
                }
            }
            Err(e) => crate::render::warn(format!(
                "could not roll back an unfinished change: {}; run `mind recall` to recover",
                crate::sanitize::strip_ansi(&e.to_string())
            )),
        }
    }
}

/// A unit of work inside the transaction, such as one item's install (the
/// savepoint of LIFE-4): [`Scope::done`] keeps its operations, dropping it
/// unfinished undoes them. With no command transaction open, the scope runs
/// its own volatile one, which `done` settles at once.
#[must_use]
pub(crate) struct Scope {
    start: usize,
    owned: bool,
    settled: bool,
}

pub(crate) fn scope() -> Scope {
    let mut guard = active();
    match guard.as_ref() {
        Some(tx) => Scope {
            start: tx.len(),
            owned: false,
            settled: false,
        },
        None => {
            *guard = Some(Active::new(None));
            Scope {
                start: 0,
                owned: true,
                settled: false,
            }
        }
    }
}

impl Scope {
    /// Keep this scope's operations. A volatile scope settles them now.
    pub(crate) fn done(mut self) -> Result<()> {
        self.settled = true;
        if !self.owned {
            return Ok(());
        }
        match active().take() {
            Some(mut tx) => tx.commit_without_manifests(),
            None => Ok(()),
        }
    }
}

impl Drop for Scope {
    fn drop(&mut self) {
        if self.settled {
            return;
        }
        let mut guard = active();
        if let Some(tx) = guard.as_mut()
            && !tx.poisoned
            && tx.rollback_to(self.start).is_err()
        {
            tx.poisoned = true;
        }
        if self.owned {
            *guard = None;
        }
    }
}
