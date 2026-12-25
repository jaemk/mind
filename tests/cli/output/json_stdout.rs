use super::*;

#[test]
fn meld_json_stdout_is_only_the_result_object_when_a_hook_is_skipped() {
    // spec: CLI-217 HOOK-22
    // The HOOK-22 skip note is printed from `run_install_hooks`, which runs
    // BEFORE `meld` emits its CLI-153 result object, and this harness is never a
    // TTY so the note always fires. On stdout it left `mind meld --json` emitting
    // prose followed by an object, which no consumer can parse. The note routes
    // through `render::note`, so under `--json` it lands on stderr instead -- and
    // it is still emitted, since a source whose tooling was not built is exactly
    // what a machine caller needs to hear about.
    let sb = sandbox_with_declared_hook("agents", "touch hookran");
    let r = sb.mind(&["meld", &sb.source_spec(), "--json", "--register-only"]);
    assert!(r.success, "meld --json: {} {}", r.stdout, r.stderr);
    serde_json::from_str::<serde_json::Value>(r.stdout.trim()).unwrap_or_else(|e| {
        panic!(
            "stdout under --json must parse as a single JSON document ({e}): {:?}",
            r.stdout
        )
    });
    assert!(
        r.stderr.contains("note: skipped install hook"),
        "the skip note must still be reported, on stderr: {}",
        r.stderr
    );
}

#[test]
fn learn_json_stdout_is_only_the_result_object_when_an_item_hook_is_skipped() {
    // spec: CLI-217 HOOK-81
    // The same shape one level down: a per-item install hook's non-TTY skip note
    // is printed by `install.rs` in the middle of `learn`, ahead of learn's own
    // JSON result.
    let sb = Sandbox::named("agents");
    sb.write_and_commit(
        "mind.toml",
        "[[items]]\nkind = \"skill\"\nname = \"review\"\npath = \"skills/review\"\n\
         install = \"touch itemhookran\"\n",
    );
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success,
        "meld"
    );

    let r = sb.mind(&["learn", "review", "--json"]);
    assert!(r.success, "learn --json: {} {}", r.stdout, r.stderr);
    serde_json::from_str::<serde_json::Value>(r.stdout.trim()).unwrap_or_else(|e| {
        panic!(
            "stdout under --json must parse as a single JSON document ({e}): {:?}",
            r.stdout
        )
    });
    assert!(
        r.stderr
            .contains("note: skipped install hook for skill:review"),
        "the per-item skip note must still be reported, on stderr: {}",
        r.stderr
    );
}

#[test]
fn json_does_not_swallow_the_stdout_of_verbs_whose_output_is_not_json() {
    // spec: CLI-217
    // CLI-217 reserves stdout under `--json` by pointing the process's fd 1 at
    // stderr for the whole run (main.rs's `json_reserves_stdout` decides which
    // verbs that applies to). The failure mode of that mechanism is the mirror
    // image of the leak it closes: a verb whose stdout payload is NOT a JSON
    // document would have its output silently redirected into stderr, so
    // `mind --json completions bash > mind.bash` would write an empty file.
    // `--json` is a global flag, so this is reachable by accident (an alias, a
    // wrapper script that always passes it), and it fails quietly.
    //
    // `dump` is the third such verb and has its own coverage
    // (dump_suite.rs::dump_json_flag_prints_stderr_note, DUMP-9).
    let sb = Sandbox::new();

    let comp = sb.mind(&["--json", "completions", "bash"]);
    assert!(comp.success, "completions --json: {}", comp.stderr);
    assert!(
        comp.stdout.contains("mind"),
        "the completion script must still go to STDOUT under --json: stdout={:?} stderr={:?}",
        comp.stdout,
        comp.stderr
    );

    let man = sb.mind(&["--json", "man"]);
    assert!(man.success, "man --json: {}", man.stderr);
    assert!(
        man.stdout.contains(".TH"),
        "the roff page must still go to STDOUT under --json: stdout={:?} stderr={:?}",
        man.stdout,
        man.stderr
    );
}

#[test]
fn json_stdout_is_exactly_one_document_across_the_verb_surface() {
    // spec: CLI-217 CLI-153
    // CLI-217 is a property of `--json`, not of one verb, and the change that
    // introduced it converted seven sites found by inspection. This walks the
    // whole mutating/reporting surface in one ordinary lifecycle so a verb that
    // was never looked at cannot leak prose (or a second object) onto stdout
    // unnoticed. It is a floor, not a substitute for the adverse-condition
    // tests around it: it exercises only the happy path of each verb, which is
    // exactly the path least likely to print an aside.
    let sb = Sandbox::new();
    let spec = sb.source_spec();
    let lobe = sb.base.join("extra-lobe");
    std::fs::create_dir_all(&lobe).unwrap();
    let lobe_str = lobe.to_string_lossy().into_owned();

    let steps: Vec<Vec<&str>> = vec![
        vec!["meld", &spec, "--register-only", "--json"],
        vec!["meld", &spec, "--register-only", "--json"], // the already-melded (remeld) branch
        vec!["recall", "--json"],
        vec!["recall", "--sources", "--json"],
        vec!["probe", "--json", "--no-tui"],
        vec!["learn", "review", "--json"],
        vec!["learn", "review", "--json"], // the up-to-date branch
        vec!["introspect", "--json"],
        vec!["sync", "--json"],
        vec!["upgrade", "--json", "--yes"],
        vec!["config", "lobes", "add", "--json", &lobe_str],
        vec!["config", "lobes", "remove", "--json", &lobe_str],
        vec!["forget", "review", "--json", "--yes"],
        vec!["unmeld", "agents", "--json", "--yes"],
    ];

    let mut silent: Vec<String> = Vec::new();
    for args in steps {
        let r = sb.mind(&args);
        let body = r.stdout.trim();
        if body.is_empty() {
            silent.push(args.join(" "));
            continue;
        }
        serde_json::from_str::<serde_json::Value>(body).unwrap_or_else(|e| {
            panic!(
                "`mind {}` must leave stdout as exactly one JSON document ({e}); \
                 anything else belongs on stderr (CLI-217):\nstdout={:?}\nstderr={:?}",
                args.join(" "),
                r.stdout,
                r.stderr
            )
        });
    }
    // No invocation above may answer with silence. The last holdout was the
    // second `meld <spec> --json` (re-melding a source that still has items to
    // install, without `--yes`): `remeld`'s `!link_only` block returned as soon
    // as `install_source_items` had run, so its own `already-melded` object was
    // never reached. Zero documents is not the CLI-217 corruption mode, but it
    // left a CLI-153 mutating verb telling a machine caller nothing at all.
    // spec: CLI-153
    assert!(
        silent.is_empty(),
        "every --json invocation must answer with a document; these wrote \
         nothing to stdout: {silent:?}"
    );
}

