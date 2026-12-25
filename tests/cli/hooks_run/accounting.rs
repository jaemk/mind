use super::*;

// ---------------------------------------------------------------------------
// HOOK-107 x CLI-181/CLI-182: the structured error envelope for the
// "ran nothing because consent was unavailable" case. HOOK-107 explicitly
// claims this gives `hooks run --json` non-empty output on the no-op path, but
// no test drove `--json` on that path.
// ---------------------------------------------------------------------------

/// `mind --json hooks run` on the HOOK-107 path emits the CLI-181 envelope on
/// stdout with the stable `hooks-not-run` kind slug (CLI-182), and exits with
/// code 1 exactly (CLI-175), not merely "non-zero".
#[test]
fn hooks_run_hooks_not_run_emits_json_error_envelope() {
    // spec: HOOK-107 CLI-181 CLI-182
    let sb = Sandbox::new("json-not-run");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[hooks]]\n",
            "name = \"setup\"\n",
            "run = \"echo setup-ran\"\n",
            "event = \"install\"\n",
        ),
    );
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);

    let r = sb.mind(&[
        "--json",
        "hooks",
        "run",
        "--event",
        "install",
        "json-not-run",
    ]);
    assert!(
        !r.success,
        "the HOOK-107 path must fail under --json too: {}\n{}",
        r.stdout, r.stderr
    );
    assert_eq!(
        r.code,
        Some(1),
        "a MindError must exit 1 (CLI-175), not another non-zero code: {}\n{}",
        r.stdout,
        r.stderr
    );

    let envelope = json_envelope(&r.stdout);
    assert_eq!(
        envelope["schema"], 1,
        "envelope must carry schema 1: {envelope}"
    );
    assert_eq!(
        envelope["error"]["kind"], "hooks-not-run",
        "the stable per-variant kind slug must be emitted: {envelope}"
    );
    let message = envelope["error"]["message"]
        .as_str()
        .unwrap_or_else(|| panic!("message must be a string: {envelope}"));
    assert!(
        message.contains("skipped for want of consent"),
        "the envelope message must be the full Display text: {message}"
    );
    assert!(
        message.contains("--accept-hooks=install"),
        "the envelope message must carry the remedy: {message}"
    );
    assert!(
        message.contains("json-not-run"),
        "the envelope message must name the target: {message}"
    );
}

/// CLI-181 says nothing is written to stderr *by the main error handler* on
/// the JSON error path (main.rs's own `error: ...` / `caused by: ...` prose
/// is suppressed there, matching `json_error_emits_envelope_on_stdout_not_stderr`
/// in `tests/cli/`). It does not mean stderr is silent overall: CLI-217
/// routes an advisory note fired earlier in the same run to stderr rather
/// than dropping it, and the HOOK-106 skip note is exactly such a note. So
/// this run's stderr carries the routed note, but never the main handler's
/// own error text -- the two spec entries are complementary, not in tension.
#[test]
fn hooks_run_hooks_not_run_json_writes_only_the_routed_note_to_stderr() {
    // spec: HOOK-107 CLI-181 CLI-217
    let sb = Sandbox::new("json-stderr");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[hooks]]\n",
            "name = \"setup\"\n",
            "run = \"echo setup-ran\"\n",
            "event = \"install\"\n",
        ),
    );
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);

    let r = sb.mind(&[
        "--json",
        "hooks",
        "run",
        "--event",
        "install",
        "json-stderr",
    ]);
    assert!(!r.success, "must fail: {}\n{}", r.stdout, r.stderr);
    assert!(
        !r.stderr.contains("error:"),
        "CLI-181: the main error handler must not write its own error text to \
         stderr under --json: {:?}",
        r.stderr
    );
    assert!(
        r.stderr.contains("note: skipped install hook 'setup'"),
        "CLI-217: the HOOK-106 note is routed to stderr, not dropped, under \
         --json: {:?}",
        r.stderr
    );
}

