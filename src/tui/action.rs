//! Execute a confirmed TUI action by calling the appropriate `commands::*` fn.
//!
//! Each action acquires the EXCLUSIVE lock for its duration, then releases it.
//! The verb functions (commands::learn/forget/sync/upgrade/unmeld) print to
//! stdout. In the TUI's alternate screen / raw mode that stray output corrupts
//! the display (line feeds without carriage returns staircase and scroll), so we
//! capture stdout for the duration of the action (TUI-24) and surface a one-line
//! summary in the status bar instead of letting it reach the terminal. Errors
//! are returned as MindError so the App can show them inline.
//!
//! No verb logic is reimplemented here; we call the existing command functions
//! directly (TUI-20..23).

use std::sync::atomic::{AtomicI32, Ordering};

use crate::commands;
use crate::error::Result;
use crate::lock;
use crate::paths::Paths;
use crate::tui::app::{ActionKind, PendingAction};
use crate::tui::data::{self, Snapshot};

/// Serialize the stdout redirect in `with_captured_stdout`: it dup2's the
/// process-global stdout fd, so two captures must never overlap. The TUI runs
/// actions one at a time, but the unit tests run concurrently.
static CAPTURE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Execute a confirmed action under an exclusive lock, returning a fresh
/// snapshot and a one-line summary of the verb's output. The verb prints to
/// stdout; we capture it so it cannot corrupt the alternate screen and show the
/// summary in the status bar instead (TUI-24).
// spec: TUI-20 TUI-21 TUI-22 TUI-23 TUI-24 TUI-25 STO-40 STO-41
pub fn execute(paths: &Paths, action: PendingAction) -> Result<(Snapshot, String)> {
    execute_inner(paths, action, true)
}

/// Like `execute` but WITHOUT capturing stdout: the verb prints to, and reads
/// from, the real terminal. The caller must have suspended the TUI first
/// (`term::with_suspended`) so the verb's interactive prompts (a `meld`'s hook
/// and install confirmation) behave exactly as they do from the CLI (TUI-44).
// spec: TUI-44 TUI-30 TUI-25
pub fn execute_interactive(paths: &Paths, action: PendingAction) -> Result<(Snapshot, String)> {
    execute_inner(paths, action, false)
}

/// The real stdout and stderr while an action's output is captured, else -1.
static REAL_FDS: [AtomicI32; 2] = [AtomicI32::new(-1), AtomicI32::new(-1)];

/// Point stdout and stderr at the terminal again, for a panic inside an action
/// whose output is captured. The capture still ends as usual when it unwinds.
// spec: TUI-40
pub fn release_stdout() {
    for (real, fd) in REAL_FDS
        .iter()
        .zip([libc::STDOUT_FILENO, libc::STDERR_FILENO])
    {
        let real = real.load(Ordering::SeqCst);
        if real >= 0 {
            // SAFETY: both are open while the capture runs.
            unsafe { libc::dup2(real, fd) };
        }
    }
}

/// Run `f` with whatever it prints kept off the alternate screen (TUI-24).
pub fn captured<R>(f: impl FnOnce() -> R) -> R {
    with_captured_stdout(f).0
}

/// Shared body of `execute` / `execute_interactive`. With `capture` true the
/// verb's stdout is redirected to a buffer (so stray output cannot corrupt the
/// alt-screen) and reduced to a one-line summary; with `capture` false the verb
/// runs on the real terminal and the summary is empty.
fn execute_inner(
    paths: &Paths,
    action: PendingAction,
    capture: bool,
) -> Result<(Snapshot, String)> {
    // Acquire the exclusive lock for the duration of the action (TUI-25). A
    // suspended one waits for it as the CLI does, with Ctrl-C at hand.
    // spec: STO-40 STO-41 TUI-25 TUI-95
    let mut lock = lock::open(paths)?;
    let _guard = if capture {
        lock.write_within(super::LOCK_PATIENCE)?
    } else {
        lock.write()?
    };
    let mut notes = Vec::new();
    if capture {
        crate::transaction::recover_noting(paths, &mut notes)?;
    } else {
        crate::transaction::recover(paths)?;
    }
    // spec: LIFE-62 -- a TUI action is one transaction, like a CLI verb.
    let tx = crate::transaction::begin(paths);

    let (result, captured) = if capture {
        // Run the verb with stdout captured so nothing leaks onto the alt-screen.
        // spec: TUI-44 -- a prompt it reaches refuses instead of blocking on a
        // raw-mode read nobody can see; the caller reruns it unsuspended.
        crate::prompt::set_captured(true);
        let r = with_captured_stdout(|| dispatch_settled(paths, action.kind, &action.upgrade_keys));
        crate::prompt::set_captured(false);
        r
    } else {
        // Interactive: the TUI is suspended, so let the verb own the terminal.
        // spec: DSC-102 -- its scan warnings too. The poll cannot scan now, as
        // this holds the lock.
        let _loud = crate::render::scan_quiet().then(|| crate::render::ScanQuiet::set(false));
        (
            dispatch_settled(paths, action.kind, &action.upgrade_keys),
            String::new(),
        )
    };
    tx.settle(&result)?;
    result?;

    // Still under the exclusive lock, so no other command can come in between.
    let snapshot = data::load_locked(paths)?;
    notes.extend(Some(summary_line(&captured)).filter(|line| !line.is_empty()));
    Ok((snapshot, notes.join("\n")))
}

