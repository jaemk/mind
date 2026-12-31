//! Advisory file-lock for all persisted mind state.
//!
//! A single lock file at `<mind root>/.lock` serializes mutations and protects
//! concurrent readers from observing partial writes. The lock is advisory:
//! it constrains only mind processes that call this module.
//!
//! # Usage
//!
//! In `run`, right after `Paths::resolve`:
//!
//! ```ignore
//! let mut lock = lock::open(&paths)?;
//! let _guard = lock.write()?;    // exclusive, or lock.read()? for shared
//! // ... rest of command ...
//! // _guard dropped here, lock released
//! ```

use std::fs::{File, OpenOptions};

use fd_lock::RwLock;

use crate::error::{MindError, Result};
use crate::paths::{Paths, mkdir_p};

/// An opened lock file, ready to be locked shared or exclusively.
///
/// Keep this value alive for the duration you want the lock held; acquire a
/// guard via [`MindLock::write`] or [`MindLock::read`] and drop the guard to
/// release the OS lock.
pub struct MindLock {
    /// One lock file per mind home, the default home first (HOME-9).
    files: Vec<OneLock>,
}

struct OneLock {
    inner: RwLock<File>,
    /// Remembered so error messages carry the path.
    path: std::path::PathBuf,
    /// Whether the lock file opened for writing, so this home can carry a
    /// holder record (STO-84).
    writable: bool,
}

impl OneLock {
    fn holder_path(&self) -> std::path::PathBuf {
        holder_path(&self.path)
    }
}

/// RAII exclusive guard. Holds the OS write locks until dropped.
pub struct WriteGuard<'a> {
    /// Holder records this guard wrote (STO-84). `Drop` removes them before
    /// the fields drop, so while the locks are still held.
    holders: Vec<std::path::PathBuf>,
    _guards: Vec<fd_lock::RwLockWriteGuard<'a, File>>,
}

impl Drop for WriteGuard<'_> {
    fn drop(&mut self) {
        for path in &self.holders {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// RAII shared guard. Holds the OS read locks until dropped.
pub struct ReadGuard<'a> {
    _guards: Vec<fd_lock::RwLockReadGuard<'a, File>>,
}

/// Open (creating if necessary) the lock file of every mind home.
///
/// This does not acquire the lock yet; call [`MindLock::write`] or
/// [`MindLock::read`] on the returned value to block until the lock is held.
///
/// spec: HOME-9 -- every allowed home has its own `.lock`, taken in a fixed
/// order (the default home, then `extra_homes` order) so two commands cannot
/// deadlock. A home whose lock file cannot be opened for writing (a sandbox
/// that allows only reads there) is locked through a read-only handle, and one
/// with no lock file that cannot be created because writes are denied is
/// skipped: nothing will be written there. Any other failure to open the
/// default home's lock is an error, as before.
pub fn open(paths: &Paths) -> Result<MindLock> {
    let mut files = Vec::new();
    if let Some(lock) = open_one(&paths.mind_home, paths.lock_file(), true)? {
        files.push(lock);
    }
    for home in paths.extra_homes() {
        if let Some(lock) = open_one(&home, home.join(".lock"), false)? {
            files.push(lock);
        }
    }
    Ok(MindLock { files })
}

fn open_one(
    home: &std::path::Path,
    lock_path: std::path::PathBuf,
    required: bool,
) -> Result<Option<OneLock>> {
    // spec: HOME-9 -- an extra home that does not exist holds nothing to
    // guard, and creating it here would recreate a deleted project's `.mind`
    // (parents included) on every command, even a read. A command that melds
    // into it creates it later, still serialized by the default home's lock.
    if !required && !home.is_dir() {
        return Ok(None);
    }
    // The mind home must exist before we can create the lock file.
    let made = mkdir_p(home);
    let rw = OpenOptions::new()
        .create(true)
        .truncate(false) // lock token only; preserve existing content
        .read(true)
        .write(true)
        .open(&lock_path);
    // Only a home we may not write gets the read-only fallback; any other
    // failure (e.g. the lock path is a directory) is reported as before.
    let denied = |e: &std::io::Error| {
        matches!(
            e.kind(),
            std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::ReadOnlyFilesystem
        )
    };
    // A home that could not be created because writes are denied there is
    // read-only in the same sense as one whose lock file cannot be opened.
    let home_denied = matches!(&made, Err(MindError::Io { source, .. }) if denied(source));
    let (file, writable) = match rw {
        Ok(f) => (f, true),
        Err(e) if denied(&e) || home_denied => {
            match OpenOptions::new().read(true).open(&lock_path) {
                Ok(f) => (f, false),
                // Nothing can be written in this home, so there is nothing
                // for its lock to guard.
                Err(_) => return Ok(None),
            }
        }
        Err(_) if !required => return Ok(None),
        Err(e) => {
            made?;
            return Err(MindError::io(&lock_path, e));
        }
    };
    Ok(Some(OneLock {
        inner: RwLock::new(file),
        path: lock_path,
        writable,
    }))
}

/// The holder record beside a lock file: `<home>/.lock.holder` (STO-84).
fn holder_path(lock_path: &std::path::Path) -> std::path::PathBuf {
    lock_path.with_file_name(".lock.holder")
}

/// Who holds a home's exclusive lock (STO-84): written by the holder once it
/// has the lock and removed before it lets go, so a command that waits on the
/// lock can say what it waits on.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Holder {
    /// The holding process.
    pub pid: u32,
    /// The holder's command line, `mind <args>`, with any URL credential cut.
    pub command: String,
    /// The holder's working directory, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// When the holder took the lock, in Unix seconds. Defaulted, and unknown
    /// fields are ignored, so a record from another version still parses.
    #[serde(default)]
    pub started: u64,
}