/// Under `--json`, the HOOK-106 skip note now routes through `render::note`
/// (CLI-217), so it lands on stderr instead of stdout; stdout carries only
/// the CLI-181 envelope, and `mind --json hooks run x | jq .error.kind`
/// parses cleanly.
#[test]
fn hooks_run_json_stdout_is_only_the_envelope() {
    // spec: HOOK-107 CLI-181 CLI-217
    let sb = Sandbox::new("json-pure");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[hooks]]\n",
            "name = \"setup\"\n",
            "run = \"echo setup-ran\"\n",
            "event = \"install\"\n",
        ),
    );
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);

    let r = sb.mind(&["--json", "hooks", "run", "--event", "install", "json-pure"]);
    assert!(!r.success, "must fail: {}\n{}", r.stdout, r.stderr);
    serde_json::from_str::<serde_json::Value>(r.stdout.trim()).unwrap_or_else(|e| {
        panic!(
            "stdout under --json must parse as a single JSON document ({e}): {:?}",
            r.stdout
        )
    });
}

// ---------------------------------------------------------------------------
// HOOK-107 boundaries: the exact predicate is `existed > 0 && ran == 0 &&
// skipped_for_consent > 0`, accumulated across every matched source. Each
// factor gets a test that fails if that factor is dropped.
// ---------------------------------------------------------------------------

/// `--force` turns a hook that had "nothing to do" into work: an already-ran
/// install hook is reconsidered, skipped for want of a terminal, and the run
/// must now be a HOOK-107 error. This is the exact boundary between
/// `hooks_run_source_install_already_ran_non_tty_stays_exit_zero` (exit 0) and
/// an error, and it turns on `--force` alone.
#[test]
fn hooks_run_force_on_already_ran_hook_in_non_tty_is_hooks_not_run() {
    // spec: HOOK-107 HOOK-101 CLI-195
    let sb = Sandbox::new("force-not-run");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[hooks]]\n",
            "name = \"setup\"\n",
            "run = \"echo setup-ran\"\n",
            "event = \"install\"\n",
        ),
    );
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);

    // Record it at the current commit via the bypass.
    let r = sb.mind(&[
        "hooks",
        "run",
        "--event",
        "install",
        "--accept-hooks=install,update,uninstall",
        "force-not-run",
    ]);
    assert!(r.success, "bypassed run: {}\n{}", r.stdout, r.stderr);

    // Without --force this is a no-op that exits 0 (pinned elsewhere). With
    // --force the hook is considered again, so there IS work, and a non-TTY
    // run cannot consent to it.
    let r = sb.mind(&[
        "hooks",
        "run",
        "--event",
        "install",
        "--force",
        "force-not-run",
    ]);
    assert!(
        !r.success,
        "--force reconsiders an already-ran hook, so a non-TTY run has work it \
         cannot consent to and must be a HOOK-107 error: {}\n{}",
        r.stdout, r.stderr
    );
    assert!(
        r.stderr.contains("1 hook(s) had work to do"),
        "must report exactly the one reconsidered hook: {}",
        r.stderr
    );
}

/// The skipped count in the HOOK-107 error is a real count, not a constant:
/// two pending hooks in one source produce `2 hook(s)`, and each gets its own
/// HOOK-106 note.
#[test]
fn hooks_run_hooks_not_run_counts_every_skipped_hook() {
    // spec: HOOK-106 HOOK-107
    let sb = Sandbox::new("count-two");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[hooks]]\n",
            "name = \"first\"\n",
            "run = \"echo one\"\n",
            "event = \"install\"\n",
            "\n",
            "[[hooks]]\n",
            "name = \"second\"\n",
            "run = \"echo two\"\n",
            "event = \"install\"\n",
        ),
    );
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);

    let r = sb.mind(&["hooks", "run", "--event", "install", "count-two"]);
    assert!(!r.success, "must fail: {}\n{}", r.stdout, r.stderr);
    assert!(
        r.stderr.contains("2 hook(s) had work to do"),
        "the skipped count must be the real number of skipped hooks: {}",
        r.stderr
    );
    // HOOK-106: every skipped hook gets its own cause-and-remedy note.
    let notes = r
        .stdout
        .lines()
        .filter(|l| l.contains("not a terminal"))
        .count();
    assert_eq!(
        notes, 2,
        "each skipped hook must get its own HOOK-106 note: {}",
        r.stdout
    );
    assert!(
        r.stdout.contains("'first'") && r.stdout.contains("'second'"),
        "each note must name its own hook label: {}",
        r.stdout
    );
}

