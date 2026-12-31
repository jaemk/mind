//! The journal record and its operations.
//!
//! The file is a log: a header line, then one JSON [`Entry`] per line. Each
//! entry is appended and synced before what it announces happens, so a crash
//! can only cut the last line short, and what that line announced never began.

use std::borrow::Cow;

use super::*;

/// The first line of the file.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    version: u32,
}

/// One appended line.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
enum Entry<'a> {
    /// An intent, recorded before its operation.
    Add(Cow<'a, Intent>),
    /// The newest intent still held was undone, or never ran.
    Undo,
    /// The commit decision.
    Commit,
}

/// The whole-file form schema version 1 used, rewritten for every change. A
/// mind of that version can have left one behind.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WholeFile {
    version: u32,
    decision: Decision,
    intents: Vec<Intent>,
}

const WHOLE_FILE_VERSION: u32 = 1;

/// Room kept under the size limit for each intent's `Undo` line and for the
/// `Commit` line, so a journal that took an intent can always settle it.
pub(super) const SETTLE_BYTES: usize = 16;

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Journal {
    pub(crate) decision: Decision,
    pub(crate) intents: Vec<Intent>,
    /// The journal's file; `None` for a volatile (in-memory) journal.
    pub(super) file: Option<PathBuf>,
    /// How much of the file is whole entries. Anything past it is an append
    /// that failed or was cut short, dropped by the next one. `None`: the file
    /// is not in the log form yet, and the next append rewrites it.
    pub(super) len: Option<usize>,
    /// Where a hook put something in place of a link that had itself replaced
    /// the user's entry. This process's rollback clears those paths. It is not
    /// in the file: a journal read back never says to delete a lobe entry.
    // spec: LIFE-78
    hook_took: BTreeSet<PathBuf>,
}