#[test]
fn unmeld_json_stdout_is_only_the_result_object_when_an_uninstall_hook_is_skipped() {
    // spec: CLI-217 HOOK-54
    // The third converted `render::note` site (`run_uninstall_hooks`). It runs
    // in `unmeld_one` BEFORE the source is dropped and BEFORE the CLI-153
    // result object is printed, so under `--json` a bare `println!` here put
    // prose ahead of the object exactly as the meld and learn paths did. Only
    // those two paths had tests, which is why this one had to be checked
    // separately rather than inferred from them.
    let sb = Sandbox::named("agents");
    sb.write_and_commit(
        "mind.toml",
        "[[hooks]]\nname = \"cleanup\"\nrun = \"echo clean\"\nevent = \"uninstall\"\n",
    );
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success,
        "meld"
    );

    let r = sb.mind(&["unmeld", "agents", "--json", "--yes"]);
    assert!(r.success, "unmeld --json: {} {}", r.stdout, r.stderr);
    serde_json::from_str::<serde_json::Value>(r.stdout.trim()).unwrap_or_else(|e| {
        panic!(
            "stdout under --json must parse as a single JSON document ({e}): {:?}",
            r.stdout
        )
    });
    assert!(
        r.stderr.contains("note: skipped uninstall hook 'cleanup'"),
        "the uninstall-hook skip note must still be reported, on stderr: {}",
        r.stderr
    );
}

#[test]
fn hook_skip_notes_stay_on_stdout_in_text_mode() {
    // spec: CLI-217 HOOK-22 HOOK-54
    // CLI-217 routes these notes; it does not move them. In text mode they are
    // "byte for byte what a `println!` would have written", i.e. STDOUT. Every
    // other test of the conversion asserts the `--json` half (the note is on
    // stderr) or accepts either stream, so all of them would still pass if
    // `render::note` unconditionally wrote to stderr -- which would silently
    // move a routine, expected line out of the output a user pipes and reads.
    // Both converted hook sites are checked here, in one run each.
    let src = sandbox_with_declared_hook("agents", "touch hookran");
    let meld = src.mind(&["meld", &src.source_spec(), "--register-only"]);
    assert!(meld.success, "meld: {} {}", meld.stdout, meld.stderr);
    assert!(
        meld.stdout.contains("note: skipped install hook "),
        "the install-hook skip note belongs on STDOUT in text mode: stdout={} stderr={}",
        meld.stdout,
        meld.stderr
    );

    let un = Sandbox::named("agents");
    un.write_and_commit(
        "mind.toml",
        "[[hooks]]\nname = \"cleanup\"\nrun = \"echo clean\"\nevent = \"uninstall\"\n",
    );
    assert!(
        un.mind(&["meld", &un.source_spec(), "--register-only"])
            .success,
        "meld"
    );
    let r = un.mind(&["unmeld", "agents", "--yes"]);
    assert!(r.success, "unmeld: {} {}", r.stdout, r.stderr);
    assert!(
        r.stdout.contains("note: skipped uninstall hook 'cleanup'"),
        "the uninstall-hook skip note belongs on STDOUT in text mode: stdout={} stderr={}",
        r.stdout,
        r.stderr
    );
}

#[test]
fn item_hook_skip_note_stays_on_stdout_in_text_mode() {
    // spec: CLI-217 HOOK-81
    // The `install.rs` half of the same rule: the per-item install-hook skip
    // note. Same reason as above -- the `--json` test for this site asserts
    // stderr, so nothing pinned the text-mode stream.
    let sb = Sandbox::named("agents");
    sb.write_and_commit(
        "mind.toml",
        "[[items]]\nkind = \"skill\"\nname = \"review\"\npath = \"skills/review\"\n\
         install = \"touch itemhookran\"\n",
    );
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success,
        "meld"
    );
    let r = sb.mind(&["learn", "review"]);
    assert!(r.success, "learn: {} {}", r.stdout, r.stderr);
    assert!(
        r.stdout
            .contains("note: skipped install hook for skill:review"),
        "the per-item skip note belongs on STDOUT in text mode: stdout={} stderr={}",
        r.stdout,
        r.stderr
    );
}