/// A source that declares only an UNINSTALL hook has nothing to do for
/// `--event install`: the event filter empties the hook list before anything is
/// counted, so this stays exit 0. If `existed` were incremented from the
/// unfiltered hook list, this would wrongly become a HOOK-107 error.
#[test]
fn hooks_run_install_event_ignores_an_uninstall_only_source_and_exits_zero() {
    // spec: HOOK-107 CLI-195
    let sb = Sandbox::new("uninstall-only");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[hooks]]\n",
            "name = \"teardown\"\n",
            "run = \"echo teardown\"\n",
            "event = \"uninstall\"\n",
        ),
    );
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);

    let r = sb.mind(&["hooks", "run", "--event", "install", "uninstall-only"]);
    assert!(
        r.success,
        "an uninstall-only source has no install work, so --event install stays \
         exit 0: {}\n{}",
        r.stdout, r.stderr
    );
    assert!(
        r.stdout.contains("no install hooks declared"),
        "should note the absence for the selected event: {}",
        r.stdout
    );
}

/// The HOOK-107 counters accumulate across a fan-out selector. With one source
/// whose hook already ran (nothing to do) and one with a pending hook, the run
/// errors and reports exactly ONE skipped hook -- the no-op source must
/// contribute nothing to either counter.
#[test]
fn hooks_run_glob_counts_only_the_source_with_pending_work() {
    // spec: HOOK-107 CLI-194
    let sb = Sandbox::new("glob-mixed-a");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[hooks]]\n",
            "name = \"a-setup\"\n",
            "run = \"echo a\"\n",
            "event = \"install\"\n",
        ),
    );
    let src_b = sb.base.join("glob-mixed-b");
    init_source_repo(
        &src_b,
        concat!(
            "[[hooks]]\n",
            "name = \"b-setup\"\n",
            "run = \"echo b\"\n",
            "event = \"install\"\n",
        ),
    );

    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld a: {}\n{}", r.stdout, r.stderr);
    let r = sb.mind(&["meld", src_b.to_string_lossy().as_ref(), "--register-only"]);
    assert!(r.success, "meld b: {}\n{}", r.stdout, r.stderr);

    // Retire source A's hook only: it now has nothing to do.
    let r = sb.mind(&[
        "hooks",
        "run",
        "--event",
        "install",
        "--accept-hooks=install,update,uninstall",
        "glob-mixed-a",
    ]);
    assert!(r.success, "retire a: {}\n{}", r.stdout, r.stderr);

    let r = sb.mind(&["hooks", "run", "--event", "install", "*"]);
    assert!(
        !r.success,
        "a fan-out with one pending source must be a HOOK-107 error: {}\n{}",
        r.stdout, r.stderr
    );
    assert!(
        r.stderr.contains("1 hook(s) had work to do"),
        "only source b's hook had work; source a must not be counted: {}",
        r.stderr
    );
    // Only source b's hook is noted as skipped.
    assert!(
        r.stdout.contains("'b-setup'"),
        "source b's pending hook must be noted: {}",
        r.stdout
    );
    assert!(
        !r.stdout.contains("skipped install hook 'a-setup'"),
        "source a's retired hook must never be offered, so it cannot be noted \
         as skipped: {}",
        r.stdout
    );
    // spec: HOOK-126 -- source a is not silent either: the hook it held back is
    // reported as nothing-pending, with the way to run it anyway.
    assert!(
        r.stdout.contains("nothing pending")
            && r.stdout.contains("'a-setup'")
            && r.stdout.contains("--force"),
        "source a must report its settled hook rather than saying nothing: {}",
        r.stdout
    );
}

