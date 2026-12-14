//! Interactive TUI for `mind probe`.
//!
//! Launched by `mind probe` when stdout is a TTY and no opt-out flag is given.
//! Falls back to the plain catalog listing for `--no-tui`, `--json`, or
//! non-TTY stdout (TUI-2). The TUI manages its own per-operation locks (TUI-25)
//! and never holds an outer lock while idle.
//!
//! Module decomposition:
//! - `app`     - pure App state model; no I/O
//! - `tree`    - build & flatten the Installed/Available tree
//! - `data`    - load/poll under shared lock
//! - `poll`    - the background thread that runs the refresh poll
//! - `render`  - ratatui draw functions
//! - `event`   - crossterm input -> Intent mapping
//! - `action`  - execute a confirmed Intent under exclusive lock
//! - `preview` - shallow-clone preview + suggested-registry union
//! - `term`    - enter/leave alt-screen + raw mode; RAII restore + panic hook

pub mod app;
pub mod data;
pub mod event;
pub mod poll;
pub mod preview;
pub mod term;
pub mod tree;

// render and action are pub(crate) helpers
mod action;
mod render;

use crate::error::Result;
use crate::kind::ItemKind;
use crate::paths::Paths;

/// Entry point: run the interactive TUI with optional seed state. Returns when
/// the user quits; the terminal is restored before returning.
///
/// `seed_query`, `seed_kind`, `seed_source` come from the CLI args and seed
/// the initial search/filter state (TUI-2). TUI-1 (interactive launch needs a
/// real TTY) is allowlisted; this function is only reachable when a TTY is
/// present (see `probe_launches_tui` in main.rs).
// spec: TUI-2
pub fn run(
    paths: &Paths,
    seed_query: Option<&str>,
    seed_kind: Option<ItemKind>,
    seed_source: Option<&str>,
) -> Result<()> {
    // Install terminal restore + panic hook before entering raw mode so a
    // crash or early return always leaves the terminal usable (TUI-40).
    // spec: POL-64 -- read the policy before taking the terminal, so a
    // permission warning prints on the normal screen; it is muted while the
    // TUI runs and printed once per process.
    let _ = paths.settings().policy();
    let _guard = term::TermGuard::enter()?;
    // spec: DSC-102 -- the scan and the registry load run again on every poll
    // tick, so their degraded-state warnings would be written into the
    // alternate screen once a second for as long as the condition holds.
    let _quiet = ScanQuiet::enter();

    // Build initial App state seeded with any CLI args.
    // spec: TUI-2
    let mut app = app::App::new(
        seed_query.unwrap_or("").to_string(),
        seed_kind,
        seed_source.map(|s| s.to_string()),
    );

    // Load initial data under a shared lock.
    let snapshot = data::load(paths)?;
    app.apply_snapshot(snapshot);

    // Main event loop.
    event_loop(paths, &mut app)?;

    Ok(())
}

/// Mutes the catalog scan's degraded-state warnings for as long as the TUI owns
/// the terminal, restoring them on drop (including on a panic unwind, so the
/// next CLI verb in the same process is not left silenced).
///
/// spec: DSC-102
struct ScanQuiet;

impl ScanQuiet {
    fn enter() -> Self {
        crate::render::set_scan_quiet(true);
        Self
    }
}

impl Drop for ScanQuiet {
    fn drop(&mut self) {
        crate::render::set_scan_quiet(false);
    }
}

