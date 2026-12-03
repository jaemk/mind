use super::*;

// ---------------------------------------------------------------------------
// hooks run -- error: --event build on source target (HOOK-103 / CLI-195)
// ---------------------------------------------------------------------------

/// `hooks run --event build <source>` (no `#`) is rejected immediately.
#[test]
fn hooks_run_build_event_on_source_target_errors() {
    // spec: HOOK-103 CLI-195
    let sb = Sandbox::new("bld-src");
    let r = sb.mind(&["meld", &sb.source_spec()]);
    assert!(r.success, "meld: {}", r.stderr);

    let r = sb.mind(&["hooks", "run", "--event", "build", "bld-src"]);
    assert!(
        !r.success,
        "should fail with build-event-requires-item-target"
    );
    let combined = format!("{}{}", r.stdout, r.stderr);
    assert!(
        combined.contains("build") && combined.contains("item"),
        "error should mention build and item: {combined}"
    );
}

// ---------------------------------------------------------------------------
// hooks run -- source target, install event (HOOK-100 / HOOK-101)
// ---------------------------------------------------------------------------

/// In non-TTY, `hooks run --event install <source>` skips the hook, but
/// because there WAS a hook to run and consent was unavailable for it (not a
/// terminal), the command is now a non-zero exit naming the cause and the
/// exact `--accept-hooks=install,update,uninstall` remedy (HOOK-106/HOOK-107),
/// not a silent exit 0 (U43).
#[test]
fn hooks_run_source_install_skips_in_non_tty() {
    // spec: HOOK-100 HOOK-101 HOOK-106 HOOK-107
    let sb = Sandbox::new("src-skip");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[hooks]]\n",
            "name = \"setup\"\n",
            "run = \"echo setup-ran\"\n",
            "event = \"install\"\n",
        ),
    );
    let r = sb.mind(&["meld", &sb.source_spec()]);
    assert!(r.success, "meld: {}", r.stderr);

    // The registered source identity is `local/<base-name>/src-skip`, not the
    // bare "src-skip" selector typed on the command line.
    let identity = format!(
        "local/{}/src-skip",
        sb.base.file_name().unwrap().to_string_lossy()
    );

    // stdin is null (non-TTY): the hook is skipped, and the run is now an
    // error since it had work to do and consent was unavailable for it.
    let r = sb.mind(&["hooks", "run", "--event", "install", "src-skip"]);
    assert!(
        !r.success,
        "a non-TTY skip with a hook that existed must be a non-zero exit: {}\n{}",
        r.stdout, r.stderr
    );
    let out = r.stdout;
    // Output should note the skip, the cause, and the exact remedy.
    assert!(
        out.contains("skipped"),
        "should mention skip in non-TTY: {out}"
    );
    assert!(
        out.contains("not a terminal"),
        "should name the cause: {out}"
    );
    assert!(
        out.contains(&format!(
            "mind hooks run '{identity}' --event install --accept-hooks=install"
        )),
        "should print the exact copy-pasteable remedy, re-selecting the event \
         the run selected, with the identity shell-quoted (HOOK-106): {out}"
    );
    // The error itself also names the target and the reason.
    assert!(
        r.stderr.contains("skipped for want of consent"),
        "should surface the HooksNotRun error: {}",
        r.stderr
    );
}

/// `hooks run --accept-hooks=install,update,uninstall` actually runs the hook.
#[test]
fn hooks_run_source_install_runs_with_accept_hooks() {
    // spec: HOOK-100 HOOK-101 CLI-195
    let sb = Sandbox::new("src-run");
    // The hook creates a sentinel file relative to the clone dir.
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[hooks]]\n",
            "name = \"write sentinel\"\n",
            "run = \"touch ran.sentinel\"\n",
            "event = \"install\"\n",
        ),
    );
    let r = sb.mind(&["meld", &sb.source_spec()]);
    assert!(r.success, "meld: {}", r.stderr);

    let r = sb.mind(&[
        "hooks",
        "run",
        "--event",
        "install",
        "--accept-hooks=install,update,uninstall",
        "src-run",
    ]);
    assert!(
        r.success,
        "hooks run with skip flag should succeed: {}\n{}",
        r.stdout, r.stderr
    );

    // For a locally-melded source, clone_dir == sb.source (the source repo
    // itself, not a copy under mind_home/sources/). The sentinel is created there.
    let sentinel = sb.source.join("ran.sentinel");
    assert!(
        sentinel.exists(),
        "hook should have created ran.sentinel in the clone dir ({})",
        sb.source.display()
    );
}