/// A fan-out where EVERY matched source has nothing to do stays exit 0, even
/// though the selector matched several sources: `existed` stays 0 across the
/// whole walk.
#[test]
fn hooks_run_glob_with_nothing_to_do_anywhere_stays_exit_zero() {
    // spec: HOOK-107 CLI-194
    let sb = Sandbox::new("glob-quiet-a");
    // Source a declares no hooks at all.
    let src_b = sb.base.join("glob-quiet-b");
    init_source_repo(
        &src_b,
        concat!(
            "[[hooks]]\n",
            "name = \"b-setup\"\n",
            "run = \"echo b\"\n",
            "event = \"install\"\n",
        ),
    );

    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld a: {}\n{}", r.stdout, r.stderr);
    let r = sb.mind(&["meld", src_b.to_string_lossy().as_ref(), "--register-only"]);
    assert!(r.success, "meld b: {}\n{}", r.stdout, r.stderr);

    // Retire source b's only hook; source a never had one.
    let r = sb.mind(&[
        "hooks",
        "run",
        "--event",
        "install",
        "--accept-hooks=install,update,uninstall",
        "glob-quiet-b",
    ]);
    assert!(r.success, "retire b: {}\n{}", r.stdout, r.stderr);

    let r = sb.mind(&["hooks", "run", "--event", "install", "*"]);
    assert!(
        r.success,
        "no source had work, so the fan-out must stay exit 0: {}\n{}",
        r.stdout, r.stderr
    );
    // Nothing was pending, so nothing ran and nothing is reported as skipped.
    assert!(
        !r.stdout.contains("skipped") && !r.stdout.lines().any(|l| l.trim() == "b"),
        "a settled fan-out must not run or skip any hook: {}",
        r.stdout
    );
}

/// A run that DID execute its hooks is never a HOOK-107 error even though
/// hooks existed: `ran > 0` clears the predicate. Pins that the bypass path
/// cannot regress into reporting a failure.
#[test]
fn hooks_run_with_bypass_never_reports_hooks_not_run() {
    // spec: HOOK-107
    let sb = Sandbox::new("bypass-clean");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[hooks]]\n",
            "name = \"setup\"\n",
            "run = \"echo setup\"\n",
            "event = \"install\"\n",
        ),
    );
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);

    let r = sb.mind(&[
        "hooks",
        "run",
        "--event",
        "install",
        "--accept-hooks=install,update,uninstall",
        "bypass-clean",
    ]);
    assert!(r.success, "bypassed run: {}\n{}", r.stdout, r.stderr);
    assert!(
        !r.stdout.contains("not a terminal") && !r.stderr.contains("want of consent"),
        "a bypassed run consents to every hook, so neither the HOOK-106 note \
         nor the HOOK-107 error may appear: {}\n{}",
        r.stdout,
        r.stderr
    );
}

