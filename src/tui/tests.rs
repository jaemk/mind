#![cfg(test)]

//! These tests drive REAL crossterm KeyEvents through `handle_key`, exercising
//! `key_to_intent` and the mode-routing the app.rs tests bypass (they call
//! `apply_intent` directly). That routing is exactly where the search-focus
//! and confirm-modal-Esc bugs lived.
use super::*;
use crate::kind::ItemKind;
use crate::tui::app::{ActionKind, App, PendingAction};
use crate::tui::data::{Snapshot, SnapshotAvailable, SnapshotInstalled};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

fn sync_action() -> PendingAction {
    PendingAction::new(ActionKind::Sync, String::new())
}

#[test]
fn a_captured_action_that_reached_a_prompt_reruns_on_the_terminal() {
    // spec: TUI-44 -- the captured run refuses at its prompt; the same
    // action then runs interactively, once.
    let mut reruns = 0;
    let r = execute_or_rerun(
        sync_action(),
        |_| {
            crate::prompt::set_captured(true);
            let refused = crate::prompt::guard("running a hook");
            crate::prompt::set_captured(false);
            refused.map(|()| "captured")
        },
        |p| {
            reruns += 1;
            assert!(matches!(p.kind, ActionKind::Sync), "the same action");
            Ok("interactive")
        },
    );
    assert_eq!(r.unwrap(), "interactive");
    assert_eq!(reruns, 1);
}

#[test]
fn a_captured_action_that_never_prompted_is_not_rerun() {
    // spec: TUI-44 -- success, and an ordinary error, stand as they are.
    crate::prompt::set_captured(true);
    crate::prompt::set_captured(false);
    let ok = execute_or_rerun(
        sync_action(),
        |_| Ok("captured"),
        |_| -> crate::error::Result<&str> { panic!("no rerun after success") },
    );
    assert_eq!(ok.unwrap(), "captured");
    let err = execute_or_rerun(
        sync_action(),
        |_| -> crate::error::Result<&str> {
            Err(crate::error::MindError::SourceNotFound {
                name: "x".into(),
                near: Vec::new(),
            })
        },
        |_| panic!("no rerun after an error that was not a refused prompt"),
    );
    assert!(
        matches!(err, Err(crate::error::MindError::SourceNotFound { ref name, .. }) if name == "x"),
        "the original error is returned without a rerun"
    );
}

/// A throwaway `Paths` pointing at a temp dir. The key paths under test
/// (search-focused input, confirm-modal cancel) route to `apply_intent` and
/// never touch disk, so this is only here to satisfy `handle_key`'s signature.
fn temp_paths() -> Paths {
    let base = std::env::temp_dir().join(format!("mind-tui-test-{}", std::process::id()));
    Paths::new(base.join("mind"), base.join("claude"))
}

