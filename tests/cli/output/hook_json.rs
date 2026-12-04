use super::*;

#[test]
fn meld_json_stdout_is_only_the_result_object_when_a_hook_actually_runs() {
    // CLI-217 binds "every line a verb may print", with no exemption for a hook
    // that was consented to. Three sites on this one path wrote to stdout
    // unconditionally:
    //   src/commands/hooks.rs  `println!("running install hook '{}' for {}", ...)`
    //   src/hook/mod.rs      `println!("====== (hook-stdout: {label}) ======")`
    //                    plus `print!("{stdout_str}")` -- the hook's own output
    //   src/hook/mod.rs      the same pair for the hook's stderr, also on stdout
    // `hook::decide` returns `Run` in a non-TTY only when
    // `--accept-hooks=install,update,uninstall` is passed, so this is exactly the
    // unattended/CI invocation the flag exists for, and it is also the one that
    // most wants `--json`. The hook's own stdout is the worst of the three: it
    // is arbitrary text chosen by the SOURCE AUTHOR, so a `--json` consumer's
    // stdout could be made to contain anything at all -- including a forged
    // result envelope. Under `--json` the whole process now runs with fd 1
    // pointed at stderr (main.rs's `json_stdout`), so neither mind's own
    // `println!` nor a child process that inherits stdout can reach it; the one
    // document is written by `main` at the end.
    // spec: CLI-217 HOOK-23
    // The command prints text that does not appear in the command itself:
    // the result document's `hooks` member names the command (HOOK-161), so
    // only the output is a marker for the output.
    let sb = sandbox_with_declared_hook("agents", "printf 'hook-said-%s' this");
    let r = sb.mind(&[
        "meld",
        &sb.source_spec(),
        "--json",
        "--accept-hooks=install,update,uninstall",
    ]);
    assert!(r.success, "meld --json: {} {}", r.stdout, r.stderr);
    serde_json::from_str::<serde_json::Value>(r.stdout.trim()).unwrap_or_else(|e| {
        panic!(
            "stdout under --json must parse as a single JSON document ({e}): {:?}",
            r.stdout
        )
    });
    // The hook DID run, and its output is still shown -- on stderr. Asserting
    // this is what keeps the fix from degenerating into "swallow the hook's
    // output", which would also pass the parse above.
    assert!(
        r.stderr.contains("hook-said-this"),
        "the hook's own output must still be reported, on stderr: {}",
        r.stderr
    );
    assert!(
        !r.stdout.contains("hook-said-this"),
        "source-controlled hook output must never reach --json stdout: {}",
        r.stdout
    );
}

#[test]
fn remeld_json_stdout_is_one_document_when_it_installs_pending_items() {
    // spec: CLI-217 CLI-153 CLI-12
    // `remeld` (the already-melded branch) used to be the one `--json` path that
    // did NOT install silently the way `meld` does: under `--yes` its install
    // called `learn`, which emits its OWN CLI-153 object and returns before
    // remeld's. Register-only
    // first so items are genuinely pending, then re-meld with --yes so that path
    // is taken.
    let sb = Sandbox::new();
    let spec = sb.source_spec();
    assert!(
        sb.mind(&["meld", &spec, "--register-only"]).success,
        "register-only meld"
    );

    let r = sb.mind(&["meld", &spec, "--yes", "--json"]);
    assert!(r.success, "re-meld --json: {} {}", r.stdout, r.stderr);
    let doc: serde_json::Value = serde_json::from_str(r.stdout.trim()).unwrap_or_else(|e| {
        panic!(
            "stdout under --json must parse as a single JSON document ({e}): {:?}",
            r.stdout
        )
    });
    assert_eq!(
        doc["schema"], 1,
        "the one document must be a CLI-153 result envelope: {doc:#}"
    );
    // The one document answers the verb the caller INVOKED. It used to be
    // `learn`'s -- `install_source_items` returned through `learn`'s own
    // `print_json` and `remeld` never reached its `already-melded` object -- so
    // `mind meld --json` reported an action nobody asked for. A re-meld now
    // mirrors the fresh-meld branch (CLI-156): one `meld` object whose
    // `installed` array carries what the install step did.
    assert_eq!(
        doc["action"], "meld",
        "a re-meld must answer with the invoked verb, not the nested one: {doc:#}"
    );
    assert_eq!(
        doc["outcome"], "already-melded",
        "CLI-153's re-meld outcome token: {doc:#}"
    );
    assert!(
        doc["installed"]
            .as_array()
            .is_some_and(|a| a.iter().any(|k| k == "skill:review")),
        "the pending items installed by this call must be listed: {doc:#}"
    );
    assert!(
        sb.claude_home.join("skills/review").exists(),
        "the pending items must actually have been installed: {doc:#}"
    );
}