/// HOOK-108: an ITEM target is accounted for exactly as a source target is. An
/// item with an install hook, skipped for want of a terminal, is a non-zero
/// exit naming the target and the remedy, not the silent exit 0 it used to be
/// (this test previously pinned that silence, when HOOK-107 was source-scoped).
/// The hook still must not run.
#[test]
fn hooks_run_item_target_pending_install_hook_is_hooks_not_run_in_non_tty() {
    // spec: HOOK-108 HOOK-102
    let sb = Sandbox::new("item-silent");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[items]]\n",
            "kind = \"skill\"\n",
            "name = \"scanner\"\n",
            "path = \"skills/scanner\"\n",
            "install = \"touch item-hook-ran.sentinel\"\n",
        ),
    );
    sb.write_and_commit(
        "skills/scanner/SKILL.md",
        "---\ndescription: scanner\n---\n# scanner\n",
    );
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);
    // Plain (non-TTY) learn: the hook is recorded as SKIPPED (ran_at = None,
    // HOOK-110), so it is still pending below. `--accept-hooks=install,update,uninstall`
    // would run and record it, filtering it out of the `hooks run` below --
    // exactly the fix HOOK-110 makes.
    let r = sb.mind(&["learn", "scanner"]);
    assert!(r.success, "learn: {}", r.stderr);

    let sentinel = sb
        .mind_home
        .join("store/skill/scanner/item-hook-ran.sentinel");
    let _ = std::fs::remove_file(&sentinel);

    let r = sb.mind(&["hooks", "run", "--event", "install", "item-silent#scanner"]);
    assert!(
        !r.success,
        "an item target with a hook it could not consent to must be a non-zero \
         exit: {}\n{}",
        r.stdout, r.stderr
    );
    assert_eq!(
        r.code,
        Some(1),
        "a MindError must exit 1 (CLI-175): {}\n{}",
        r.stdout,
        r.stderr
    );
    assert!(
        r.stderr.contains("1 hook(s) had work to do"),
        "the error must count the item's skipped hook: {}",
        r.stderr
    );
    // spec: HOOK-106 -- shell-quoted (single quotes) even though this identity
    // has no metacharacters, since `shell_quote` applies unconditionally.
    assert!(
        r.stderr.contains(
            "mind hooks run 'item-silent#scanner' --event install \
             --accept-hooks=install"
        ),
        "the error must carry the copy-pasteable remedy naming the target as \
         typed: {}",
        r.stderr
    );
    assert!(
        !sentinel.exists(),
        "the item hook must not have run in a non-TTY run: {}",
        sentinel.display()
    );
}

/// HOOK-106: when an item ref that CARRIES a glob metacharacter happens to
/// match exactly one installed item, the `HooksNotRun` remedy must name the
/// resolved concrete identity (`<source>#<kind>:<name>`), not the glob text
/// as typed -- pasting a glob back into a shell would expand it against the
/// caller's cwd, not necessarily naming the item at all (and could name
/// nothing, or something else entirely). This is the item-side counterpart of
/// `hooks_run_skip_note_remedy_names_the_resolved_source_identity`: that test
/// covers a SOURCE selector; this one covers an ITEM ref whose glob just
/// happens to match a single item, which is exactly the case the raw
/// `target.to_string()` shortcut got wrong before the fix.
#[test]
fn hooks_run_item_single_match_glob_remedy_names_the_resolved_identity_not_the_glob() {
    // spec: HOOK-106 HOOK-108
    let sb = Sandbox::new("item-glob-one");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[items]]\n",
            "kind = \"skill\"\n",
            "name = \"scanner\"\n",
            "path = \"skills/scanner\"\n",
            "install = \"touch item-hook-ran.sentinel\"\n",
        ),
    );
    sb.write_and_commit(
        "skills/scanner/SKILL.md",
        "---\ndescription: scanner\n---\n# scanner\n",
    );
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);
    let r = sb.mind(&["learn", "scanner"]);
    assert!(r.success, "learn: {}", r.stderr);

    let sentinel = sb
        .mind_home
        .join("store/skill/scanner/item-hook-ran.sentinel");
    let _ = std::fs::remove_file(&sentinel);

    let source_identity = format!(
        "local/{}/item-glob-one",
        sb.base.file_name().unwrap().to_string_lossy()
    );

    // `sc*` is a glob (CLI-194) that happens to match only "scanner" in this
    // source, but it is still glob TEXT -- unsafe to echo back verbatim.
    let glob_target = format!("{source_identity}#sc*");
    let r = sb.mind(&["hooks", "run", "--event", "install", &glob_target]);
    assert!(
        !r.success,
        "the one matched item's hook was skipped for want of consent: {}\n{}",
        r.stdout, r.stderr
    );
    assert!(
        !r.stderr.contains(&glob_target),
        "the remedy must never echo the raw glob selector back into a \
         command-shaped string: {}",
        r.stderr
    );
    let concrete_identity = format!("{source_identity}#skill:scanner");
    assert!(
        r.stderr.contains(&format!(
            "mind hooks run '{concrete_identity}' --event install \
             --accept-hooks=install"
        )),
        "the remedy must name the resolved concrete identity instead: {}",
        r.stderr
    );

    // And that resolved identity is itself genuinely runnable, unlike the glob.
    let redo = sb.mind(&[
        "hooks",
        "run",
        "--event",
        "install",
        "--accept-hooks=install,update,uninstall",
        &concrete_identity,
    ]);
    assert!(
        redo.success,
        "the resolved identity from the remedy must actually run: {}\n{}",
        redo.stdout, redo.stderr
    );
    assert!(
        sentinel.exists(),
        "the remedy's resolved identity must have run the item's install hook"
    );
}