/// `ScanQuiet` mutes the scan's degraded-state warnings while the TUI owns
/// the terminal, and restores them on drop, so a later CLI verb in the same
/// process (the TUI runs them) is not left silenced.
/// spec: DSC-102
#[test]
fn scan_quiet_guard_mutes_then_restores() {
    // The toggle is process-wide, so serialize the two tests that move it.
    static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _held = SERIAL.lock().unwrap_or_else(|e| e.into_inner());

    assert!(
        !crate::render::scan_quiet(),
        "the scan speaks by default, outside the TUI"
    );
    {
        let _quiet = ScanQuiet::enter();
        assert!(
            crate::render::scan_quiet(),
            "the poll tick's warnings must be muted while the TUI holds the terminal"
        );
    }
    assert!(
        !crate::render::scan_quiet(),
        "dropping the guard must give the warnings back"
    );
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn seeded_app() -> App {
    let mut app = App::new(String::new(), None, None);
    app.apply_snapshot(Snapshot {
        installed: vec![SnapshotInstalled {
            key: "skill:review".to_string(),
            display_key: "skill:review".to_string(),
            name: "review".to_string(),
            source: "local/agents".to_string(),
            kind: ItemKind::Skill,
            commit: "abc12345".to_string(),
            description: Some("Review skill".to_string()),
            deps: vec![],
            stale: false,
            path: None,
            recorded_hash: String::new(),
            ignore: vec![],
            profiles: vec![],
            explicit: false,
        }],
        available: vec![SnapshotAvailable {
            key: "agent:dev".to_string(),
            display_key: "agent:dev".to_string(),
            name: "dev".to_string(),
            source: "local/agents".to_string(),
            kind: ItemKind::Agent,
            description: Some("Dev agent".to_string()),
            path: std::path::PathBuf::from("/fake/path"),
            deps: vec![],
        }],
        unmanaged: vec![],
        source_names: vec!["local/agents".to_string()],
        source_errors: Default::default(),
        suggestions: vec![],
        lobes: vec![],
        policy_lobes: vec![],
        lobes_locked: false,
        source_namespaces: std::collections::HashMap::new(),
        source_origins: std::collections::HashMap::new(),
        source_homes: std::collections::HashMap::new(),
        source_profiles: std::collections::HashMap::new(),
        hook_results: Vec::new(),
    });
    app
}

#[test]
fn search_focused_routes_action_letter_to_query() {
    // spec: TUI-14 - with search focused, an action letter like 'd' (which
    // key_to_intent maps to ActionForget) must extend the query instead of
    // triggering a forget. This is the bug: handle_key had no search branch.
    let paths = temp_paths();
    let mut app = seeded_app();
    // Focus search via the real `/` key.
    handle_key(&paths, &mut app, key(KeyCode::Char('/')));
    assert!(app.search_focused, "'/' must focus the search box");

    handle_key(&paths, &mut app, key(KeyCode::Char('d')));
    assert_eq!(
        app.search, "d",
        "'d' must be appended to the query while search-focused"
    );
    assert!(
        app.pending_action.is_none(),
        "'d' must NOT initiate a forget while searching"
    );
    assert!(
        !app.modal_visible,
        "no confirm modal should open from typing in search"
    );
}

#[test]
fn search_focused_q_does_not_quit() {
    // spec: TUI-14 - 'q' (the quit key in normal mode) must type into the
    // query while search is focused, never quit the TUI mid-search.
    let paths = temp_paths();
    let mut app = seeded_app();
    handle_key(&paths, &mut app, key(KeyCode::Char('/')));
    handle_key(&paths, &mut app, key(KeyCode::Char('q')));
    assert!(
        !app.should_quit(),
        "'q' must not quit while search is focused"
    );
    assert_eq!(app.search, "q", "'q' must be typed into the query");
}

#[test]
fn question_mark_opens_help_and_any_key_closes_it() {
    // spec: TUI-64 - '?' in normal mode opens the keymap help overlay; while
    // open, handle_key intercepts every key to close it (rather than routing
    // to normal-mode actions), so e.g. 'd' does not sneak a forget through.
    let paths = temp_paths();
    let mut app = seeded_app();
    assert!(!app.help_visible, "help starts closed");

    handle_key(&paths, &mut app, key(KeyCode::Char('?')));
    assert!(app.help_visible, "'?' must open the help overlay");

    // Any key closes it -- here 'd', which normally maps to ActionForget.
    handle_key(&paths, &mut app, key(KeyCode::Char('d')));
    assert!(!app.help_visible, "any key must close the help overlay");
    assert!(
        app.pending_action.is_none(),
        "the key that closed help must not also fall through to an action"
    );
}

#[test]
fn confirm_modal_owns_the_keyboard() {
    // spec: TUI-81 TUI-82 - with the confirm up, Enter does not open a
    // dialog over it, tree actions do not act behind it, `f` on an action
    // that cannot be forced is ignored, and `n` cancels.
    let paths = temp_paths();
    let mut app = seeded_app();
    app.pending_action = Some(PendingAction::new(
        ActionKind::Sync,
        "Sync all?".to_string(),
    ));
    app.modal_visible = true;

    for code in [
        KeyCode::Enter,
        KeyCode::Char('i'),
        KeyCode::Char('d'),
        KeyCode::Char('f'),
        KeyCode::Down,
    ] {
        handle_key(&paths, &mut app, key(code));
        assert!(app.modal_visible, "{code:?} must leave the confirm up");
        assert!(app.dialog.is_none(), "{code:?} must not open a dialog");
        assert!(
            matches!(
                app.pending_action.as_ref().map(|p| &p.kind),
                Some(ActionKind::Sync)
            ),
            "{code:?} must leave the pending action as it was"
        );
    }

    handle_key(&paths, &mut app, key(KeyCode::Char('n')));
    assert!(!app.modal_visible, "n must cancel");
    assert!(app.pending_action.is_none());
}

#[test]
fn confirm_modal_esc_cancels_and_keeps_search_filter() {
    // spec: TUI-24 - with a confirm modal up, Esc must cancel the pending
    // action. It must NOT fall through to key_to_intent (which maps Esc to
    // SearchClear) and wipe the user's search filter as a side effect.
    let paths = temp_paths();
    let mut app = seeded_app();
    // Establish a search filter (not focused: a settled filter from /-then-Tab).
    app.search = "rev".to_string();
    // Stage a pending action + confirm modal.
    app.pending_action = Some(PendingAction::new(
        ActionKind::Sync,
        "Sync all?".to_string(),
    ));
    app.modal_visible = true;

    handle_key(&paths, &mut app, key(KeyCode::Esc));

    assert!(
        app.pending_action.is_none(),
        "Esc must cancel the pending action"
    );
    assert!(!app.modal_visible, "Esc must dismiss the confirm modal");
    assert_eq!(
        app.search, "rev",
        "Esc-to-cancel must leave the search filter intact"
    );
}

#[test]
fn double_ctrl_c_force_exits_from_input_mode() {
    // spec: TUI-43 - Ctrl-C must force-exit even from a text-input mode, where
    // a bare key is typed into the box. First Ctrl-C arms (no quit, not typed);
    // a second consecutive Ctrl-C exits.
    let paths = temp_paths();
    let mut app = seeded_app();
    app.spec_input_active = true; // typing a repo spec: keys go into the box
    let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);

    handle_key(&paths, &mut app, ctrl_c);
    assert!(!app.should_quit(), "one Ctrl-C must not exit");
    assert!(app.ctrl_c_armed, "one Ctrl-C arms the force-exit");
    assert_eq!(
        app.spec_input_text, "",
        "Ctrl-C must not be typed into the input box"
    );

    handle_key(&paths, &mut app, ctrl_c);
    assert!(
        app.should_quit(),
        "a second consecutive Ctrl-C must force exit"
    );
}