/// Seconds since the Unix epoch.
pub(crate) fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl Holder {
    /// The record for this process.
    fn current() -> Holder {
        let args = std::env::args_os()
            .skip(1)
            .map(|a| redact_userinfo(&a.to_string_lossy()));
        let command = std::iter::once("mind".to_string())
            .chain(args)
            .collect::<Vec<_>>()
            .join(" ");
        Holder {
            pid: std::process::id(),
            command,
            cwd: std::env::current_dir()
                .ok()
                .map(|d| d.to_string_lossy().into_owned()),
            started: now_secs(),
        }
    }

    /// The wait-step label naming this holder (PRG-4).
    fn label(&self, now: u64) -> String {
        format!(
            "{WAITING}: {} (pid {}, running {})",
            self.command,
            self.pid,
            self.running(now)
        )
    }

    /// How long it has had the lock.
    fn running(&self, now: u64) -> String {
        elapsed(now.saturating_sub(self.started))
    }
}

/// `12s`, `3m04s`, `1h02m`.
fn elapsed(secs: u64) -> String {
    match secs {
        s if s < 60 => format!("{s}s"),
        s if s < 3600 => format!("{}m{:02}s", s / 60, s % 60),
        s => format!("{}h{:02}m", s / 3600, (s % 3600) / 60),
    }
}

/// Cut the userinfo (`user:token@`) out of a URL-shaped argument, so a
/// credential typed on the command line is never written to the holder record.
fn redact_userinfo(arg: &str) -> String {
    let Some(scheme_end) = arg.find("://") else {
        return arg.to_string();
    };
    let rest_start = scheme_end + 3;
    let rest = &arg[rest_start..];
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    match rest[..authority_end].rfind('@') {
        Some(at) => format!("{}{}", &arg[..rest_start], &rest[at + 1..]),
        None => arg.to_string(),
    }
}

/// Write this process's holder record into each writable home it locked
/// (STO-84). Best effort: a record that cannot be written only costs a waiter
/// its context, never the command.
fn write_holders(paths: Vec<std::path::PathBuf>) -> Vec<std::path::PathBuf> {
    let Ok(bytes) = serde_json::to_vec(&Holder::current()) else {
        return Vec::new();
    };
    paths
        .into_iter()
        .filter(|path| write_replace(path, &bytes).is_ok())
        .collect()
}