// ---------------------------------------------------------------------------
// HOOK-106: the remedy string itself.
// ---------------------------------------------------------------------------

/// The HOOK-106 note names the RESOLVED source identity, not the abbreviated
/// selector the user typed, so the printed command is unambiguous even when
/// the typed selector was a substring that happened to match.
#[test]
fn hooks_run_skip_note_remedy_names_the_resolved_source_identity() {
    // spec: HOOK-106
    let sb = Sandbox::new("remedy-identity");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[hooks]]\n",
            "name = \"setup\"\n",
            "run = \"echo setup\"\n",
            "event = \"install\"\n",
        ),
    );
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);

    let identity = format!(
        "local/{}/remedy-identity",
        sb.base.file_name().unwrap().to_string_lossy()
    );

    // The selector below is a bare substring of the identity, and a `*` glob
    // would be a second abbreviated form; both must resolve into a note
    // naming the full identity.
    let r = sb.mind(&["hooks", "run", "--event", "install", "*"]);
    assert!(!r.success, "must fail: {}\n{}", r.stdout, r.stderr);
    assert!(
        r.stdout.contains(&format!(
            "mind hooks run '{identity}' --event install --accept-hooks=install"
        )),
        "the note's remedy must name the resolved identity (shell-quoted), not \
         the '*' selector: {}",
        r.stdout
    );
}

/// For `--event uninstall`, the HOOK-106 note and the HOOK-107 error both
/// re-select the event in the printed remedy. Without it the suggested command
/// runs the source's INSTALL hooks instead (`--event` defaults to `install`),
/// which is different code than the one that was skipped.
#[test]
fn hooks_run_uninstall_skip_remedy_carries_the_event() {
    // spec: HOOK-106
    let sb = Sandbox::new("remedy-event");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[hooks]]\n",
            "name = \"teardown\"\n",
            "run = \"echo teardown\"\n",
            "event = \"uninstall\"\n",
        ),
    );
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);

    let r = sb.mind(&["hooks", "run", "--event", "uninstall", "remedy-event"]);
    assert!(!r.success, "must fail: {}\n{}", r.stdout, r.stderr);
    let combined = format!("{}{}", r.stdout, r.stderr);
    assert!(
        combined.contains("--event uninstall"),
        "the remedy for an uninstall skip must re-select the uninstall event, \
         otherwise it silently runs the install hooks instead: {combined}"
    );
}

/// The HOOK-107 failure still persists the skip state it recorded before
/// erroring: the hook stays pending, and `hooks list` says so. A `return Err`
/// placed before `registry.save` would lose that.
#[test]
fn hooks_not_run_error_still_persists_the_recorded_skip() {
    // spec: HOOK-107 HOOK-101
    let sb = Sandbox::new("persist-skip");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[hooks]]\n",
            "name = \"setup\"\n",
            "run = \"echo setup\"\n",
            "event = \"install\"\n",
        ),
    );
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);

    let r = sb.mind(&["hooks", "run", "--event", "install", "persist-skip"]);
    assert!(!r.success, "must fail: {}\n{}", r.stdout, r.stderr);

    // The skip was recorded with ran_at = None (HOOK-101) BEFORE the error was
    // returned, so the hook is still pending and the registry file survived.
    let r = sb.mind(&["hooks", "list", "persist-skip"]);
    assert!(r.success, "hooks list after the error: {}", r.stderr);
    assert!(
        r.stdout.contains("pending"),
        "the skipped hook must remain pending after the HOOK-107 error: {}",
        r.stdout
    );
}

