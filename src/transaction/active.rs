//! The active transaction.

use super::*;

// ---------------------------------------------------------------------------
// The active transaction
// ---------------------------------------------------------------------------

pub(super) struct Active {
    /// The configured homes (default first) a durable journal may go in, or
    /// `None` for a volatile transaction.
    pub(super) durable: Option<Vec<PathBuf>>,
    /// The open journal; `None` until the first operation is recorded.
    pub(super) journal: Option<Journal>,
    pub(super) id: String,
    pub(super) seq: u64,
    /// A rollback or a commit failed part-way: the journal on disk is the
    /// record now, and recovery must settle it before anything else runs.
    pub(super) poisoned: bool,
}

impl Active {
    pub(super) fn new(durable: Option<Vec<PathBuf>>) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default();
        Self {
            durable,
            journal: None,
            id: format!("{}-{nanos}", std::process::id()),
            seq: 0,
            poisoned: false,
        }
    }

    pub(super) fn journal_path(&self) -> PathBuf {
        if let Some(file) = self.journal.as_ref().and_then(|j| j.file.clone()) {
            return file;
        }
        self.durable
            .as_ref()
            .and_then(|homes| homes.first())
            .map(|home| home.join(TX_JOURNAL))
            .unwrap_or_default()
    }

    /// The home the journal goes in: the first configured home that holds
    /// `hint` (HOME-1: work confined to one home writes nothing in another),
    /// else the default home.
    pub(super) fn home_for(homes: &[PathBuf], hint: Option<&Path>) -> PathBuf {
        hint.and_then(|hint| {
            let hint = normalize_home(hint);
            homes.iter().find(|home| hint.starts_with(home)).cloned()
        })
        .or_else(|| homes.first().cloned())
        .unwrap_or_default()
    }

    pub(super) fn io(&self, e: io::Error) -> MindError {
        MindError::io(self.journal_path(), e)
    }

    pub(super) fn journal(&mut self, hint: Option<&Path>) -> Result<&mut Journal> {
        if self.journal.is_none() {
            let journal = match &self.durable {
                Some(homes) => {
                    let file = Self::home_for(homes, hint).join(TX_JOURNAL);
                    Journal::begin(&file).map_err(|e| MindError::io(&file, e))?
                }
                None => Journal::volatile(),
            };
            self.journal = Some(journal);
        }
        Ok(self.journal.as_mut().expect("just set"))
    }

    pub(super) fn len(&self) -> usize {
        self.journal.as_ref().map_or(0, |j| j.intents.len())
    }

    pub(super) fn record(&mut self, intent: Intent, hint: Option<&Path>) -> Result<()> {
        let hint = hint.or(match &intent {
            Intent::Move { to, .. } => Some(to.as_path()),
            Intent::CreateLink { target, .. } | Intent::RemoveLink { target, .. } => {
                Some(target.as_path())
            }
            Intent::Manifest { destination, .. } => Some(destination.as_path()),
            Intent::Hook { .. } | Intent::HookDone => None,
        });
        self.journal(hint)?;
        let file = self.journal_path();
        self.journal
            .as_mut()
            .expect("opened above")
            .record(intent)
            .map_err(|e| MindError::io(&file, e))?;
        crash_point();
        Ok(())
    }

    /// Forget the last intent: its operation failed without changing anything.
    pub(super) fn unrecord(&mut self) {
        let result = match self.journal.as_mut() {
            Some(j) => j.pop(),
            None => Ok(()),
        };
        if result.is_err() {
            self.poisoned = true;
        }
    }

    pub(super) fn trash_path(&mut self, home: &Path) -> PathBuf {
        self.seq += 1;
        normalize_home(home)
            .join(".tmp")
            .join("tx")
            .join(&self.id)
            .join(self.seq.to_string())
    }

    pub(super) fn rollback_to(&mut self, start: usize) -> Result<()> {
        let file = self.journal_path();
        if let Some(journal) = self.journal.as_mut() {
            journal
                .undo_to(start)
                .map_err(|e| MindError::io(&file, e))?;
        }
        Ok(())
    }

    /// Settle with no manifest to publish: commit what ran, empty the trash.
    pub(super) fn commit_without_manifests(&mut self) -> Result<()> {
        let Some(mut journal) = self.journal.take() else {
            return Ok(());
        };
        if journal.intents.is_empty() {
            return journal.remove().map_err(|e| self.io(e));
        }
        journal.commit().map_err(|e| self.io(e))?;
        crash_point();
        empty_trash(&journal.intents).map_err(|e| self.io(e))?;
        crash_point();
        journal.remove().map_err(|e| self.io(e))
    }
}

thread_local! {
    // The transaction belongs to the thread running the command: installs run
    // on that thread, and in-process tests run commands on parallel threads
    // that must not join each other's transactions. One small allocation per
    // thread is leaked to hand out a `'static` guard.
    static ACTIVE: &'static Mutex<Option<Active>> = Box::leak(Box::new(Mutex::new(None)));
}

pub(super) fn active() -> MutexGuard<'static, Option<Active>> {
    ACTIVE
        .with(|slot| *slot)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub(super) fn poisoned_error(path: PathBuf) -> MindError {
    MindError::TransactionJournal {
        path,
        reason: "an earlier step could not be rolled back; run `mind recall` to recover".into(),
    }
}

/// Run `op` inside the active transaction (a [`Scope`] guarantees one).
pub(super) fn with_active<R>(op: impl FnOnce(&mut Active) -> Result<R>) -> Result<R> {
    let mut guard = active();
    let tx = guard
        .as_mut()
        .expect("a transaction operation runs inside a transaction scope");
    if tx.poisoned {
        return Err(poisoned_error(tx.journal_path()));
    }
    op(tx)
}