/// [`dispatch`], then offer the items hooks the action made pending, as the
/// CLI does after a verb (HOOK-191, HOOK-198). The plan answer the action got
/// covers them; an `unmeld` offers its source's itself (HOOK-192).
// spec: HOOK-191 HOOK-198
fn dispatch_settled(paths: &Paths, kind: ActionKind, upgrade_keys: &[String]) -> Result<()> {
    let verb = items_verb(&kind);
    // spec: TUI-77 -- `--accept-hooks` in the meld line covers these too.
    let accept = match &kind {
        ActionKind::Meld { args } => args.accept.accept(),
        _ => crate::hook::Accept::default(),
    };
    let _answers = crate::hook::consent::scope();
    let before = verb.map(|_| crate::hook::items::snapshot(paths));
    dispatch(paths, kind, upgrade_keys, false)?;
    if let (Some(verb), Some(before)) = (verb, before) {
        crate::hook::items::settle(
            paths,
            &before,
            verb,
            &crate::hook::items::Scope::Touched,
            accept,
        )?;
    }
    Ok(())
}

/// The verb an action's items document names, or `None` for an action that
/// changes no installed item (or, for `unmeld`, offers its own).
fn items_verb(kind: &ActionKind) -> Option<&'static str> {
    match kind {
        ActionKind::Learn { .. }
        | ActionKind::LearnMany { .. }
        | ActionKind::EnableProfile { .. }
        | ActionKind::InstallProfiles { .. } => Some("learn"),
        ActionKind::Forget { .. }
        | ActionKind::ForgetSource { .. }
        | ActionKind::DisableProfile { .. } => Some("forget"),
        ActionKind::Meld { .. } => Some("meld"),
        ActionKind::Sync => Some("sync"),
        ActionKind::Upgrade => Some("upgrade"),
        ActionKind::Forced(inner) => items_verb(inner),
        ActionKind::Unmeld { .. }
        | ActionKind::ForgetUnmanaged { .. }
        | ActionKind::LobeAdd { .. }
        | ActionKind::LobeRemove { .. }
        | ActionKind::SetNamespace { .. } => None,
    }
}