// ---------------------------------------------------------------------------
// HOOK-108: the HOOK-107 accounting on item targets.
// ---------------------------------------------------------------------------

/// The skipped count for an item target is a real count across every item the
/// ref matched: two items with one install hook each report `2 hook(s)`.
#[test]
fn hooks_run_item_glob_counts_every_skipped_item_hook() {
    // spec: HOOK-108 CLI-194
    let sb = Sandbox::new("item-count");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[items]]\n",
            "kind = \"skill\"\n",
            "name = \"alpha\"\n",
            "path = \"skills/alpha\"\n",
            "install = \"touch alpha-ran.sentinel\"\n",
            "\n",
            "[[items]]\n",
            "kind = \"skill\"\n",
            "name = \"beta\"\n",
            "path = \"skills/beta\"\n",
            "install = \"touch beta-ran.sentinel\"\n",
        ),
    );
    sb.write_and_commit("skills/alpha/SKILL.md", "---\ndescription: a\n---\n# a\n");
    sb.write_and_commit("skills/beta/SKILL.md", "---\ndescription: b\n---\n# b\n");

    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);
    // Plain (non-TTY) learn: the install hooks are recorded as SKIPPED
    // (ran_at = None, HOOK-110), not run, so they are still pending for the
    // `hooks run` below (an item hook already RUN, e.g. via
    // `--accept-hooks=install,update,uninstall`, would now be filtered out --
    // that is exactly what HOOK-110 fixes).
    let r = sb.mind(&["learn", "alpha"]);
    assert!(r.success, "learn alpha: {}", r.stderr);
    let r = sb.mind(&["learn", "beta"]);
    assert!(r.success, "learn beta: {}", r.stderr);

    let r = sb.mind(&["hooks", "run", "--event", "install", "item-count#*"]);
    assert!(
        !r.success,
        "both items had a hook and neither could be consented to: {}\n{}",
        r.stdout, r.stderr
    );
    assert!(
        r.stderr.contains("2 hook(s) had work to do"),
        "the count must accumulate across every matched item: {}",
        r.stderr
    );
}

/// End-to-end companion to the multi-SOURCE remedy test: a glob matching TWO
/// ITEMS, each with a pending install hook, must name BOTH resolved item
/// identities in the `HooksNotRun` remedy and must NOT synthesize a single
/// "re-run unattended with: mind hooks run <target> ..." command from the glob
/// (there is no one target that covers both). This is the item-side analog of
/// `hooks_run_glob_matching_several_sources_lists_names_not_one_command`, which
/// the source path had but the item path did not.
#[test]
fn hooks_run_item_glob_matching_several_items_lists_names_not_one_command() {
    // spec: HOOK-106 HOOK-107 HOOK-108
    let sb = Sandbox::new("item-multi");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[items]]\n",
            "kind = \"skill\"\n",
            "name = \"alpha\"\n",
            "path = \"skills/alpha\"\n",
            "install = \"touch alpha-ran.sentinel\"\n",
            "\n",
            "[[items]]\n",
            "kind = \"skill\"\n",
            "name = \"beta\"\n",
            "path = \"skills/beta\"\n",
            "install = \"touch beta-ran.sentinel\"\n",
        ),
    );
    sb.write_and_commit("skills/alpha/SKILL.md", "---\ndescription: a\n---\n# a\n");
    sb.write_and_commit("skills/beta/SKILL.md", "---\ndescription: b\n---\n# b\n");

    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);
    let r = sb.mind(&["learn", "alpha"]);
    assert!(r.success, "learn alpha: {}", r.stderr);
    let r = sb.mind(&["learn", "beta"]);
    assert!(r.success, "learn beta: {}", r.stderr);

    let source_identity = format!(
        "local/{}/item-multi",
        sb.base.file_name().unwrap().to_string_lossy()
    );
    let identity_alpha = format!("{source_identity}#skill:alpha");
    let identity_beta = format!("{source_identity}#skill:beta");

    let r = sb.mind(&["hooks", "run", "--event", "install", "item-multi#*"]);
    assert!(
        !r.success,
        "both items had a pending hook: {}\n{}",
        r.stdout, r.stderr
    );
    assert!(
        r.stderr.contains(&identity_alpha) && r.stderr.contains(&identity_beta),
        "the remedy must name every resolved item identity: {}",
        r.stderr
    );
    assert!(
        !r.stderr.contains("mind hooks run item-multi#* --event"),
        "the remedy must never echo the raw '#*' glob back into a \
         command-shaped string: {}",
        r.stderr
    );
    assert!(
        !r.stderr.contains(&format!(
            "mind hooks run {identity_alpha} --event install \
             --accept-hooks=install"
        )) && !r.stderr.contains(&format!(
            "mind hooks run {identity_beta} --event install \
             --accept-hooks=install"
        )),
        "with two items contributing, neither alone is the whole remedy, so the \
         error must not synthesize a single command naming just one: {}",
        r.stderr
    );
    // Each named identity is itself a runnable single-item target: substituting
    // one resolves back to exactly that item (the HOOK-106 promise the multi
    // list defers to the reader).
    let redo = sb.mind(&[
        "hooks",
        "run",
        "--event",
        "install",
        "--accept-hooks=install,update,uninstall",
        &identity_alpha,
    ]);
    assert!(
        redo.success,
        "a single resolved item identity must be runnable as printed: {}\n{}",
        redo.stdout, redo.stderr
    );
}