#[test]
fn a_text_field_takes_no_modified_key_as_text() {
    // spec: TUI-93 - Ctrl-u empties the field and leaves it open; every other
    // key with Ctrl or Alt is ignored.
    let ctrl = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
    let paths = temp_paths();
    type Field = (fn(&mut App), fn(&App) -> &str);
    let fields: [Field; 4] = [
        (|a| a.search_focused = true, |a| &a.search),
        (|a| a.spec_input_active = true, |a| &a.spec_input_text),
        (|a| a.lobe_input_active = true, |a| &a.lobe_input_text),
        (
            |a| a.namespace_input_active = true,
            |a| &a.namespace_input_text,
        ),
    ];
    for (i, (open, text)) in fields.into_iter().enumerate() {
        let mut app = seeded_app();
        open(&mut app);
        handle_key(&paths, &mut app, key(KeyCode::Char('a')));
        handle_key(&paths, &mut app, ctrl('w'));
        handle_key(
            &paths,
            &mut app,
            KeyEvent::new(KeyCode::Char('b'), KeyModifiers::ALT),
        );
        assert_eq!(text(&app), "a", "field {i}");
        handle_key(&paths, &mut app, ctrl('u'));
        assert_eq!(text(&app), "", "field {i}");
        handle_key(&paths, &mut app, key(KeyCode::Char('c')));
        assert_eq!(text(&app), "c", "field {i} is still open");
    }
}