/// Dispatch one confirmed action to its command function. No verb logic is
/// reimplemented here (TUI-20..23). `upgrade_keys` is only meaningful for
/// `ActionKind::Upgrade` (TUI-72, TUI-73): the exact item keys the confirm
/// modal listed and the user consented to. `force` is set only for a
/// `Forced` retry (TUI-80) and turns an install's link conflict into an
/// overwrite (`--force`) instead of an error.
fn dispatch(paths: &Paths, kind: ActionKind, upgrade_keys: &[String], force: bool) -> Result<()> {
    let clobber = if force {
        commands::Clobber::Force
    } else {
        commands::Clobber::Error
    };
    match kind {
        ActionKind::Learn { .. } | ActionKind::LearnMany { .. } => {
            // `yes = true`: the TUI confirms in its own UI before dispatching;
            // never block on the CLI's stdin [y/N]
            // prompt from inside raw mode. `Clobber::Error` surfaces a clobber as
            // an error in the UI rather than reading a terminal prompt; the
            // TUI-80 retry passes `Force`.
            // spec: TUI-20
            let flow = commands::InstallFlow {
                yes: true,
                clobber,
                accept: crate::hook::Accept::default(),
            };
            with_selection(&kind, |items| {
                commands::learn_selected(paths, items, false, flow)
            })?;
            // spec: TUI-78 PROF-20 -- installing one item from the browser
            // names it, like `learn <exact ref>`, so it is marked explicit and
            // survives disabling its profiles. A bulk install names none.
            if let ActionKind::Learn { item_key, source } = kind {
                let item = commands::LearnTarget {
                    source,
                    key: item_key,
                };
                commands::mark_item_explicit(paths, &item)?;
            }
        }
        // The TUI confirms destructive actions in its own UI (TUI-24), so none of
        // these reads a CLI prompt.
        // spec: TUI-20
        ActionKind::Forget { item_key } => {
            commands::forget_item(paths, &item_key, crate::hook::Accept::default())?
        }
        // spec: TUI-26
        ActionKind::ForgetSource { source } => {
            commands::forget_source_items(paths, &source, crate::hook::Accept::default())?
        }
        // spec: UNM-6
        ActionKind::ForgetUnmanaged { item_key } => {
            commands::forget_unmanaged_item(paths, &item_key)?
        }
        // spec: TUI-21 TUI-30 TUI-77 -- the same end-to-end verb `mind meld`
        // runs, with the flags typed into the meld input (`--pin`,
        // `--profile`, `--kind`, ...). `yes: false`: a meld always runs with
        // the TUI suspended (TUI-44), so its install offer, the PROF-13
        // profile picker, and the hook prompts read the real terminal.
        ActionKind::Meld { args } => {
            // spec: TUI-77 POL-79
            if args.accept.accept() != crate::hook::Accept::default() {
                commands::refuse_accept_hooks(paths)?;
            }
            commands::meld_verb(paths, *args, false, false)?
        }
        // spec: TUI-78 PROF-17 -- `learn <source> --profile <name>`. Runs like
        // the browser's other installs (TUI-20): `yes` because the confirm
        // modal, which lists what installs, was the confirmation, and
        // `Clobber::Error` so a conflict is an inline error, not a prompt.
        ActionKind::EnableProfile { source, profile } => {
            learn_profiles(paths, &source, vec![profile], clobber)?
        }
        // spec: TUI-79 PROF-17 -- the same verb over every enabled profile:
        // `learn` installs the members that are not installed.
        ActionKind::InstallProfiles { source, profiles } => {
            learn_profiles(paths, &source, profiles, clobber)?
        }
        // spec: TUI-80 -- the install the user confirmed again with --force.
        ActionKind::Forced(inner) => dispatch(paths, *inner, upgrade_keys, true)?,
        // spec: TUI-78 PROF-25 -- `forget <source> --profile <name>`, `yes`
        // for the same reason: the confirm modal listed what is forgotten.
        ActionKind::DisableProfile { source, profile } => commands::forget_source_profile(
            paths,
            &source,
            &profile,
            true,
            crate::hook::Accept::default(),
        )?,
        // spec: TUI-21
        // The TUI's `forget` toggle maps to the inverted `--keep-items`; `yes =
        // true` so it never reads a CLI prompt from inside raw mode.
        ActionKind::Unmeld { name, forget } => commands::unmeld(
            paths,
            &name,
            !forget,
            true,
            crate::hook::Accept::default(),
            None,
        )?,
        // spec: TUI-22 -- no upgrade pass here, so the `yes` param
        // (LIFE-49/M1) is inert; passed `false` to match the plain `mind sync`
        // (no --upgrade) this action mirrors.
        ActionKind::Sync => commands::sync(paths, None, false, crate::hook::Accept::default())?,
        // spec: TUI-72 TUI-73 - `yes: true` so it applies without prompting on
        // stdin. Use the NO-SYNC, KEY-SCOPED upgrade: the confirm modal's
        // pending list was computed from an authoritative (memo-bypassing)
        // recompute at `u` keypress time, and `upgrade_keys` is exactly the set
        // it listed and the user consented to (stashed onto the pending action
        // by `app.rs`'s `initiate_upgrade`). Scoping the apply to that exact set
        // -- rather than letting a bare `item_ref: None` upgrade independently
        // re-derive "everything found stale right now" -- is what makes the
        // applied set equal the confirmed set BY CONSTRUCTION. Never syncs: a
        // sync-first apply could pull new upstream commits between confirm and
        // apply and act on an item the modal never named; the TUI offers `s`
        // (Sync) separately and re-polls ~1s, so refreshing drift is not this
        // call's job. An upgrade without `keys` would also install, prune, and
        // rename what no confirm named (TUI-76).
        ActionKind::Upgrade => commands::upgrade(
            paths,
            commands::UpgradeOpts {
                no_sync: true,
                keys: Some(upgrade_keys),
                ..commands::UpgradeOpts::new(true, crate::hook::Accept::default())
            },
        )?,
        // spec: TUI-23 CLI-112
        ActionKind::LobeAdd { path } => commands::lobe_add(paths, &path)?,
        // spec: TUI-23 CLI-113
        ActionKind::LobeRemove { path } => {
            commands::lobe_remove(paths, &path, commands::LobeLinks::Leave)?
        }
        // SetNamespace is intercepted by activate_dialog and opens the namespace-
        // input overlay; it never reaches the executor (TUI-53).
        // spec: TUI-53
        ActionKind::SetNamespace { .. } => {
            // Unreachable: activate_dialog short-circuits SetNamespace before
            // setting a pending_action, so this arm can never be dispatched.
        }
    }
    Ok(())
}