/// An item target whose item declares no hook for the selected event has
/// nothing to do, so it stays exit 0: `existed` never leaves 0.
#[test]
fn hooks_run_item_with_no_hooks_for_the_event_stays_exit_zero() {
    // spec: HOOK-108 HOOK-102
    let sb = Sandbox::new("item-nowork");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[items]]\n",
            "kind = \"skill\"\n",
            "name = \"plain\"\n",
            "path = \"skills/plain\"\n",
            "install = \"echo installed\"\n",
        ),
    );
    sb.write_and_commit(
        "skills/plain/SKILL.md",
        "---\ndescription: plain\n---\n# plain\n",
    );
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);
    let r = sb.mind(&["learn", "plain", "--accept-hooks=install,update,uninstall"]);
    assert!(r.success, "learn: {}", r.stderr);

    // The item declares an install hook but no uninstall hook.
    let r = sb.mind(&["hooks", "run", "--event", "uninstall", "item-nowork#plain"]);
    assert!(
        r.success,
        "no hook for the selected event is nothing to do, so exit 0: {}\n{}",
        r.stdout, r.stderr
    );
    assert!(
        r.stdout.contains("no uninstall hooks declared"),
        "should note the absence for the selected event: {}",
        r.stdout
    );
}

/// `--event build` is outside the HOOK-108 accounting: it re-installs through
/// the transactional path, where a non-TTY build-hook skip is a step of the
/// install and leaves the command at exit 0.
#[test]
fn hooks_run_item_build_skipped_in_non_tty_stays_exit_zero() {
    // spec: HOOK-108 HOOK-103
    let sb = Sandbox::new("item-build-nowork");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[items]]\n",
            "kind = \"tool\"\n",
            "name = \"builder\"\n",
            "path = \"tools/builder\"\n",
            "build = \"touch built.sentinel\"\n",
        ),
    );
    sb.write_and_commit("tools/builder/run.sh", "#!/bin/sh\necho hi\n");
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);
    let r = sb.mind(&["learn", "builder"]);
    assert!(r.success, "learn: {}", r.stderr);

    let r = sb.mind(&[
        "hooks",
        "run",
        "--event",
        "build",
        "item-build-nowork#builder",
    ]);
    assert!(
        r.success,
        "a build-event run is not part of the HOOK-108 accounting and stays \
         exit 0: {}\n{}",
        r.stdout, r.stderr
    );
    assert!(
        !sb.mind_home
            .join("store/tool/builder/built.sentinel")
            .exists(),
        "the build hook itself must still be skipped in a non-TTY run: {}",
        r.stdout
    );
}