/// `value` as one line, or an error when it is over `limit` bytes. Bounded
/// while it is written, so an oversized value is not built in memory first.
fn line<T: Serialize>(value: &T, limit: usize) -> io::Result<Vec<u8>> {
    struct Bounded(Vec<u8>, usize);
    impl Write for Bounded {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if bytes.len() > self.1.saturating_sub(self.0.len()) {
                return Err(too_large());
            }
            self.0.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut output = Bounded(Vec::new(), limit);
    serde_json::to_writer(&mut output, value).map_err(io::Error::other)?;
    output.write_all(b"\n")?;
    Ok(output.0)
}

fn too_large() -> io::Error {
    invalid_data("transaction journal exceeds size limit")
}

fn invalid_data(reason: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

impl Journal {
    fn new(file: Option<PathBuf>, len: Option<usize>) -> Self {
        Self {
            decision: Decision::Preparing,
            intents: Vec::new(),
            file,
            len,
            hook_took: BTreeSet::new(),
        }
    }

    /// An in-memory journal: the same undo bookkeeping with nothing on disk.
    pub(crate) fn volatile() -> Self {
        Self::new(None, None)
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
        // This intent's own `Undo` line and the `Commit` line are the two.
        let reserve = SETTLE_BYTES * (self.intents.len() + 2);
        self.append(&Entry::Add(Cow::Borrowed(&intent)), reserve)?;
        self.intents.push(intent);
        Ok(())
    }

    /// Drop the last intent once it is undone (or never ran).
    pub(super) fn pop(&mut self) -> io::Result<()> {
        self.append(&Entry::Undo, 0)?;
        self.intents.pop();
        Ok(())
    }

    /// Take over what a hook that just ended changed, so that a rollback does
    /// not stop at it (LIFE-78). A file renamed over a store copy (`sed -i`) is
    /// that copy now. What took the place of a link is not the transaction's:
    /// the steps at that path are forgotten, back to the one that moved the
    /// user's entry from there, which goes back in its place. The next append
    /// writes the change to the file.
    pub(super) fn adopt_changes(&mut self) {
        // The last step at a path is the one that left what a hook then found.
        let mut later: BTreeSet<PathBuf> = BTreeSet::new();
        let mut taken: BTreeSet<PathBuf> = BTreeSet::new();
        for intent in self.intents.iter_mut().rev() {
            match intent {
                Intent::Move { from, to, identity } => {
                    if !later.contains(to)
                        && let Some(now) = identity_of(to)
                        && *identity != Some(now)
                    {
                        *identity = Some(now);
                        self.len = None;
                    }
                    later.extend([from.clone(), to.clone()]);
                    if taken.remove(from) {
                        self.hook_took.insert(from.clone());
                    }
                }
                Intent::CreateLink { path, target } | Intent::RemoveLink { path, target } => {
                    if later.insert(path.clone())
                        && fs::read_link(&path).ok().as_ref() != Some(target)
                        && fs::symlink_metadata(&path).is_ok()
                    {
                        taken.insert(path.clone());
                    }
                    if taken.contains(path) {
                        // Nothing to undo. Not removed: a scope counts intents.
                        *intent = Intent::HookDone;
                        self.len = None;
                    }
                }
                Intent::Manifest { .. } | Intent::Hook { .. } | Intent::HookDone => {}
            }
        }
    }

    /// Append one entry and sync it, leaving `reserve` bytes under the limit.
    fn append(&mut self, entry: &Entry, reserve: usize) -> io::Result<()> {
        let Some(file) = &self.file else {
            return Ok(());
        };
        let len = match self.len {
            Some(len) => len,
            None => self.rewrite(file)?,
        };
        self.len = Some(len);
        let limit = MAX_JOURNAL_BYTES.saturating_sub(len + reserve);
        let bytes = line(entry, limit)?;
        let mut output = OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(file)?;
        // Drops what a failed or interrupted append left past the last whole
        // entry, so this one starts a line of its own.
        output.set_len(len as u64)?;
        output.seek(io::SeekFrom::End(0))?;
        let written = output.write_all(&bytes).and_then(|()| output.sync_data());
        if let Err(e) = written {
            let _ = output.set_len(len as u64);
            return Err(e);
        }
        self.len = Some(len + bytes.len());
        Ok(())
    }

    /// Replace `file` with this journal in the log form, returning its length.
    fn rewrite(&self, file: &Path) -> io::Result<usize> {
        let mut bytes = line(&Header { version: VERSION }, MAX_JOURNAL_BYTES)?;
        let entries = self
            .intents
            .iter()
            .map(|i| Entry::Add(Cow::Borrowed(i)))
            .chain((self.decision == Decision::Commit).then_some(Entry::Commit));
        for entry in entries {
            bytes.extend(line(&entry, MAX_JOURNAL_BYTES - bytes.len())?);
        }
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
        result.map(|()| bytes.len())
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
            let cleared = match &last {
                Intent::Move { from, to, .. } if self.makes_way(from, to) => clear(from, to)?,
                _ => None,
            };
            undo(&last)?;
            if let Some(cleared) = cleared {
                discard(&cleared);
            }
            crash_point();
            self.pop()?;
            crash_point();
        }
        Ok(())
    }

    /// Whether what a hook left at `from` makes way for the user's entry that
    /// `to` holds.
    fn makes_way(&self, from: &Path, to: &Path) -> bool {
        is_trash(to) && self.hook_took.contains(from)
    }

    /// Publish the exact intended manifest bytes after a commit decision. The
    /// caller must validate destinations and hold the exclusive state lock.
    /// The journal has the bytes, so an interrupted publication can be retried.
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
                Ok(meta) => Ok((Some(Some(file_id(&meta))), false)),
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok((None, false)),
                Err(e) => Err(e),
            }
        };
        for intent in self.intents[start..].iter().rev() {
            match intent {
                Intent::Move { from, to, identity } => {
                    // A staged copy is deleted once it is moved back.
                    let staged = is_staged(from, to);
                    let makes_way = self.makes_way(from, to);
                    match (state(&view, from)?.0, state(&view, to)?.0) {
                        (Some(_), None) => {}
                        (None, None) if staged => {}
                        (before, Some(found)) if before.is_none() || makes_way => {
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
                    if staged {
                        view.insert(from.clone(), None);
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
        self.sync_changes()?;
        self.append(&Entry::Commit, 0)?;
        self.decision = Decision::Commit;
        Ok(())
    }

    /// Sync the files of every tree the intents moved into place, then every
    /// directory they changed, each once. Until the commit decision an intent
    /// undoes its operation whether or not it reached the disk; after it nothing
    /// does, so all of them must have by then.
    // spec: LIFE-59 LIFE-72
    fn sync_changes(&self) -> io::Result<()> {
        let mut dirs = BTreeSet::new();
        let mut files = BTreeSet::new();
        for intent in &self.intents {
            match intent {
                Intent::Move { from, to, .. } => {
                    dirs.extend(from.parent().map(Path::to_path_buf));
                    dirs.extend(to.parent().map(Path::to_path_buf));
                    // What is in the trash is deleted next.
                    if !is_trash(to) {
                        collect_tree(to, &mut files, &mut dirs)?;
                    }
                }
                Intent::CreateLink { path, .. } | Intent::RemoveLink { path, .. } => {
                    dirs.extend(path.parent().map(Path::to_path_buf));
                }
                Intent::Manifest { .. } | Intent::Hook { .. } | Intent::HookDone => {}
            }
        }
        sync_files(&files.into_iter().collect::<Vec<_>>())?;
        for dir in dirs {
            match File::open(&dir) {
                Ok(open) => open.sync_all()?,
                // A staging directory already cleaned up holds nothing to keep.
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
            #[cfg(test)]
            note_synced(&dir);
        }
        Ok(())
    }

    pub(crate) fn load(file: &Path) -> io::Result<Self> {
        let input = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(file)?;
        if !input.metadata()?.file_type().is_file() {
            return Err(invalid_data("transaction journal must be a regular file"));
        }
        let mut bytes = Vec::new();
        input
            .take((MAX_JOURNAL_BYTES + 1) as u64)
            .read_to_end(&mut bytes)?;
        if bytes.len() > MAX_JOURNAL_BYTES {
            return Err(too_large());
        }
        let first = bytes.split(|b| *b == b'\n').next().unwrap_or_default();
        // spec: STO-94 -- before the strict parse, whose "unknown field" error
        // would not say that another mind has to finish this change. A schema
        // may keep its version on the first line or in the whole file.
        let newer = crate::state_version::newer_than(first, VERSION)
            .or_else(|| crate::state_version::newer_than(&bytes, VERSION));
        if let Some(found) = newer {
            return Err(invalid_data(format!(
                "it uses schema version {found} but this mind only supports up to version {VERSION}; run any command with the newer `mind` that wrote it, or run `mind evolve` first"
            )));
        }
        let mut journal = match serde_json::from_slice::<Header>(first) {
            Ok(Header { version: VERSION }) => Self::replay(&bytes)?,
            _ => {
                let whole: WholeFile = serde_json::from_slice(&bytes).map_err(invalid_data)?;
                if whole.version != WHOLE_FILE_VERSION {
                    return Err(invalid_data("unsupported transaction journal version"));
                }
                Self {
                    decision: whole.decision,
                    intents: whole.intents,
                    ..Self::new(None, None)
                }
            }
        };
        journal.file = Some(file.to_path_buf());
        Ok(journal)
    }

    /// Rebuild a journal from its log. An unterminated last line is an append
    /// the crash cut short, before what it announced began, so it is dropped.
    /// Any other line that does not fit fails closed.
    fn replay(bytes: &[u8]) -> io::Result<Self> {
        let len = bytes.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
        let mut journal = Self::new(None, Some(len));
        for entry in bytes[..len].split_inclusive(|b| *b == b'\n').skip(1) {
            if journal.decision == Decision::Commit {
                return Err(invalid_data("an entry follows the commit decision"));
            }
            match serde_json::from_slice(entry).map_err(invalid_data)? {
                Entry::Add(intent) => journal.intents.push(intent.into_owned()),
                Entry::Undo => {
                    if journal.intents.pop().is_none() {
                        return Err(invalid_data("an undo has no intent before it"));
                    }
                }
                Entry::Commit => journal.decision = Decision::Commit,
            }
        }
        Ok(journal)
    }

    /// Create a new journal exclusively; never replace an unfinished one.
    pub(crate) fn begin(file: &Path) -> io::Result<Self> {
        let bytes = line(&Header { version: VERSION }, MAX_JOURNAL_BYTES)?;
        let journal = Self::new(Some(file.to_path_buf()), Some(bytes.len()));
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