#[test]
fn remeld_json_answers_a_machine_caller_even_when_it_installs_nothing() {
    // spec: CLI-217 CLI-153 CLI-12
    // The other half of the same defect, and the one that produced ZERO
    // documents rather than two: re-melding a source that still has items to
    // install, WITHOUT `--yes`. `remeld`'s `!link_only` block returned as soon
    // as `install_source_items` had run (in a non-TTY without `--yes` that only
    // prints a note, suppressed under `--json`), so remeld's own object was
    // never reached and `mind meld <melded> --json` answered a machine caller
    // with silence -- from a CLI-153 mutating verb. Nothing was corrupted, which
    // is exactly why no parse-based check caught it.
    let sb = Sandbox::new();
    let spec = sb.source_spec();
    assert!(
        sb.mind(&["meld", &spec, "--register-only"]).success,
        "register-only meld"
    );

    let r = sb.mind(&["meld", &spec, "--json"]);
    assert!(r.success, "re-meld --json: {} {}", r.stdout, r.stderr);
    let doc: serde_json::Value = serde_json::from_str(r.stdout.trim()).unwrap_or_else(|e| {
        panic!(
            "a mutating verb must answer --json with a document, not silence \
             ({e}): stdout={:?} stderr={:?}",
            r.stdout, r.stderr
        )
    });
    assert_eq!(doc["action"], "meld", "{doc:#}");
    assert_eq!(doc["outcome"], "already-melded", "{doc:#}");
    // The items are still PENDING (no --yes), and the count says so rather than
    // the caller having to infer it from an empty `installed`.
    assert!(
        doc["pending_items"].as_u64().is_some_and(|n| n > 0),
        "the un-installed items must be reported as pending (CLI-156's field on \
         the fresh-meld branch): {doc:#}"
    );
    assert!(
        !sb.claude_home.join("skills/review").exists(),
        "nothing may be installed without --yes: {doc:#}"
    );
}

#[test]
fn remeld_json_of_a_curator_emits_one_document_not_two() {
    // CLI-217: "under --json, stdout carries exactly one JSON document and
    // nothing else". `remeld` was the `--json` path with no silent install
    // helper: for a curator with no items of its own it ran
    //     install_curated_sources(...)?;   // -> install_source_items -> learn
    //                                      //    -> learn's own print_json
    //     ...
    //     if out.json { return print_json(already-melded) }   // a SECOND doc
    // (src/commands/meld.rs, `remeld`, the `!link_only` block). `meld`'s fresh-meld
    // branch avoids this by installing silently under `--json` (CLI-156); the re-meld branch has now been given the same
    // treatment, so `mind meld <curator> --yes --json | jq .` no longer trips
    // over a trailing object.
    // spec: CLI-217 CLI-153 CLI-156
    let sb = Sandbox::bare("json-curator");
    nested_repo(&sb.base.join("curated-lib"), "greet");
    let nested_abs = sb.base.join("curated-lib").to_string_lossy().into_owned();
    sb.write_and_commit(
        "mind.toml",
        &format!("[[discover.sources]]\nsource = \"{nested_abs}\"\ninstall = true\n"),
    );
    let spec = sb.source_spec();
    assert!(
        sb.mind(&["meld", &spec, "--register-only"]).success,
        "register-only meld of the curator"
    );

    let r = sb.mind(&["meld", &spec, "--yes", "--json"]);
    assert!(r.success, "re-meld --json: {} {}", r.stdout, r.stderr);
    let doc: serde_json::Value = serde_json::from_str(r.stdout.trim()).unwrap_or_else(|e| {
        panic!(
            "stdout under --json must parse as a single JSON document ({e}): {:?}",
            r.stdout
        )
    });
    // The one document is the CALLER'S verb, and it accounts for the curated
    // install that happened underneath it rather than dropping it on the floor.
    assert_eq!(doc["action"], "meld", "{doc:#}");
    assert_eq!(doc["outcome"], "already-melded", "{doc:#}");
    assert!(
        doc["installed"]
            .as_array()
            .is_some_and(|a| a.iter().any(|k| k == "skill:greet")),
        "the curated chain's install must be reported in meld's object: {doc:#}"
    );
    assert!(
        sb.claude_home.join("skills/greet").exists(),
        "the curated item must actually be installed: {doc:#}"
    );
}