fn event_loop(paths: &Paths, app: &mut app::App) -> Result<()> {
    // Input is read here; the refresh poll runs on its own thread (TUI-86) and
    // its snapshots are picked up between input waits.
    use crossterm::event::{self, Event as CEvent};
    use std::time::{Duration, Instant};

    // spec: TUI-15 TUI-86
    let poller = poll::Poller::start(paths, Duration::from_millis(1000));
    // How long one input wait may block, which bounds how late a polled
    // snapshot is shown.
    let input_wait = Duration::from_millis(100);
    // Redraw at least this often even when nothing happened.
    let idle_redraw = Duration::from_millis(1000);
    let mut last_draw = Instant::now();
    let mut dirty = true;

    loop {
        if dirty || last_draw.elapsed() >= idle_redraw {
            render::draw(app)?;
            last_draw = Instant::now();
            dirty = false;
        }
        if app.should_quit() {
            break;
        }

        if event::poll(input_wait).unwrap_or(false)
            && let Ok(evt) = event::read()
        {
            dirty = true;
            match evt {
                CEvent::Key(k) => {
                    handle_key(paths, app, k);
                }
                CEvent::Resize(w, h) => {
                    app.set_size(w, h);
                }
                _ => {}
            }
        }

        // A key may have applied an action's snapshot; polls begun before it
        // carry the old epoch and are dropped.
        poller.set_epoch(app.snapshot_epoch);
        // spec: TUI-87 -- the next load reads these sources fresh.
        poller.set_on_screen(app.sources_on_screen());
        // TUI-15: skip a refresh while an action is mid-flight.
        if let Some(snapshot) = poller.latest(app.snapshot_epoch)
            && !app.is_mutating()
        {
            app.apply_snapshot_if_changed(snapshot);
            dirty = true;
        }
        if let Some(error) = poller.latest_error() {
            app.set_error(format!("Refresh failed: {error}"));
            dirty = true;
        }
    }

    Ok(())
}

/// Handle a single key event, routing to lobe-input, spec-input, or normal
/// mode as needed.
// spec: TUI-30 TUI-23
fn handle_key(paths: &Paths, app: &mut app::App, k: crossterm::event::KeyEvent) {
    use crossterm::event::{KeyCode, KeyModifiers};

    // --- Force exit (TUI-43): Ctrl-C is intercepted before any mode routing, so
    // it works even while typing in the search/spec/lobe input boxes (where a
    // bare `Char('c')` would otherwise be entered as text). One Ctrl-C arms; a
    // second consecutive Ctrl-C force-exits. Any other key disarms.
    if k.code == KeyCode::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL) {
        if app.ctrl_c_armed {
            app.quit = true;
        } else {
            app.ctrl_c_armed = true;
            app.set_status("Press Ctrl-C again to force exit.".to_string());
        }
        return;
    }
    app.ctrl_c_armed = false;

    // --- Help overlay (TUI-64): any key closes it; nothing else routes while
    // it is open, so the overlay does not leak keystrokes into search/actions.
    // spec: TUI-64
    if app.help_visible {
        app.help_visible = false;
        return;
    }

    // Each modal input mode owns the keyboard while it is open.
    if app.namespace_input_active {
        handle_namespace_input_key(paths, app, k);
    } else if app.lobe_input_active {
        handle_lobe_input_key(app, k);
    } else if app.lobes_modal_visible {
        handle_lobes_modal_key(app, k);
    } else if app.spec_input_active {
        handle_spec_input_key(paths, app, k);
    } else if app.search_focused {
        handle_search_key(app, k);
    } else if app.dialog.is_some() {
        handle_dialog_key(paths, app, k);
    } else {
        handle_normal_key(paths, app, k);
    }
}

/// Normal mode: the confirm modal (when open) or the key's intent.
fn handle_normal_key(paths: &Paths, app: &mut app::App, k: crossterm::event::KeyEvent) {
    let Some(intent) = key_intent(app, k) else {
        return;
    };
    match intent {
        crate::tui::event::Intent::Quit => {
            app.quit = true;
        }
        crate::tui::event::Intent::ConfirmAction => run_confirmed_action(paths, app),
        other => {
            app.apply_intent(other);
            // After intent: check if a preview was requested (TUI-31 suggestion expand).
            // spec: TUI-31
            if let Some(spec) = app.pending_preview_spec.take() {
                run_preview(paths, app, spec);
            }
            // After intent: if a Learn was initiated, compute its dependency tree
            // (I/O: reads files + manifest) and stash it onto the pending action so
            // the confirm modal shows what the closure will pull in (DEP-40).
            // spec: DEP-40
            if let Some(item_ref) = app.pending_learn_ref.take() {
                run_learn_preview(paths, app, &item_ref);
            }
        }
    }
}