/// The holder-record paths of the homes whose lock file opened for writing.
fn holder_paths(files: &[OneLock]) -> Vec<std::path::PathBuf> {
    files
        .iter()
        .filter(|l| l.writable)
        .map(OneLock::holder_path)
        .collect()
}

/// Replace `path` through a temp file and a rename, so a waiter never reads a
/// half-written record. No fsync: the record is meaningless after a crash.
fn write_replace(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_file_name(format!(".lock.holder.tmp.{}", std::process::id()));
    std::fs::write(&tmp, bytes)
        .and_then(|()| std::fs::rename(&tmp, path))
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })
}

/// The live holder recorded beside `lock_path`, if any (STO-85). A record
/// that will not parse, or whose process is gone (a holder that crashed before
/// removing it), names no one.
pub fn read_holder(lock_path: &std::path::Path) -> Option<Holder> {
    let bytes = std::fs::read(holder_path(lock_path)).ok()?;
    let holder: Holder = serde_json::from_slice(&bytes).ok()?;
    process_alive(holder.pid).then_some(holder)
}

fn process_alive(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return false;
    };
    if pid <= 0 {
        return false;
    }
    // SAFETY: signal 0 sends nothing; it only checks the pid exists.
    let rc = unsafe { libc::kill(pid, 0) };
    rc == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

const WAITING: &str = "waiting for another mind command to finish";

/// How often a waiting command retries the lock and re-reads the holder.
const POLL: std::time::Duration = std::time::Duration::from_millis(100);

/// The wait-step label for a busy lock: the recorded holder when there is a
/// live one (STO-85), else the bare label (a shared holder records nothing).
fn wait_label(lock_path: &std::path::Path) -> String {
    match read_holder(lock_path) {
        Some(h) => h.label(now_secs()),
        None => WAITING.to_string(),
    }
}

/// Whether a non-blocking lock attempt failed because another holder has the
/// lock. Any other failure is not contention: the blocking call that follows
/// reports it instead of the wait polling forever.
fn contended<T>(r: std::io::Result<T>) -> bool {
    matches!(r, Err(e) if e.kind() == std::io::ErrorKind::WouldBlock)
}

/// Wait until `busy` reports the lock free, showing a progress step labeled
/// with the current holder (PRG-4, STO-85) and refreshing it as the holder or
/// its running time changes. Returns at once when the lock is already free.
// spec: PRG-4 STO-85
fn wait_while_busy(lock_path: &std::path::Path, mut busy: impl FnMut() -> bool) {
    if !busy() {
        return;
    }
    let mut label = wait_label(lock_path);
    let step = crate::progress::step(&label);
    while busy() {
        std::thread::sleep(POLL);
        let next = wait_label(lock_path);
        if next != label {
            step.set(&next);
            label = next;
        }
    }
}

/// The error for a lock its holder kept for too long.
fn busy_error(lock_path: &std::path::Path) -> MindError {
    let holder = read_holder(lock_path).map(|h| {
        let command = crate::sanitize::strip_ansi(&h.command);
        format!(" ({command}, pid {}, for {})", h.pid, h.running(now_secs()))
    });
    MindError::LockBusy {
        holder: holder.unwrap_or_default(),
    }
}

/// The error for a lock that a non-blocking attempt did not get.
fn not_locked(lock_path: &std::path::Path, error: std::io::Error) -> MindError {
    if error.kind() == std::io::ErrorKind::WouldBlock {
        busy_error(lock_path)
    } else {
        MindError::io(lock_path, error)
    }
}

/// Poll until `busy` reports the lock free or `deadline` passes.
fn wait_until(deadline: std::time::Instant, mut busy: impl FnMut() -> bool) {
    while busy() && std::time::Instant::now() < deadline {
        std::thread::sleep(POLL);
    }
}

/// Refuse to wait on a busy lock from inside a hook (HOOK-144): the holder is
/// the `mind` that ran the hook, which waits for the hook in turn.
// spec: HOOK-144
fn refuse_nested(busy: bool) -> Result<()> {
    if busy && crate::settings::Env.in_hook() {
        return Err(MindError::NestedInHook);
    }
    Ok(())
}