#[test]
fn a_confirmed_action_runs_after_a_draw() {
    // spec: TUI-92 - `y` closes the confirm and says so; the loop then runs it.
    let base = std::env::temp_dir().join(format!("mind-tui-deferred-{}", std::process::id()));
    let _owned = OwnedTemp(base.clone());
    let paths = Paths::new(base.join("mind"), base.join("claude"));
    crate::paths::mkdir_p(&paths.mind_home).unwrap();
    let mut app = seeded_app();
    assert!(!run_deferred(&paths, &mut app), "nothing to run yet");
    app.pending_action = Some(PendingAction::new(ActionKind::Sync, "Sync?".to_string()));
    app.modal_visible = true;

    handle_key(&paths, &mut app, key(KeyCode::Char('y')));
    assert!(!app.modal_visible);
    assert_eq!(app.status.as_deref(), Some("Working..."));
    assert!(app.pending_action.is_some(), "not run by the key itself");

    assert!(run_deferred(&paths, &mut app));
    assert!(app.pending_action.is_none());
    assert_ne!(app.status.as_deref(), Some("Working..."));
    assert!(!run_deferred(&paths, &mut app), "it runs once");
}

#[test]
fn a_key_between_ctrl_c_disarms_force_exit() {
    // spec: TUI-43 - the two Ctrl-C must be consecutive; any other key resets
    // the arm so a single stray Ctrl-C never quits.
    let paths = temp_paths();
    let mut app = seeded_app();
    let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);

    handle_key(&paths, &mut app, ctrl_c);
    assert!(app.ctrl_c_armed);
    handle_key(&paths, &mut app, key(KeyCode::Char('j'))); // navigate: disarms
    assert!(!app.ctrl_c_armed, "another key must disarm the force-exit");

    handle_key(&paths, &mut app, ctrl_c);
    assert!(
        !app.should_quit(),
        "a lone Ctrl-C after a reset must not exit"
    );
}