/// Namespace-input mode (TUI-53): the user is typing a namespace prefix, opened
/// via "Set namespace" in the source details dialog when no items are installed.
/// Every key is consumed here so none route through normal intent dispatch.
// spec: TUI-53
fn handle_namespace_input_key(paths: &Paths, app: &mut app::App, k: crossterm::event::KeyEvent) {
    use crossterm::event::KeyCode;

    match k.code {
        KeyCode::Enter => {
            let source = app.namespace_input_source.take().unwrap_or_default();
            let text = app.namespace_input_text.trim().to_string();
            app.namespace_input_active = false;
            app.namespace_input_text.clear();
            // Empty input means "no prefix" (clear consumer alias, NS-30).
            let new_alias = if text.is_empty() { None } else { Some(text) };
            run_set_namespace(paths, app, source, new_alias);
        }
        KeyCode::Esc => {
            app.apply_intent(crate::tui::event::Intent::CancelAction);
        }
        KeyCode::Backspace => {
            app.apply_intent(crate::tui::event::Intent::NamespaceInputBackspace);
        }
        KeyCode::Char(c) => {
            app.apply_intent(crate::tui::event::Intent::NamespaceInputChar(c));
        }
        _ => {}
    }
}

/// Lobe-path input mode (TUI-23): the user is typing a new lobe path.
fn handle_lobe_input_key(app: &mut app::App, k: crossterm::event::KeyEvent) {
    use crossterm::event::KeyCode;

    match k.code {
        KeyCode::Enter => {
            // Submit the lobe-path input; this wires a LobeAdd pending action.
            // spec: TUI-23 CLI-112
            app.submit_lobe_add();
        }
        KeyCode::Esc => {
            app.apply_intent(crate::tui::event::Intent::CancelAction);
        }
        KeyCode::Backspace => {
            app.apply_intent(crate::tui::event::Intent::LobeInputBackspace);
        }
        KeyCode::Char(c) => {
            app.apply_intent(crate::tui::event::Intent::LobeInputChar(c));
        }
        _ => {}
    }
}

/// Lobes modal (TUI-23): navigate the lobes list, initiate add/remove.
fn handle_lobes_modal_key(app: &mut app::App, k: crossterm::event::KeyEvent) {
    use crossterm::event::KeyCode;

    match k.code {
        KeyCode::Esc | KeyCode::Char('q') => {
            app.apply_intent(crate::tui::event::Intent::CancelAction);
        }
        KeyCode::Up | KeyCode::Char('k') => {
            app.apply_intent(crate::tui::event::Intent::LobeSelectUp);
        }
        KeyCode::Down | KeyCode::Char('j') => {
            app.apply_intent(crate::tui::event::Intent::LobeSelectDown);
        }
        // 'a' adds a lobe (opens path-input box).
        KeyCode::Char('a') => {
            app.apply_intent(crate::tui::event::Intent::ActionLobeAdd);
        }
        // 'D' removes the selected lobe (shows confirm modal).
        KeyCode::Char('D') => {
            app.apply_intent(crate::tui::event::Intent::ActionLobeRemove);
        }
        _ => {}
    }
}

/// Spec-input box: while it is open, all keys go to it (TUI-30).
fn handle_spec_input_key(paths: &Paths, app: &mut app::App, k: crossterm::event::KeyEvent) {
    use crossterm::event::KeyCode;

    // When the spec-input box is open, all keys go to it (TUI-30).
    match k.code {
        KeyCode::Enter => {
            let line = app.spec_input_text.trim().to_string();
            if line.is_empty() {
                // Empty input: cancel.
                app.spec_input_active = false;
                app.status = None;
                return;
            }
            // spec: TUI-77 -- parse the spec and its flags exactly as
            // `mind meld` would. A bad line keeps the input open with its
            // text, so the user fixes the flag rather than retyping.
            match app::parse_meld_line(&line) {
                Err(msg) => app.set_error(msg),
                Ok(args) => {
                    app.spec_input_active = false;
                    app.spec_input_text.clear();
                    // Submit: the user named the source, so meld it directly
                    // with the same interactive flow as the CLI (suspend the
                    // TUI). This also lets an auth-required (SSH) remote
                    // prompt for a key on the normal terminal instead of
                    // hanging the UI (TUI-30, TUI-45).
                    run_interactive_meld(paths, app, args);
                }
            }
        }
        KeyCode::Esc => {
            app.apply_intent(crate::tui::event::Intent::CancelAction);
        }
        KeyCode::Backspace => {
            app.apply_intent(crate::tui::event::Intent::SpecInputBackspace);
        }
        KeyCode::Char(c) => {
            app.apply_intent(crate::tui::event::Intent::SpecInputChar(c));
        }
        _ => {}
    }
}