// ---------------------------------------------------------------------------
// FORMERLY-LEAKING PROGRESS LINES in `commands/hooks_run.rs`. Two `println!` sites here
// carry no `note:`/`warning:` marker and are not composed with `out.warn()`,
// so the earlier CLI-217 conversion's decidable scope rule -- "any println!
// whose text begins `note:` or `warning:`, or which is composed with
// `out.warn()`" -- did not select them, for the same reason it did not select
// `install.rs`'s `println!("running build hook for {}", ...)` or
// `commands/hooks.rs`'s `println!("running install hook '{}' for {}", ...)`. That
// marker-prefix rule is the reason this class kept shipping.
//
// Neither line was converted. Under `--json` the process runs with fd 1
// pointed at stderr for the whole run (main.rs's `json_stdout`), so no
// `println!` in this file -- or any other -- can reach stdout, and `main`
// writes the single document at the end. Both still require
// `--accept-hooks=install,update,uninstall` to reach without a TTY.
// ---------------------------------------------------------------------------

/// `src/commands/hooks_run.rs:run_source_hooks`'s `println!("running {event} hook
/// '{}' for {}", ...)` (the progress announcement right before a hook actually
/// executes) polluted `--json` stdout when a later hook in the same run failed:
/// the first hook's announcement was already on stdout before the second
/// hook's failure reached main's CLI-181 envelope.
#[test]
fn hooks_run_running_hook_note_is_one_document() {
    // spec: CLI-217 CLI-181
    let sb = Sandbox::new("running-leak");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[hooks]]\n",
            "name = \"first\"\n",
            "run = \"true\"\n",
            "event = \"install\"\n",
            "[[hooks]]\n",
            "name = \"second\"\n",
            "run = \"false\"\n",
            "event = \"install\"\n",
        ),
    );
    let r = sb.mind(&["meld", &sb.source_spec()]);
    assert!(r.success, "meld: {}", r.stderr);

    let r = sb.mind(&[
        "--json",
        "hooks",
        "run",
        "--event",
        "install",
        "--accept-hooks=install,update,uninstall",
        "running-leak",
    ]);
    assert!(
        !r.success,
        "the second hook's failure must still fail the run: {}\n{}",
        r.stdout, r.stderr
    );
    let doc: serde_json::Value = serde_json::from_str(r.stdout.trim()).unwrap_or_else(|e| {
        panic!(
            "stdout under --json must parse as a single JSON document ({e}): {:?}",
            r.stdout
        )
    });
    assert!(
        doc["error"]["kind"].is_string(),
        "the one document is the CLI-181 error envelope: {doc:#}"
    );
    assert!(
        r.stderr.contains("running install hook 'first'"),
        "the announcement must still be emitted, on stderr: {:?}",
        r.stderr
    );
}

/// `src/commands/hooks_run.rs:run_item_build`'s `println!("rebuilding {} via
/// transactional reinstall", ...)` polluted `--json` stdout the same way, when
/// the transactional reinstall that follows it failed.
#[test]
fn hooks_run_build_rebuilding_note_is_one_document() {
    // spec: CLI-217 CLI-181 HOOK-103
    let sb = Sandbox::new("rebuild-leak");
    sb.write_and_commit("skills/widget/SKILL.md", "---\ndescription: d\n---\n# w\n");
    let r = sb.mind(&["meld", &sb.source_spec()]);
    assert!(r.success, "meld: {}", r.stderr);
    let r = sb.mind(&[
        "learn",
        "widget",
        "--accept-hooks=install,update,uninstall",
        "--accept-hooks=build",
    ]);
    assert!(r.success, "learn: {}\n{}", r.stdout, r.stderr);

    // Break the source so the transactional reinstall staging step -- which
    // runs after `run_item_build` has already printed "rebuilding ..." --
    // fails: a `{{ns:}}` reference to a non-existent sibling is a
    // `BadReference` install-time error (NS-28).
    write(
        &sb.source.join("skills/widget/SKILL.md"),
        "---\ndescription: d\n---\n# w\nSee {{ns:does-not-exist}}.\n",
    );
    git(&sb.source, &["add", "-A"]);
    git(&sb.source, &["commit", "-qm", "break reference"]);

    let r = sb.mind(&[
        "--json",
        "hooks",
        "run",
        "--event",
        "build",
        "--accept-hooks=build",
        "rebuild-leak#widget",
    ]);
    assert!(
        !r.success,
        "the rebuild must fail once the item is gone from the source: {}\n{}",
        r.stdout, r.stderr
    );
    serde_json::from_str::<serde_json::Value>(r.stdout.trim()).unwrap_or_else(|e| {
        panic!(
            "stdout under --json must parse as a single JSON document ({e}): {:?}",
            r.stdout
        )
    });
    assert!(
        r.stderr.contains("rebuilding"),
        "the announcement must still be emitted, on stderr: {:?}",
        r.stderr
    );
}

