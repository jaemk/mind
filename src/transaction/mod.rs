//! Durable transaction journals for installs and manifest publication.
//!
//! A journal records each filesystem operation before it is attempted, then a
//! commit decision once the manifests that describe the result are known.
//! Recovery after an interruption reads the journal back: before the commit
//! decision it undoes every recorded operation in reverse (LIFE-59); after it,
//! it finishes publishing the recorded manifests and empties the transaction's
//! trash (LIFE-60).
//!
//! Two journal sites exist:
//!
//! - `<mind home>/.tx-journal.json` (this module): one per command, in the
//!   home of its first change (HOME-1). Every install and uninstall step joins
//!   it ([`scope`]); a manifest save commits it ([`commit_manifests`]), across
//!   every home at once.
//! - `<home>/.manifest-journal.json` (`manifest.rs`, STO-87): a manifest save
//!   made outside a command transaction publishes each home on its own.
//!
//! Replaced store copies and link targets are not deleted while a transaction
//! is open: they move to a trash directory (`<home>/.tmp/tx/<id>/<n>`) that is
//! emptied after the commit, so rollback can always move them back.

use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

use serde::{Deserialize, Serialize};

use crate::error::{MindError, Result};
use crate::paths::{Paths, normalize_home};

mod active;
mod fsops;
mod guard;
mod journal;
mod ops;
mod recover;

use active::*;
pub(crate) use fsops::*;
pub(crate) use guard::*;
pub(crate) use journal::*;
pub(crate) use ops::*;
pub(crate) use recover::*;

const VERSION: u32 = 2;
// Journal contents originate in writable mind homes. Bound both reads and
// writes so an oversized or malicious journal cannot exhaust memory and we
// never commit a journal that this version cannot subsequently recover.
const MAX_JOURNAL_BYTES: usize = 16 * 1024 * 1024;
static TEMP_ID: AtomicU64 = AtomicU64::new(0);

/// The command transaction's journal file name, in the home of its first change.
pub(crate) const TX_JOURNAL: &str = ".tx-journal.json";

/// An intent is recorded before its filesystem operation is attempted. Undo is
/// idempotent, so recovery need not know whether the operation ran.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) enum Intent {
    /// A rename. Undo moves it back. `identity` is the moved entry's
    /// (device, inode) where the platform has one, so undo never moves an
    /// entry this transaction did not put there (LIFE-64).
    Move {
        from: PathBuf,
        to: PathBuf,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        identity: Option<FileId>,
    },
    /// A symlink at `path` to `target` was created. Undo removes it.
    CreateLink { path: PathBuf, target: PathBuf },
    /// mind's own symlink at `path` (to `target`) was removed. Undo recreates it.
    RemoveLink { path: PathBuf, target: PathBuf },
    /// The intended manifest bytes are retained in the journal so replay can
    /// verify a destination even if a completed rename consumed the stage.
    /// `prior` is the destination before this transaction: publishing never
    /// overwrites a file that changed since (LIFE-64).
    Manifest {
        staged: PathBuf,
        destination: PathBuf,
        contents: Vec<u8>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prior: Option<Prior>,
    },
    /// A hook started. Its effects are not undone (LIFE-62).
    Hook { label: String },
    /// The most recent [`Intent::Hook`] finished.
    HookDone,
}

/// A filesystem entry's (device, inode). A rename keeps it.
pub(crate) type FileId = (u64, u64);

#[cfg(unix)]
fn file_id(meta: &fs::Metadata) -> Option<FileId> {
    use std::os::unix::fs::MetadataExt;
    Some((meta.dev(), meta.ino()))
}

#[cfg(not(unix))]
fn file_id(_meta: &fs::Metadata) -> Option<FileId> {
    None
}

/// The identity of the entry at `path` (not following a symlink), if any.
fn identity_of(path: &Path) -> Option<FileId> {
    fs::symlink_metadata(path).ok().as_ref().and_then(file_id)
}

/// A file's state before a transaction replaced it (LIFE-64).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Prior {
    Absent,
    /// [`crate::hash::fingerprint_bytes`] of its contents.
    Contents(String),
}

impl Prior {
    pub(crate) fn of(path: &Path) -> io::Result<Self> {
        match fs::read(path) {
            Ok(bytes) => Ok(Self::Contents(crate::hash::fingerprint_bytes(&bytes))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::Absent),
            Err(e) => Err(e),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Decision {
    Preparing,
    Commit,
}

// Test-only fault injection (LIFE-63): with `MIND_TEST_CRASH_AT=<n>`
// (`Env::crash_at`), the process exits abruptly (no destructors, no cleanup) at
// the n-th journal transition, as if it were killed there. Debug builds only.
/// The exit status of an injected crash.
#[cfg(debug_assertions)]
pub(crate) const CRASH_STATUS: i32 = 86;

#[cfg(debug_assertions)]
fn crash_point() {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    static AT: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    let Some(at) = *AT.get_or_init(|| crate::settings::Env.crash_at()) else {
        return;
    };
    if COUNT.fetch_add(1, Ordering::SeqCst) + 1 == at {
        let _ = std::io::stdout().flush();
        // SAFETY: `_exit` ends the process at once; that is the point.
        unsafe { libc::_exit(CRASH_STATUS) };
    }
}

#[cfg(not(debug_assertions))]
fn crash_point() {}

#[cfg(test)]
mod tests;