/// Search-focused mode (TUI-14): the search box owns the keyboard. Once `/`
/// focuses search, every printable key extends the query rather than routing
/// through `key_to_intent` (which would treat i/d/s/e/m/q as actions or quit).
// spec: TUI-14
fn handle_search_key(app: &mut app::App, k: crossterm::event::KeyEvent) {
    use crossterm::event::KeyCode;

    match k.code {
        KeyCode::Enter | KeyCode::Tab => {
            // Submit: close/unfocus search but keep the filter in effect.
            app.apply_intent(crate::tui::event::Intent::SearchSubmit);
        }
        KeyCode::Esc => {
            // Esc clears the query and unfocuses search.
            app.apply_intent(crate::tui::event::Intent::SearchClear);
        }
        KeyCode::Backspace => {
            app.apply_intent(crate::tui::event::Intent::SearchBackspace);
        }
        KeyCode::Char(c) => {
            app.apply_intent(crate::tui::event::Intent::SearchChar(c));
        }
        _ => {}
    }
}

/// Details dialog (TUI-26): navigate the action list, run or dismiss. The dialog
/// owns the keyboard while open, ahead of the confirm modal (which it opens on
/// activation). Esc/q/n dismiss; Up/Down move; Enter/y run.
// spec: TUI-26
fn handle_dialog_key(paths: &Paths, app: &mut app::App, k: crossterm::event::KeyEvent) {
    use crossterm::event::KeyCode;

    match k.code {
        KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('n') => app.close_dialog(),
        KeyCode::Up | KeyCode::Char('k') => app.dialog_up(),
        KeyCode::Down | KeyCode::Char('j') => app.dialog_down(),
        KeyCode::Enter | KeyCode::Char('y') => {
            app.activate_dialog();
            // An Install action arms a dependency-closure preview (DEP-40),
            // computed here (I/O) before the confirm modal is drawn, exactly
            // as the direct `i` action does in normal mode.
            if let Some(item_ref) = app.pending_learn_ref.take() {
                run_learn_preview(paths, app, &item_ref);
            }
            // A profile change lists what it installs or forgets (TUI-78).
            if let Some(req) = app.pending_profile_preview.take() {
                run_profile_preview(paths, app, &req);
            }
        }
        _ => {}
    }
}

/// The intent a key means in normal mode. While the confirm modal is open it owns
/// the keyboard (TUI-81): y confirms, f confirms an install with --force
/// (TUI-82), n or Esc cancels, and every other key is ignored (`None`), so Enter
/// cannot reopen a dialog over it and a tree action cannot act behind it. Esc
/// must cancel here rather than wipe the search filter (`key_to_intent` maps Esc
/// -> SearchClear unconditionally).
// spec: TUI-24 TUI-81 TUI-82
fn key_intent(
    app: &mut app::App,
    k: crossterm::event::KeyEvent,
) -> Option<crate::tui::event::Intent> {
    use crossterm::event::KeyCode;

    if !app.modal_visible {
        return Some(crate::tui::event::key_to_intent(k));
    }
    match k.code {
        KeyCode::Esc | KeyCode::Char('n') => {
            app.apply_intent(crate::tui::event::Intent::CancelAction);
            return None;
        }
        KeyCode::Char('y') if k.modifiers.is_empty() => {}
        KeyCode::Char('f') if k.modifiers.is_empty() && app.force_pending_action() => {}
        _ => return None,
    }
    Some(crate::tui::event::Intent::ConfirmAction)
}