/// After a hook runs at the current commit, re-running without --force skips it.
#[test]
fn hooks_run_source_install_already_ran_not_rerun() {
    // spec: HOOK-101
    let sb = Sandbox::new("src-repeat");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[hooks]]\n",
            "name = \"counter\"\n",
            "run = \"echo RAN >> counter.log\"\n",
            "event = \"install\"\n",
        ),
    );
    let r = sb.mind(&["meld", &sb.source_spec()]);
    assert!(r.success, "meld: {}", r.stderr);

    // First run: hook executes (--accept-hooks).
    let r = sb.mind(&[
        "hooks",
        "run",
        "--event",
        "install",
        "--accept-hooks=install,update,uninstall",
        "src-repeat",
    ]);
    assert!(r.success, "first run: {}\n{}", r.stdout, r.stderr);

    // For a locally-melded source, the hook runs in sb.source (the working tree).
    let log1 = read_log_file(&sb.source.join("counter.log"));
    assert_eq!(log1.len(), 1, "hook should have run exactly once: {log1:?}");

    // Second run without --force: already ran at current commit, should skip.
    let r = sb.mind(&[
        "hooks",
        "run",
        "--event",
        "install",
        "--accept-hooks=install,update,uninstall",
        "src-repeat",
    ]);
    assert!(r.success, "second run: {}\n{}", r.stdout, r.stderr);
    let log2 = read_log_file(&sb.source.join("counter.log"));
    assert_eq!(
        log2.len(),
        1,
        "hook should not have run again (already-ran): {log2:?}"
    );
}

/// `--force` overrides the already-ran guard and reruns the hook.
#[test]
fn hooks_run_source_install_force_reruns_hook() {
    // spec: HOOK-101 CLI-195
    let sb = Sandbox::new("src-force");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[hooks]]\n",
            "name = \"counter\"\n",
            "run = \"echo RAN >> counter.log\"\n",
            "event = \"install\"\n",
        ),
    );
    let r = sb.mind(&["meld", &sb.source_spec()]);
    assert!(r.success, "meld: {}", r.stderr);

    // First run.
    let r = sb.mind(&[
        "hooks",
        "run",
        "--event",
        "install",
        "--accept-hooks=install,update,uninstall",
        "src-force",
    ]);
    assert!(r.success, "first run: {}", r.stderr);

    let log1 = read_log_file(&sb.source.join("counter.log"));
    assert_eq!(log1.len(), 1, "first run count");

    // Second run with --force: should run again.
    let r = sb.mind(&[
        "hooks",
        "run",
        "--event",
        "install",
        "--force",
        "--accept-hooks=install,update,uninstall",
        "src-force",
    ]);
    assert!(r.success, "force re-run: {}\n{}", r.stdout, r.stderr);
    let log2 = read_log_file(&sb.source.join("counter.log"));
    assert_eq!(log2.len(), 2, "--force should cause a second run: {log2:?}");
}

// ---------------------------------------------------------------------------
// hooks run -- source target, uninstall event (HOOK-100)
// ---------------------------------------------------------------------------

/// In non-TTY, `hooks run --event uninstall <source>` skips the hook, and
/// (like the install case) is now a non-zero exit since a hook existed and
/// consent was unavailable for it (HOOK-107).
#[test]
fn hooks_run_source_uninstall_skips_in_non_tty() {
    // spec: HOOK-100 HOOK-107
    let sb = Sandbox::new("src-unskip");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[hooks]]\n",
            "name = \"teardown\"\n",
            "run = \"echo teardown-ran\"\n",
            "event = \"uninstall\"\n",
        ),
    );
    let r = sb.mind(&["meld", &sb.source_spec()]);
    assert!(r.success, "meld: {}", r.stderr);

    let r = sb.mind(&["hooks", "run", "--event", "uninstall", "src-unskip"]);
    assert!(
        !r.success,
        "uninstall non-TTY skip with a hook that existed must be a non-zero exit: {}\n{}",
        r.stdout, r.stderr
    );
    assert!(
        r.stderr.contains("skipped for want of consent"),
        "should surface the HooksNotRun error: {}",
        r.stderr
    );
}

// ---------------------------------------------------------------------------
// hooks run -- source with no hooks (CLI-194)
// ---------------------------------------------------------------------------

/// `hooks run --event install <source>` on a source with no install hooks
/// prints a note and exits 0.
#[test]
fn hooks_run_source_no_hooks_prints_note() {
    // spec: CLI-194 HOOK-100
    let sb = Sandbox::new("no-hook-src");
    let r = sb.mind(&["meld", &sb.source_spec()]);
    assert!(r.success, "meld: {}", r.stderr);

    let r = sb.mind(&["hooks", "run", "--event", "install", "no-hook-src"]);
    assert!(
        r.success,
        "should succeed with no hooks: {}\n{}",
        r.stdout, r.stderr
    );
    assert!(
        r.stdout
            .contains("note: no install hooks declared for source ")
            && r.stdout.contains("/no-hook-src"),
        "should note absence of hooks: {}",
        r.stdout
    );
}