/// A self-cleaning temp base dir (removes itself on drop, even on panic).
struct OwnedTemp(std::path::PathBuf);
impl Drop for OwnedTemp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn run_learn_preview_lands_tree_in_pending_action() {
    // spec: DEP-40 - the I/O seam: given a real melded source whose skill
    // references an agent via {{ns:}}, run_learn_preview (called from the event
    // loop) must compute the dependency tree and stash it onto the pending
    // Learn action so the confirm modal can show it. This pins that the tree
    // actually reaches App state (not just that learn_preview exists).
    use std::process::Command;

    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let base = std::env::temp_dir().join(format!("mind-tui-mod-dep-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let _owned = OwnedTemp(base.clone());
    let paths = Paths::new(base.join("mind"), base.join("claude"));
    crate::paths::mkdir_p(&paths.mind_home).unwrap();
    // Pin the lobe to the isolated claude_home (hermeticity).
    crate::config::Config {
        lobes: vec![crate::config::LobeEntry::bare(
            paths.claude_home.to_str().unwrap(),
        )],
        ..Default::default()
    }
    .save(&paths)
    .unwrap();

    // Build a source: skill `review` references agent `dev` via {{ns:dev}}.
    let src = base.join("dep-source");
    std::fs::create_dir_all(src.join("skills/review")).unwrap();
    std::fs::write(
        src.join("skills/review/SKILL.md"),
        "---\ndescription: review skill\n---\n# review\nHand off to {{ns:dev}}.\n",
    )
    .unwrap();
    std::fs::create_dir_all(src.join("agents")).unwrap();
    std::fs::write(
        src.join("agents/dev.md"),
        "---\nname: dev\ndescription: dev agent\n---\n# dev\n",
    )
    .unwrap();
    let git = |args: &[&str]| {
        Command::new("git")
            .args(args)
            .current_dir(&src)
            .output()
            .expect("git");
    };
    git(&["-c", "init.defaultBranch=main", "init", "-q"]);
    git(&["config", "user.email", "t@t"]);
    git(&["config", "user.name", "t"]);
    git(&["add", "-A"]);
    git(&["commit", "-qm", "initial"]);
    crate::commands::meld(
        &paths,
        src.to_str().unwrap(),
        crate::commands::MeldOptions {
            ..Default::default()
        },
    )
    .expect("meld");

    let source_name = crate::source::Registry::load(&paths).unwrap().sources[0]
        .name
        .clone();

    // Stage the Learn pending action as initiate_learn would.
    let mut app = app::App::new(String::new(), None, None);
    app.pending_action = Some(app::PendingAction::new(
        app::ActionKind::Learn {
            item_key: "skill:review".to_string(),
            source: source_name.clone(),
        },
        "Install skill:review?".to_string(),
    ));
    let item_ref = app::learn_ref("skill:review", &source_name);

    run_learn_preview(&paths, &mut app, &item_ref);

    let tree = app
        .pending_action
        .as_ref()
        .expect("pending action survives a successful preview")
        .dep_tree
        .clone()
        .expect("the dependency tree must be stashed onto the Learn confirm");
    assert!(
        tree.contains("review"),
        "tree must mention the selected skill: {tree}"
    );
    assert!(
        tree.contains("dev"),
        "tree must mention the pulled-in dependency agent: {tree}"
    );
}

#[test]
fn run_learn_preview_keeps_ansi_out_of_the_dep_tree() {
    // spec: TUI-60, DSC-96 - the dependency tree text (DEP-40) is built from
    // catalog item names, which are source-controlled (here, a filename), and
    // the confirm modal renders dep_tree verbatim (B4-TUI). DSC-96 now closes
    // this at capture rather than at display: a name carrying a control or
    // bidi/zero-width code point is skipped by the convention scan with a
    // warning, so it never becomes a catalog item and can never reach the
    // tree. This asserts the end state either way - whatever lands in
    // dep_tree carries no escape - so it still fails if the capture guard is
    // removed without a display-side sanitizer taking over.
    use std::process::Command;

    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let base =
        std::env::temp_dir().join(format!("mind-tui-mod-ansi-dep-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let _owned = OwnedTemp(base.clone());
    let paths = Paths::new(base.join("mind"), base.join("claude"));
    crate::paths::mkdir_p(&paths.mind_home).unwrap();
    crate::config::Config {
        lobes: vec![crate::config::LobeEntry::bare(
            paths.claude_home.to_str().unwrap(),
        )],
        ..Default::default()
    }
    .save(&paths)
    .unwrap();

    // The dependency agent's filename (and hence its catalog item name)
    // carries a raw ANSI color escape. The skill references it via the
    // same (ESC-carrying) token so the reference resolves.
    // A full CSI color sequence (ESC '[' ... 'm'), not a bare ESC: this is
    // stripped as one unit by strip_ansi, leaving "dev" intact so the
    // sanitized-but-present assertion below is meaningful.
    let ansi_dep_name = format!("de{}[31mv", '\x1b');
    let src = base.join("ansi-dep-source");
    std::fs::create_dir_all(src.join("skills/review")).unwrap();
    std::fs::write(
            src.join("skills/review/SKILL.md"),
            format!(
                "---\ndescription: review skill\n---\n# review\nHand off to {{{{ns:{ansi_dep_name}}}}}.\n"
            ),
        )
        .unwrap();
    std::fs::create_dir_all(src.join("agents")).unwrap();
    std::fs::write(
        src.join(format!("agents/{ansi_dep_name}.md")),
        "---\nname: dev\ndescription: dev agent\n---\n# dev\n",
    )
    .unwrap();
    let git = |args: &[&str]| {
        Command::new("git")
            .args(args)
            .current_dir(&src)
            .output()
            .expect("git");
    };
    git(&["-c", "init.defaultBranch=main", "init", "-q"]);
    git(&["config", "user.email", "t@t"]);
    git(&["config", "user.name", "t"]);
    git(&["add", "-A"]);
    git(&["commit", "-qm", "initial"]);
    crate::commands::meld(
        &paths,
        src.to_str().unwrap(),
        crate::commands::MeldOptions {
            ..Default::default()
        },
    )
    .expect("meld");

    let source_name = crate::source::Registry::load(&paths).unwrap().sources[0]
        .name
        .clone();

    let mut app = app::App::new(String::new(), None, None);
    app.pending_action = Some(app::PendingAction::new(
        app::ActionKind::Learn {
            item_key: "skill:review".to_string(),
            source: source_name.clone(),
        },
        "Install skill:review?".to_string(),
    ));
    let item_ref = app::learn_ref("skill:review", &source_name);

    run_learn_preview(&paths, &mut app, &item_ref);

    let tree = app
        .pending_action
        .as_ref()
        .expect("pending action survives a successful preview")
        .dep_tree
        .clone();
    // DSC-96 skips the ESC-named agent at scan, so the `{{ns:}}` reference
    // resolves to nothing and no closure is rendered at all.
    assert!(
        tree.is_none(),
        "an item whose name carries a control character must be skipped at \
             scan (DSC-96), leaving no dependency to render; got: {tree:?}"
    );
    // The invariant that matters regardless of which layer enforces it: no
    // escape reaches the text the confirm modal prints verbatim.
    if let Some(t) = &tree {
        assert!(
            !t.contains('\x1b'),
            "no ANSI escape may reach dep_tree; got: {t:?}"
        );
    }
}

#[test]
fn run_learn_preview_no_deps_leaves_tree_none() {
    // spec: DEP-40 - when the selected item references NOTHING, its closure
    // adds no dependencies, so run_learn_preview must leave the pending Learn
    // confirm WITHOUT a tree (dep_tree stays None). A regression that always
    // attached a tree (or rendered a single-node "tree") would fail here, and
    // the confirm modal would then show a stray closure for a plain install.
    use std::process::Command;

    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let base = std::env::temp_dir().join(format!("mind-tui-mod-nodep-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let _owned = OwnedTemp(base.clone());
    let paths = Paths::new(base.join("mind"), base.join("claude"));
    crate::paths::mkdir_p(&paths.mind_home).unwrap();
    crate::config::Config {
        lobes: vec![crate::config::LobeEntry::bare(
            paths.claude_home.to_str().unwrap(),
        )],
        ..Default::default()
    }
    .save(&paths)
    .unwrap();

    // Source with a single self-contained skill: no `{{ns:}}` tokens at all.
    let src = base.join("plain-source");
    std::fs::create_dir_all(src.join("skills/solo")).unwrap();
    std::fs::write(
        src.join("skills/solo/SKILL.md"),
        "---\ndescription: solo skill\n---\n# solo\nNo references here.\n",
    )
    .unwrap();
    let git = |args: &[&str]| {
        Command::new("git")
            .args(args)
            .current_dir(&src)
            .output()
            .expect("git");
    };
    git(&["-c", "init.defaultBranch=main", "init", "-q"]);
    git(&["config", "user.email", "t@t"]);
    git(&["config", "user.name", "t"]);
    git(&["add", "-A"]);
    git(&["commit", "-qm", "initial"]);
    crate::commands::meld(
        &paths,
        src.to_str().unwrap(),
        crate::commands::MeldOptions {
            ..Default::default()
        },
    )
    .expect("meld");

    let source_name = crate::source::Registry::load(&paths).unwrap().sources[0]
        .name
        .clone();

    let mut app = app::App::new(String::new(), None, None);
    app.pending_action = Some(app::PendingAction::new(
        app::ActionKind::Learn {
            item_key: "skill:solo".to_string(),
            source: source_name.clone(),
        },
        "Install skill:solo?".to_string(),
    ));
    // Seed a non-None tree to prove run_learn_preview actively clears it on the
    // no-deps path (set_learn_dep_tree(None)), rather than just leaving it alone.
    app.set_learn_dep_tree(Some("stale tree".to_string()));

    let item_ref = app::learn_ref("skill:solo", &source_name);
    run_learn_preview(&paths, &mut app, &item_ref);

    let pending = app
        .pending_action
        .as_ref()
        .expect("a no-deps preview must keep the pending Learn action");
    assert!(
        pending.dep_tree.is_none(),
        "a selection that references nothing must carry NO dependency tree, got: {:?}",
        pending.dep_tree
    );
    assert!(
        app.error.is_none(),
        "a successful no-deps preview sets no error"
    );
}

#[test]
fn run_learn_preview_error_clears_pending_and_surfaces_error() {
    // spec: DEP-40 - an unresolvable learn ref (no such item) must NOT silently
    // attach a tree. run_learn_preview surfaces the error inline (TUI-24) and
    // clears the pending action + hides the modal, so the user never confirms an
    // install that could not even be planned. A regression that swallowed the
    // error and left the pending action would fail both assertions.
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let base = std::env::temp_dir().join(format!("mind-tui-mod-err-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let _owned = OwnedTemp(base.clone());
    let paths = Paths::new(base.join("mind"), base.join("claude"));
    crate::paths::mkdir_p(&paths.mind_home).unwrap();
    crate::config::Config {
        lobes: vec![crate::config::LobeEntry::bare(
            paths.claude_home.to_str().unwrap(),
        )],
        ..Default::default()
    }
    .save(&paths)
    .unwrap();
    // No source melded: any learn ref is unresolvable.

    let mut app = app::App::new(String::new(), None, None);
    app.pending_action = Some(app::PendingAction::new(
        app::ActionKind::Learn {
            item_key: "skill:ghost".to_string(),
            source: "no/such-source".to_string(),
        },
        "Install skill:ghost?".to_string(),
    ));
    app.modal_visible = true;

    run_learn_preview(&paths, &mut app, "no/such-source#skill:ghost");

    assert!(
        app.pending_action.is_none(),
        "a preview error must clear the pending action (no stale confirm to apply)"
    );
    assert!(
        !app.modal_visible,
        "a preview error must hide the confirm modal"
    );
    assert!(
        app.error.is_some(),
        "a preview error must be surfaced inline, got error: {:?}",
        app.error
    );
}

// --- TUI-44: action_needs_suspension routing ---

#[test]
fn meld_needs_suspension() {
    // spec: TUI-44 - Meld may prompt (install-hook HOOK-20, install confirm
    // CLI-23, SSH passphrase TUI-45) and must run on the suspended terminal.
    assert!(
        action_needs_suspension(&ActionKind::meld("git@github.com:foo/bar")),
        "Meld must be classified as requiring suspension"
    );
}

#[test]
fn unmeld_needs_suspension() {
    // spec: TUI-44 - Unmeld can trigger an uninstall-hook prompt (HOOK-54);
    // it must run on the suspended terminal, not with stdout captured.
    assert!(
        action_needs_suspension(&ActionKind::Unmeld {
            name: "foo/bar".to_string(),
            forget: true,
        }),
        "Unmeld with forget=true must be classified as requiring suspension"
    );
    assert!(
        action_needs_suspension(&ActionKind::Unmeld {
            name: "foo/bar".to_string(),
            forget: false,
        }),
        "Unmeld with forget=false must also be classified as requiring suspension"
    );
}

/// Meld a throwaway local git source under `base` and return its registry name.
/// `commands::meld` only registers/clones (install is a separate step), so the
/// manifest is empty afterward unless the caller seeds it.
fn meld_plain_source(paths: &Paths, base: &std::path::Path) -> String {
    use std::process::Command;
    crate::paths::mkdir_p(&paths.mind_home).unwrap();
    crate::config::Config {
        lobes: vec![crate::config::LobeEntry::bare(
            paths.claude_home.to_str().unwrap(),
        )],
        ..Default::default()
    }
    .save(paths)
    .unwrap();
    let src = base.join("ns-source");
    std::fs::create_dir_all(src.join("skills/solo")).unwrap();
    std::fs::write(
        src.join("skills/solo/SKILL.md"),
        "---\ndescription: solo skill\n---\n# solo\nNo references here.\n",
    )
    .unwrap();
    let git = |args: &[&str]| {
        Command::new("git")
            .args(args)
            .current_dir(&src)
            .output()
            .expect("git");
    };
    git(&["-c", "init.defaultBranch=main", "init", "-q"]);
    git(&["config", "user.email", "t@t"]);
    git(&["config", "user.name", "t"]);
    git(&["add", "-A"]);
    git(&["commit", "-qm", "initial"]);
    crate::commands::meld(
        paths,
        src.to_str().unwrap(),
        crate::commands::MeldOptions {
            ..Default::default()
        },
    )
    .expect("meld");
    crate::source::Registry::load(paths).unwrap().sources[0]
        .name
        .clone()
}

#[test]
fn run_set_namespace_persists_alias_when_no_items_installed() {
    // spec: TUI-53 NS-30 - the live TUI persist seam writes the new alias to
    // sources.json (via commands::set_source_namespace), reports success, and
    // surfaces no error when no items from the source are installed.
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let base = std::env::temp_dir().join(format!("mind-tui-ns-ok-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let _owned = OwnedTemp(base.clone());
    let paths = Paths::new(base.join("mind"), base.join("claude"));
    let source_name = meld_plain_source(&paths, &base);

    let mut app = app::App::new(String::new(), None, None);
    run_set_namespace(
        &paths,
        &mut app,
        source_name.clone(),
        Some("jk".to_string()),
    );

    // The display prefix is persisted to sources.json. The source's identity
    // (name) is unchanged: the TUI editor sets the display prefix, not the
    // identity alias (STO-58).
    let reg = crate::source::Registry::load(&paths).unwrap();
    let src = reg.find(&source_name).expect("source present");
    assert_eq!(
        src.alias.as_deref(),
        Some("jk"),
        "run_set_namespace must persist the new alias"
    );
    assert!(
        app.error.is_none(),
        "success must set no error: {:?}",
        app.error
    );
    assert!(
        app.status
            .as_deref()
            .is_some_and(|s| s.contains("Namespace")),
        "success must set a status: {:?}",
        app.status
    );
}

#[test]
fn run_set_namespace_surfaces_lock_error_when_items_installed() {
    // spec: TUI-53 NS-30 - when items are installed the seam surfaces the
    // NamespaceLocked error inline (TUI-24) and does NOT change sources.json.
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let base = std::env::temp_dir().join(format!("mind-tui-ns-lock-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let _owned = OwnedTemp(base.clone());
    let paths = Paths::new(base.join("mind"), base.join("claude"));
    let source_name = meld_plain_source(&paths, &base);

    // Seed an installed item attributed to the source so the lock engages.
    let mut manifest = crate::manifest::Manifest::load(&paths).unwrap();
    manifest.insert(crate::manifest::InstalledItem {
        kind: ItemKind::Skill,
        name: "solo".to_string(),
        bare_name: "solo".to_string(),
        source: source_name.clone(),
        plugin: None,
        commit: "deadbeef".to_string(),
        hash: "abc123".to_string(),
        store: "store/solo".to_string(),
        links: vec![],
        description: None,
        install_hooks: Vec::new(),
        dropped_requires: Vec::new(),
        profiles: Vec::new(),
        explicit: false,
        version: None,
        lobe: None,
    });
    manifest.save(&paths).unwrap();

    let mut app = app::App::new(String::new(), None, None);
    run_set_namespace(
        &paths,
        &mut app,
        source_name.clone(),
        Some("jk".to_string()),
    );

    // The error is surfaced inline.
    let err = app
        .error
        .as_deref()
        .expect("a locked change must set an error");
    assert!(
        err.contains("skill:solo") && err.contains("forget"),
        "lock error must name the item and direct to forget: {err}"
    );
    // The alias must NOT have been written.
    let reg = crate::source::Registry::load(&paths).unwrap();
    let src = reg.find(&source_name).expect("source present");
    assert_eq!(
        src.alias, None,
        "a refused change must leave the alias unchanged"
    );
}

#[test]
fn non_suspending_actions_do_not_need_suspension() {
    // spec: TUI-44 - learn/forget/sync/upgrade run captured (no suspension).
    // A regression that added them to the suspension list would break this.
    for kind in [
        ActionKind::Learn {
            item_key: "skill:review".to_string(),
            source: "src".to_string(),
        },
        ActionKind::Forget {
            item_key: "skill:review".to_string(),
        },
        ActionKind::Sync,
        ActionKind::Upgrade,
        ActionKind::LobeAdd {
            path: "/some/path".to_string(),
        },
        ActionKind::LobeRemove {
            path: "/some/path".to_string(),
        },
    ] {
        assert!(
            !action_needs_suspension(&kind),
            "{kind:?} must NOT require suspension (runs captured)"
        );
    }
}