/// Confirm the pending action (or the selection when none is pending): run it
/// under the exclusive lock, suspending the TUI when the verb may prompt.
// spec: TUI-30 TUI-24 TUI-25 TUI-44
fn run_confirmed_action(paths: &Paths, app: &mut app::App) {
    if let Some(pending) = app.take_pending_action() {
        // Kept for a TUI-80 retry if the install stops on a conflict.
        let kind = pending.kind.clone();
        // Execute the action under the exclusive lock (TUI-25).
        // For Meld actions: the preview temp clone is discarded after the
        // action regardless of outcome (TUI-30):
        //   - On success, meld re-clones into the registry path; temp is redundant.
        //   - On failure, temp is cleaned up by dropping active_preview (no orphan).
        // spec: TUI-30 TUI-24 TUI-25 TUI-44
        let result = if action_needs_suspension(&pending.kind) {
            // Meld and unmeld may prompt interactively (hook HOOK-20,
            // install confirm CLI-23, uninstall hook HOOK-54). Suspend the
            // TUI and run on the normal terminal so its flow is identical to
            // the CLI, then let the user read the output before the browser
            // redraws over it (TUI-44).
            term::with_suspended(|| {
                let r = action::execute_interactive(paths, pending);
                pause_for_return();
                r
            })
        } else {
            // spec: TUI-44 -- a captured verb that reached a prompt (a
            // hook, or the plan that lists them, HOOK-180) refused it
            // before acting; rerun it on the normal terminal.
            execute_or_rerun(
                pending,
                |p| action::execute(paths, p),
                |p| {
                    term::with_suspended(|| {
                        let r = action::execute_interactive(paths, p);
                        pause_for_return();
                        r
                    })
                },
            )
        };
        // Drop active_preview unconditionally: on success meld owns its clone,
        // on failure clean up the temp dir (SourcePreview::drop removes it).
        app.active_preview = None;
        match result {
            Ok((snapshot, msg)) => {
                app.apply_snapshot(snapshot);
                // Show the verb's own summary line (captured, never printed
                // to the alt-screen); fall back to a generic note.
                app.set_status(if msg.is_empty() {
                    "Done.".to_string()
                } else {
                    msg
                });
            }
            // spec: TUI-80 -- a link conflict offers a --force retry.
            Err(e) => app.offer_force_retry(kind, &e),
        }
    } else {
        app.confirm_selected();
    }
}

/// Run `pending` captured; when it failed because it reached a prompt it could
/// not show (`prompt::refused`), run the same action again with `interactive`
/// (TUI-44). Any other result, success or error, stands.
fn execute_or_rerun<R>(
    pending: app::PendingAction,
    captured: impl FnOnce(app::PendingAction) -> crate::error::Result<R>,
    interactive: impl FnOnce(app::PendingAction) -> crate::error::Result<R>,
) -> crate::error::Result<R> {
    match captured(pending.clone()) {
        Err(_) if crate::prompt::refused() => interactive(pending),
        other => other,
    }
}

/// Return true if this action kind requires the TUI to suspend (leave raw mode
/// and the alt-screen) before executing, because the verb may prompt
/// interactively on stdin/stdout.
///
/// Currently: Meld (install-hook disclosure HOOK-20, install confirm CLI-23,
/// SSH passphrase TUI-45) and Unmeld (uninstall-hook prompt HOOK-54). All other
/// actions run with stdout captured while the TUI holds the terminal (TUI-24),
/// and are rerun suspended only when they reach a prompt (`prompt::refused`).
// spec: TUI-44
pub(crate) fn action_needs_suspension(kind: &crate::tui::app::ActionKind) -> bool {
    use crate::tui::app::ActionKind;
    matches!(kind, ActionKind::Meld { .. } | ActionKind::Unmeld { .. })
}

/// Persist a namespace alias change for a source (TUI-53, NS-30).
///
/// Calls `commands::set_source_namespace` under the I/O layer (which holds the
/// lock for the write). On success refreshes the snapshot so the dialog's
/// namespace field reflects the change immediately. On failure surfaces the
/// error inline (TUI-24): a `NamespaceLocked` error means items are installed.
// spec: TUI-53 NS-30
fn run_set_namespace(paths: &Paths, app: &mut app::App, source: String, new_alias: Option<String>) {
    let result = (|| {
        let mut lock = crate::lock::open(paths)?;
        let _guard = lock.write()?;
        crate::transaction::recover(paths)?;
        let tx = crate::transaction::begin(paths);
        let result = crate::commands::set_source_namespace(paths, &source, new_alias);
        tx.settle(&result)?;
        result
    })();
    match result {
        Ok(()) => {
            app.set_status("Namespace updated.".to_string());
            // Reload so the tree + dialog show the updated effective prefix.
            if let Some(snapshot) = data::try_poll(paths) {
                app.apply_snapshot(snapshot);
            }
        }
        Err(e) => {
            app.set_error(format!("{e}"));
        }
    }
}