/// Run `f` on the items an install names, by exact identity. `None` for any
/// other action.
// spec: TUI-20 DEP-41
pub fn with_selection<R>(
    kind: &ActionKind,
    f: impl FnOnce(commands::Selection<'_>) -> Result<R>,
) -> Result<Option<R>> {
    match kind {
        ActionKind::Learn { item_key, source } => {
            let item = commands::LearnTarget {
                source: source.clone(),
                key: item_key.clone(),
            };
            f(commands::Selection::Exact(&item)).map(Some)
        }
        ActionKind::LearnMany { targets } => f(commands::Selection::ExactMany(targets)).map(Some),
        _ => Ok(None),
    }
}

/// `learn <source> --profile <each of profiles>` (PROF-17) for the browser:
/// `yes`, since the confirm modal listed what installs (TUI-78, TUI-79).
fn learn_profiles(
    paths: &Paths,
    source: &str,
    profiles: Vec<String>,
    clobber: commands::Clobber,
) -> Result<()> {
    let selection = crate::profile::Selection {
        include_default: false,
        named: profiles,
        all: false,
    };
    commands::learn_source_profiles(
        paths,
        source,
        &selection,
        false,
        commands::InstallFlow {
            yes: true,
            clobber,
            accept: crate::hook::Accept::default(),
        },
    )
}

/// Reduce the captured verb output to a one-line status-bar summary: the last
/// non-empty line, ANSI-stripped. The captured text is whatever the verb's own
/// `println!`s wrote (colored when the CLI's own color detection says so, and
/// carrying whatever a source's content contributed, e.g. a name/description
/// echoed back in the summary), so it can contain raw SGR escapes; the TUI's
/// status bar renders it as plain text, not through a terminal that
/// interprets ANSI, so leftover escapes would show as literal garbage
/// characters instead of color.
// spec: TUI-60
fn summary_line(captured: &str) -> String {
    let line = captured
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or_default();
    crate::sanitize::strip_ansi(line)
}

/// Open the stdout-capture file at `path` (TUI-61): `create_new` refuses to
/// open through ANY pre-existing path -- a plain pre-created file or a symlink
/// a local attacker planted there -- unlike the old `create(true).truncate(true)`
/// pattern, which would silently follow a symlink and truncate whatever it
/// pointed at. Mode 0600: owner read/write only, so the captured verb output
/// (which can include filesystem paths and item names) is never group- or
/// world-readable while the fd is briefly open. Split out from
/// `with_captured_stdout` so the open call is directly unit-testable
/// (mirroring the STO-61 `write_curl_auth_config` test) without needing to
/// intercept the stdout-redirect machinery around it.
// spec: TUI-61
fn open_capture_file(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt as _;
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

/// Create the stdout-capture file: an exclusively-created, mode-0600 file
/// inside a fresh, exclusively-created, mode-0700 temp directory
/// (`mktemp_dir_prefixed`, the same scheme `evolve` uses for its
/// download/auth-config temp files, STO-45/STO-61). Returns `None` if
/// creation fails for any reason; the caller then runs the action without
/// capturing rather than erroring out over it (capture is a display nicety,
/// not something worth failing a verb over).
// spec: TUI-61
fn create_capture_file() -> Option<std::fs::File> {
    let dir = crate::commands::evolve::mktemp_dir_prefixed("mind-tui-capture").ok()?;
    let path = dir.join("capture");
    let file = open_capture_file(&path).ok();
    if file.is_some() {
        let _ = std::fs::remove_file(&path); // unlink now; the open fd keeps it alive
    }
    let _ = std::fs::remove_dir(&dir); // best-effort; the fd keeps the file's data alive
    file
}

/// Run `f` with the process stdout AND stderr redirected to the same capture
/// buffer, returning its result and whatever the two streams wrote (TUI-24).
///
/// Both streams are captured, not just stdout: `action_needs_suspension`
/// suspends the TUI only for Meld/Unmeld (TUI-44), so Learn/Upgrade/Forget --
/// which can run a tool `build:` hook or a per-item install/uninstall hook
/// (HOOK-71/81/82) -- execute here, in raw mode, on the alternate screen. A
/// hook's stdout and stderr are both inherited (HOOK-30), so leaving stderr
/// unredirected would let a hook write straight through mid-render: the
/// cell-diff redraw does not repair terminal damage it did not cause, and any
/// frame text this module still `println!`s would end up captured while the
/// hook's raw stderr bytes went straight to the screen, unframed and
/// unidentified. Routing both to the same file also preserves the interleaving
/// HOOK-30 describes for a CLI run of the same hook, rather than splitting them
/// into two disjoint blocks.
///
/// The dup2 mutates the process-global stdout/stderr fds, so the whole
/// sequence is serialized and the original fds are always restored, even if
/// `f` panics.
fn with_captured_stdout<R>(f: impl FnOnce() -> R) -> (R, String) {
    use std::io::{Read, Seek, Write};
    use std::os::unix::io::AsRawFd;

    /// Restore the saved stdout/stderr fds on drop, so a panic in the action
    /// cannot leave the terminal redirected.
    struct FdRestore(libc::c_int, libc::c_int);
    impl Drop for FdRestore {
        fn drop(&mut self) {
            let _ = std::io::stdout().flush();
            let _ = std::io::stderr().flush();
            REAL_FDS
                .iter()
                .for_each(|fd| fd.store(-1, Ordering::SeqCst));
            unsafe {
                libc::dup2(self.0, libc::STDOUT_FILENO);
                libc::close(self.0);
                libc::dup2(self.1, libc::STDERR_FILENO);
                libc::close(self.1);
            }
        }
    }

    // Serialize: the redirect below is a process-global side effect.
    let _serialize = CAPTURE_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    // spec: TUI-61 -- see `create_capture_file`/`open_capture_file`: an
    // exclusive-create in a fresh 0700 temp dir, never a predictable path
    // opened with plain create+truncate.
    let Some(mut file) = create_capture_file() else {
        return (f(), String::new()); // capture unavailable: run as-is
    };

    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
    // spec: HOOK-32 -- F_DUPFD_CLOEXEC, not a plain `dup`: a hook spawned from
    // inside `f` must not inherit these saved real fds (mirrors main.rs's
    // `move_stdout_aside`, which the same finding applies to).
    let saved_out = unsafe { libc::fcntl(libc::STDOUT_FILENO, libc::F_DUPFD_CLOEXEC, 0) };
    if saved_out < 0 {
        return (f(), String::new());
    }
    let saved_err = unsafe { libc::fcntl(libc::STDERR_FILENO, libc::F_DUPFD_CLOEXEC, 0) };
    if saved_err < 0 {
        unsafe { libc::close(saved_out) };
        return (f(), String::new());
    }
    let result = {
        unsafe {
            libc::dup2(file.as_raw_fd(), libc::STDOUT_FILENO);
            libc::dup2(file.as_raw_fd(), libc::STDERR_FILENO);
        }
        let _restore = FdRestore(saved_out, saved_err); // restores on drop (incl. panic)
        REAL_FDS[0].store(saved_out, Ordering::SeqCst);
        REAL_FDS[1].store(saved_err, Ordering::SeqCst);
        f()
    };

    // Lossy: a hook may print bytes that are not UTF-8, and `read_to_string`
    // would then return nothing at all, losing the summary line.
    let mut buf = Vec::new();
    let _ = file.rewind();
    let _ = file.read_to_end(&mut buf);
    (result, String::from_utf8_lossy(&buf).into_owned())
}

#[cfg(test)]
mod tests;
