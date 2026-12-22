//! The journal record and its operations.

use super::*;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Journal {
    pub(super) version: u32,
    pub(crate) decision: Decision,
    pub(crate) intents: Vec<Intent>,
    /// The journal's file; `None` for a volatile (in-memory) journal.
    #[serde(skip)]
    pub(super) file: Option<PathBuf>,
}

impl Journal {
    pub(super) fn new(file: Option<PathBuf>) -> Self {
        Self {
            version: VERSION,
            decision: Decision::Preparing,
            intents: Vec::new(),
            file,
        }
    }

    /// An in-memory journal: the same undo bookkeeping with nothing on disk.
    pub(crate) fn volatile() -> Self {
        Self::new(None)
    }

    /// Persist a new intent before the corresponding action. Callers must not
    /// begin applying operations until this method succeeds.
    pub(crate) fn record(&mut self, intent: Intent) -> io::Result<()> {
        if self.decision != Decision::Preparing {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "transaction already committed",
            ));
        }
        let mut next = self.clone();
        next.intents.push(intent);
        next.save()?;
        *self = next;
        Ok(())
    }

    /// Drop the last intent once it is undone (or never ran).
    pub(super) fn pop(&mut self) -> io::Result<()> {
        let mut next = self.clone();
        next.intents.pop();
        next.save()?;
        *self = next;
        Ok(())
    }

    /// Undo every intent past `start`, newest first, dropping each from the
    /// journal once undone. An interrupted undo may be retried: each step is
    /// idempotent and the journal only shrinks after a step completes.
    pub(super) fn undo_to(&mut self, start: usize) -> io::Result<()> {
        if self.decision != Decision::Preparing {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a committed transaction cannot be undone",
            ));
        }
        self.check_undo(start)?;
        while self.intents.len() > start {
            let last = self.intents.last().expect("non-empty").clone();
            undo(&last)?;
            crash_point();
            self.pop()?;
            crash_point();
        }
        Ok(())
    }

    /// Publish the exact intended manifest bytes after a commit decision. The
    /// caller must validate destinations and hold the exclusive state lock.
    /// Bytes are retained in the journal, so retry works after a completed
    /// rename consumed a staging file.
    pub(crate) fn finish_prevalidated_manifests(&self) -> io::Result<()> {
        if self.decision != Decision::Commit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "transaction is not committed",
            ));
        }
        // spec: LIFE-64 -- check every destination before publishing any, so
        // a manifest changed by another mind stops the commit whole.
        for intent in &self.intents {
            if let Intent::Manifest {
                destination,
                contents,
                prior: Some(prior),
                ..
            } = intent
            {
                check_unchanged(destination, contents, prior)?;
            }
        }
        for intent in &self.intents {
            if let Intent::Manifest {
                destination,
                contents,
                ..
            } = intent
            {
                publish(destination, contents)?;
                crash_point();
            }
        }
        Ok(())
    }

    /// Check that undoing every intent past `start`, newest first, finds each
    /// path in the state this transaction left (LIFE-64). The steps are
    /// replayed on a view of the files, since each undo changes what the
    /// next one finds; nothing on disk is touched.
    pub(super) fn check_undo(&self, start: usize) -> io::Result<()> {
        use std::collections::HashMap;
        // `None`: absent. `Some(id)`: present, with its identity if known.
        let mut view: HashMap<PathBuf, Option<Option<FileId>>> = HashMap::new();
        let state = |view: &HashMap<PathBuf, Option<Option<FileId>>>, path: &Path| {
            if let Some(state) = view.get(path) {
                return Ok((*state, true));
            }
            match fs::symlink_metadata(path) {
                Ok(meta) => Ok((Some(file_id(&meta)), false)),
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok((None, false)),
                Err(e) => Err(e),
            }
        };
        for intent in self.intents[start..].iter().rev() {
            match intent {
                Intent::Move { from, to, identity } => {
                    match (state(&view, from)?.0, state(&view, to)?.0) {
                        (Some(_), None) => {}
                        (None, Some(found)) => {
                            if let (Some(want), Some(found)) = (identity, found)
                                && *want != found
                            {
                                return Err(ambiguous(format!(
                                    "'{}' is no longer what this transaction moved there (another mind may have changed it)",
                                    to.display()
                                )));
                            }
                            view.insert(from.clone(), Some(found));
                            view.insert(to.clone(), None);
                        }
                        _ => {
                            return Err(ambiguous(format!(
                                "cannot tell whether '{}' was moved to '{}'",
                                from.display(),
                                to.display()
                            )));
                        }
                    }
                }
                Intent::CreateLink { path, target } => {
                    let (found, simulated) = state(&view, path)?;
                    if found.is_some()
                        && !simulated
                        && fs::read_link(path).ok().as_ref() != Some(target)
                    {
                        return Err(ambiguous(format!(
                            "'{}' is no longer the link this transaction created",
                            path.display()
                        )));
                    }
                    view.insert(path.clone(), None);
                }
                Intent::RemoveLink { path, target } => {
                    let (found, simulated) = state(&view, path)?;
                    if found.is_some()
                        && !simulated
                        && fs::read_link(path).ok().as_ref() != Some(target)
                    {
                        return Err(ambiguous(format!(
                            "'{}' is occupied; cannot restore its link to '{}'",
                            path.display(),
                            target.display()
                        )));
                    }
                    view.insert(path.clone(), Some(None));
                }
                Intent::Manifest { .. } | Intent::Hook { .. } | Intent::HookDone => {}
            }
        }
        Ok(())
    }

    /// Once recorded, a commit decision is irreversible and recovery must
    /// finish manifest publication instead of rolling back.
    pub(crate) fn commit(&mut self) -> io::Result<()> {
        if self.decision != Decision::Preparing {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "transaction already committed",
            ));
        }
        let mut next = self.clone();
        next.decision = Decision::Commit;
        next.save()?;
        *self = next;
        Ok(())
    }

    pub(crate) fn load(file: &Path) -> io::Result<Self> {
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        let input = options.open(file)?;
        if !input.metadata()?.file_type().is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "transaction journal must be a regular file",
            ));
        }
        let mut bytes = Vec::new();
        input
            .take((MAX_JOURNAL_BYTES + 1) as u64)
            .read_to_end(&mut bytes)?;
        if bytes.len() > MAX_JOURNAL_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "transaction journal exceeds size limit",
            ));
        }
        // spec: STO-94 -- before the strict parse, whose "unknown field" error
        // would not say that another mind has to finish this change.
        if let Some(found) = crate::state_version::newer_than(&bytes, VERSION) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "it uses schema version {found} but this mind only supports up to version {VERSION}; run any command with the newer `mind` that wrote it, or run `mind evolve` first"
                ),
            ));
        }
        let mut journal: Self = serde_json::from_slice(&bytes)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        if journal.version != VERSION {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unsupported transaction journal version",
            ));
        }
        journal.file = Some(file.to_path_buf());
        Ok(journal)
    }

    /// Create a new journal exclusively; never replace an unfinished one.
    pub(crate) fn begin(file: &Path) -> io::Result<Self> {
        let journal = Self::new(Some(file.to_path_buf()));
        let bytes = journal.serialized()?;
        let temp = temp_path(file)?;
        let result = (|| {
            let mut output = open_private_new(&temp)?;
            output.write_all(&bytes)?;
            output.sync_all()?;
            // Unlike rename, hard_link refuses to replace an existing journal.
            // The published file therefore contains either a complete journal
            // or the previous transaction's journal, never partial bytes.
            fs::hard_link(&temp, file)?;
            sync_parent(file)
        })();
        let _ = fs::remove_file(&temp);
        result?;
        Ok(journal)
    }

    /// Delete the journal file: the transaction is settled.
    pub(crate) fn remove(&self) -> io::Result<()> {
        let Some(file) = &self.file else {
            return Ok(());
        };
        match fs::remove_file(file) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        sync_parent(file)
    }

    pub(super) fn save(&self) -> io::Result<()> {
        let bytes = self.serialized()?;
        let Some(file) = &self.file else {
            return Ok(());
        };
        let temp = temp_path(file)?;
        let result = (|| {
            let mut output = open_private_new(&temp)?;
            output.write_all(&bytes)?;
            output.sync_all()?;
            fs::rename(&temp, file)?;
            sync_parent(file)
        })();
        if result.is_err() {
            let _ = fs::remove_file(temp);
        }
        result
    }

    pub(super) fn serialized(&self) -> io::Result<Vec<u8>> {
        struct Bounded(Vec<u8>);
        impl Write for Bounded {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                if bytes.len() > MAX_JOURNAL_BYTES.saturating_sub(self.0.len()) {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "transaction journal exceeds size limit",
                    ));
                }
                self.0.extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let mut output = Bounded(Vec::new());
        serde_json::to_writer(&mut output, self).map_err(io::Error::other)?;
        Ok(output.0)
    }

    /// Hooks that started and did not finish, oldest first.
    pub(super) fn interrupted_hooks(&self) -> Vec<String> {
        let mut open: Vec<String> = Vec::new();
        for intent in &self.intents {
            match intent {
                Intent::Hook { label } => open.push(label.clone()),
                Intent::HookDone => {
                    open.pop();
                }
                _ => {}
            }
        }
        open
    }
}