impl MindLock {
    /// Acquire the lock exclusively (mutating commands). Blocks until available.
    // spec: STO-40 STO-41 STO-42
    pub fn write(&mut self) -> Result<WriteGuard<'_>> {
        let busy = self
            .files
            .iter_mut()
            .any(|l| contended(l.inner.try_write()));
        refuse_nested(busy)?;
        let records = holder_paths(&self.files);
        let mut guards = Vec::new();
        // One home at a time in the fixed order (HOME-9), holding each lock
        // before waiting on the next, exactly as a plain blocking `write`
        // would. The probe releases at once; a holder that slips in before
        // the blocking call only means that wait shows no fresh label.
        for l in self.files.iter_mut() {
            let path = l.path.clone();
            wait_while_busy(&path, || contended(l.inner.try_write()));
            guards.push(l.inner.write().map_err(|e| MindError::io(&path, e))?);
        }
        Ok(WriteGuard {
            holders: write_holders(records),
            _guards: guards,
        })
    }

    /// Acquire the lock shared (read-only commands). Blocks until available.
    // spec: STO-40 STO-41 STO-42
    pub fn read(&self) -> Result<ReadGuard<'_>> {
        let busy = self.files.iter().any(|l| contended(l.inner.try_read()));
        refuse_nested(busy)?;
        let mut guards = Vec::new();
        for l in &self.files {
            wait_while_busy(&l.path, || contended(l.inner.try_read()));
            guards.push(l.inner.read().map_err(|e| MindError::io(&l.path, e))?);
        }
        Ok(ReadGuard { _guards: guards })
    }

    /// [`MindLock::write`] for a caller that cannot wait for as long as it
    /// takes: [`MindError::LockBusy`] when `patience` runs out.
    // spec: TUI-95
    pub fn write_within(&mut self, patience: std::time::Duration) -> Result<WriteGuard<'_>> {
        let deadline = std::time::Instant::now() + patience;
        let records = holder_paths(&self.files);
        let mut guards = Vec::new();
        for l in self.files.iter_mut() {
            let path = l.path.clone();
            wait_until(deadline, || contended(l.inner.try_write()));
            guards.push(l.inner.try_write().map_err(|e| not_locked(&path, e))?);
        }
        Ok(WriteGuard {
            holders: write_holders(records),
            _guards: guards,
        })
    }

    /// [`MindLock::write_within`] for the shared lock.
    // spec: TUI-95
    pub fn read_within(&self, patience: std::time::Duration) -> Result<ReadGuard<'_>> {
        let deadline = std::time::Instant::now() + patience;
        let mut guards = Vec::new();
        for l in &self.files {
            wait_until(deadline, || contended(l.inner.try_read()));
            guards.push(l.inner.try_read().map_err(|e| not_locked(&l.path, e))?);
        }
        Ok(ReadGuard { _guards: guards })
    }

    /// Try to acquire a shared lock without blocking. Returns `None` if the
    /// lock is already held exclusively by another process (e.g. during a TUI
    /// poll tick while a mutation is in progress). The TUI uses this for its
    /// ~1s refresh poll so it never freezes behind a writer (TUI-15, TUI-25).
    // spec: TUI-25
    pub fn try_read(&self) -> Option<ReadGuard<'_>> {
        let mut guards = Vec::new();
        for l in &self.files {
            guards.push(l.inner.try_read().ok()?);
        }
        Some(ReadGuard { _guards: guards })
    }

    /// Try to acquire the lock exclusively without blocking. Returns `None`
    /// while any other process holds it, so an unattended auto-update run
    /// steps aside instead of queueing behind the user (AUP-18).
    // spec: AUP-18
    pub fn try_write(&mut self) -> Option<WriteGuard<'_>> {
        let records = holder_paths(&self.files);
        let mut guards = Vec::new();
        for l in self.files.iter_mut() {
            guards.push(l.inner.try_write().ok()?);
        }
        Some(WriteGuard {
            holders: write_holders(records),
            _guards: guards,
        })
    }
}

#[cfg(test)]
mod tests;