/// Compute a profile change's preview (TUI-78) under a shared lock (TUI-25)
/// and append it to the pending action's confirm description.
// spec: TUI-78 TUI-25
fn run_profile_preview(paths: &Paths, app: &mut app::App, req: &app::ProfilePreviewRequest) {
    let preview = crate::lock::open(paths).and_then(|lock| {
        let _guard = lock.read()?;
        crate::transaction::refuse_pending(paths)?;
        match (req.enable, req.profiles.as_slice()) {
            (true, profiles) => {
                crate::commands::profiles_install_preview(paths, &req.source, profiles)
            }
            (false, [profile]) => {
                crate::commands::profile_change_preview(paths, &req.source, profile, false)
            }
            (false, _) => Ok(crate::commands::ProfileChangePreview::default()),
        }
    });
    app.apply_profile_preview(preview);
}

/// After an interactive verb runs with the TUI suspended (TUI-44), hold the
/// normal terminal so the user can read the verb's output before the browser
/// redraws over it. A bare Enter (or EOF) returns. Best-effort: any I/O error
/// just returns immediately.
fn pause_for_return() {
    use std::io::Write;
    print!("\n[press Enter to return to the browser] ");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    let _ = std::io::stdin().read_line(&mut line);
}

/// Meld a hand-entered repo spec with the full interactive CLI flow: suspend the
/// TUI (TUI-44) so the clone, the install-hook prompt, and the install
/// confirmation all run on the normal terminal -- and so an auth-required (SSH)
/// remote can prompt for a passphrase or host-key instead of hanging the UI
/// (TUI-45). On success the snapshot is reloaded; an error is surfaced inline.
// spec: TUI-30 TUI-44 TUI-45 TUI-77
fn run_interactive_meld(paths: &Paths, app: &mut app::App, args: crate::cli::MeldArgs) {
    let action = app::PendingAction::new(
        app::ActionKind::Meld {
            args: Box::new(args),
        },
        String::new(),
    );
    let result = term::with_suspended(|| {
        let r = action::execute_interactive(paths, action);
        pause_for_return();
        r
    });
    // Any preview clone is now redundant (a real meld owns its clone) or unwanted.
    app.active_preview = None;
    match result {
        Ok((snapshot, msg)) => {
            app.apply_snapshot(snapshot);
            app.set_status(if msg.is_empty() {
                "Done.".to_string()
            } else {
                msg
            });
        }
        // spec: TUI-84
        Err(e) => {
            app.set_error(app::action_error_text(&e));
        }
    }
}

/// Run `preview::preview()` for the given spec and update App state with the result.
///
/// On success: stores the SourcePreview in `app.active_preview` and opens the
/// Meld confirm modal (TUI-30).
/// On error: surfaces the error inline (TUI-24); any partial clone is cleaned
/// up by preview() itself before returning Err.
// spec: TUI-30
fn run_preview(paths: &Paths, app: &mut app::App, spec: String) {
    match preview::preview(paths, &spec) {
        Ok(prev) => {
            let name = prev.name.clone();
            let items_count = prev.items.len();
            app.active_preview = Some(prev);
            app.apply_intent(crate::tui::event::Intent::PreviewReady {
                spec,
                name: format!("{name} ({items_count} items)"),
            });
        }
        Err(e) => {
            app.apply_intent(crate::tui::event::Intent::PreviewError {
                message: format!("{e}"),
            });
        }
    }
}

/// Compute the dependency tree for a Learn selection and stash it onto the
/// pending action so the confirm modal can render it (DEP-40). The actual file
/// and manifest reads live here in the I/O layer, not in the pure App model.
///
/// The tree is only attached when the closure adds dependencies beyond the
/// explicit selection; when it adds nothing, the confirm stays as before (just
/// the description). A `learn_preview` error is surfaced inline (TUI-24) and the
/// pending action is cleared so we never confirm an install we could not plan.
// spec: DEP-40
fn run_learn_preview(paths: &Paths, app: &mut app::App, item_ref: &str) {
    match crate::commands::learn_preview(paths, item_ref) {
        Ok(plan) => {
            if plan.adds_dependencies {
                // spec: TUI-60 - the tree renders catalog item names (source-
                // controlled) so it is sanitized at this I/O boundary before
                // it reaches the pure App model / confirm modal.
                app.set_learn_dep_tree(Some(crate::sanitize::strip_ansi(&plan.tree)));
            } else {
                app.set_learn_dep_tree(None);
            }
        }
        Err(e) => {
            app.pending_action = None;
            app.modal_visible = false;
            app.set_error(format!("{e}"));
        }
    }
}

#[cfg(test)]
mod tests;
