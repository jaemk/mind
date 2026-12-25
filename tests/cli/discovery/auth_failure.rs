use super::*;

#[test]
fn super_source_recursively_melds_listed_sources() {
    // spec: DSC-38, CLI-15
    let tools = Sandbox::named("tools"); // a normal source with items
    let registry = Sandbox::bare("registry"); // curates `tools`, no items of its own
    registry.write_and_commit(
        "mind.toml",
        &format!(
            "[discover]\nsources = [{{ source = \"{}\" }}]\n",
            tools.source_spec()
        ),
    );
    let spec = registry.source_spec();
    let r = registry.mind(&["meld", &spec, "--register-only"]);
    assert!(r.success, "{}", r.stderr);

    // The curated source's items are available...
    let probe = registry.mind(&["probe"]);
    assert!(probe.stdout.contains("skill:review"), "{}", probe.stdout);
    // ...and both sources are registered (the curated one tracks its own upstream).
    let sources = registry.mind(&["recall", "--sources"]);
    assert!(sources.stdout.contains("tools"), "{}", sources.stdout);
    assert!(sources.stdout.contains("registry"), "{}", sources.stdout);
    assert!(registry.mind(&["learn", "review"]).success);
}

#[test]
fn super_source_applies_nested_alias() {
    // spec: DSC-39
    let tools = Sandbox::named("tools");
    let registry = Sandbox::bare("registry");
    registry.write_and_commit(
        "mind.toml",
        &format!(
            "[discover]\nsources = [{{ source = \"{}\", namespace = \"tl\" }}]\n",
            tools.source_spec()
        ),
    );
    let spec = registry.source_spec();
    assert!(registry.mind(&["meld", &spec, "--register-only"]).success);

    let probe = registry.mind(&["probe"]);
    assert!(probe.stdout.contains("skill:tl:review"), "{}", probe.stdout);
}

#[test]
fn on_auth_failure_field_accepted_in_super_source() {
    // spec: DSC-68 -- on-auth-failure is a valid field on a nested source entry.
    // No auth failure occurs here (the nested source is a reachable local repo),
    // so the field is simply parsed: the meld must succeed and register the
    // nested source, proving deny_unknown_fields accepts the schema.
    let tools = Sandbox::named("tools");
    let registry = Sandbox::bare("registry");
    registry.write_and_commit(
        "mind.toml",
        &format!(
            "[discover]\nsources = [{{ source = \"{}\", on-auth-failure = {{ action = \"skip\", message = \"Configure credentials: https://example.com/auth\" }} }}]\n",
            tools.source_spec()
        ),
    );
    let spec = registry.source_spec();
    let r = registry.mind(&["meld", &spec, "--register-only"]);
    assert!(
        r.success,
        "meld of a super-source with on-auth-failure must succeed: {}",
        r.stderr
    );
    // The nested source melded normally: its items are available and it is
    // registered (no auth failure, so the policy never fires).
    let probe = registry.mind(&["probe"]);
    assert!(probe.stdout.contains("skill:review"), "{}", probe.stdout);
    let sources = registry.mind(&["recall", "--sources"]);
    assert!(sources.stdout.contains("tools"), "{}", sources.stdout);
}

#[test]
fn on_auth_failure_invalid_action_rejected_in_super_source() {
    // spec: DSC-68 -- an on-auth-failure action that is neither "error" nor
    // "skip" is rejected by serde at mind.toml parse time (AuthFailureAction is
    // a typed enum); the error surfaces as a TOML parse failure at meld time.
    let tools = Sandbox::named("tools");
    let registry = Sandbox::bare("registry");
    registry.write_and_commit(
        "mind.toml",
        &format!(
            "[discover]\nsources = [{{ source = \"{}\", on-auth-failure = {{ action = \"warn\" }} }}]\n",
            tools.source_spec()
        ),
    );
    let spec = registry.source_spec();
    let r = registry.mind(&["meld", &spec, "--register-only"]);
    assert!(
        !r.success,
        "an invalid on-auth-failure action must fail the meld"
    );
    assert!(
        r.stderr.contains("on-auth-failure"),
        "error must explain the invalid action: {}",
        r.stderr
    );
}

#[test]
fn on_auth_failure_skip_continues_meld() {
    // spec: DSC-68, DSC-69
    // A super-source with a nested entry whose clone fails with an auth error and
    // action = "skip": the meld exits zero, the nested source is not registered,
    // a warning is printed to stderr.
    let registry = Sandbox::bare("registry");
    let fake_dir = fake_git_bin_dir(&registry.base);
    let new_path = prepend_path(&fake_dir);

    registry.write_and_commit(
        "mind.toml",
        "[[discover.sources]]\nsource = \"https://example.com/owner/private-repo\"\non-auth-failure = { action = \"skip\" }\n",
    );
    let spec = registry.source_spec();

    // Non-JSON mode: meld succeeds; nested source not registered; warning on stderr.
    let r = registry.mind_env(&["meld", &spec, "--register-only"], &[("PATH", &new_path)]);
    assert!(
        r.success,
        "skip action must not abort meld: stderr={}",
        r.stderr
    );
    let sources = registry.mind(&["recall", "--sources"]);
    assert!(
        !sources.stdout.contains("private-repo"),
        "skipped source must not be registered: {}",
        sources.stdout
    );
    assert!(
        r.stderr.contains("unable to meld source") && r.stderr.contains("skipping"),
        "auth failure warning must appear on stderr: {}",
        r.stderr
    );
}

/// git translates "Authentication failed" (gettext reads `LANGUAGE` first), so
/// `mind` asks for its messages in English. The fake answers in German to any
/// other `LANGUAGE`, as a git with a German catalog does.
#[test]
fn an_auth_failure_is_recognized_when_git_speaks_another_language() {
    // spec: CLI-272 DSC-68 CLI-177
    let registry = Sandbox::bare("registry");
    let bin_dir = fake_git_bin_dir(&registry.base);
    let script = bin_dir.join("git");
    let english = std::fs::read_to_string(&script).unwrap();
    let german = english.replace(
        "echo \"fatal: Authentication failed for '$a'\" >&2",
        "if [ \"$LANGUAGE\" = en ]; then echo \"fatal: Authentication failed for '$a'\" >&2; \
         else echo \"fatal: Authentifizierung fehlgeschlagen für '$a'\" >&2; fi",
    );
    assert_ne!(english, german, "the fake git must have been patched");
    std::fs::write(&script, german).unwrap();
    let new_path = prepend_path(&bin_dir);
    let env = [
        ("PATH", new_path.as_str()),
        ("LANG", "de_DE.UTF-8"),
        ("LANGUAGE", "de"),
    ];

    registry.write_and_commit(
        "mind.toml",
        "[[discover.sources]]\nsource = \"https://example.com/owner/private-repo\"\non-auth-failure = { action = \"skip\" }\n",
    );
    let r = registry.mind_env(&["meld", &registry.source_spec(), "--register-only"], &env);
    assert!(
        r.success && r.stderr.contains("skipping"),
        "the skip action must apply: {}",
        r.stderr
    );

    let r = registry.mind_env(
        &[
            "meld",
            "https://example.com/owner/private-repo",
            "--register-only",
        ],
        &env,
    );
    assert!(!r.success);
    assert!(
        r.stderr.contains("hint: authentication failed"),
        "a direct meld must print the auth hint: {}",
        r.stderr
    );
}

#[test]
fn on_auth_failure_skip_json_output_has_skipped_array() {
    // spec: DSC-68, DSC-69
    // Under --json, a skipped nested source appears in a "skipped" array on the
    // single root object (one JSON output, not multiple).
    let registry = Sandbox::bare("registry");
    let fake_dir = fake_git_bin_dir(&registry.base);
    let new_path = prepend_path(&fake_dir);

    registry.write_and_commit(
        "mind.toml",
        "[[discover.sources]]\nsource = \"https://example.com/owner/private-repo\"\non-auth-failure = { action = \"skip\" }\n",
    );
    let spec = registry.source_spec();

    let r = registry.mind_env(
        &["meld", &spec, "--json", "--register-only"],
        &[("PATH", &new_path)],
    );
    assert!(
        r.success,
        "skip action --json must exit zero: stderr={}",
        r.stderr
    );
    let v = parse_json(&r.stdout);
    assert_eq!(v["action"], "meld", "action field: {}", r.stdout);
    assert_eq!(v["outcome"], "melded", "outcome field: {}", r.stdout);
    let skipped = v["skipped"].as_array().expect("skipped must be an array");
    assert_eq!(skipped.len(), 1, "exactly one skipped entry: {}", r.stdout);
    assert_eq!(
        skipped[0]["reason"], "auth-failure",
        "reason must be auth-failure: {}",
        r.stdout
    );
    assert!(
        skipped[0]["source"]
            .as_str()
            .unwrap_or("")
            .contains("private-repo"),
        "source must name the skipped repo: {}",
        r.stdout
    );
    // Warning goes to stderr even under --json.
    assert!(
        r.stderr.contains("unable to meld source"),
        "warning must appear on stderr under --json too: {}",
        r.stderr
    );
}

#[test]
fn on_auth_failure_error_fails_meld() {
    // spec: DSC-68, DSC-69
    // action = "error": when the nested source clone fails with auth error, meld
    // exits non-zero.
    let registry = Sandbox::bare("registry");
    let fake_dir = fake_git_bin_dir(&registry.base);
    let new_path = prepend_path(&fake_dir);

    registry.write_and_commit(
        "mind.toml",
        "[[discover.sources]]\nsource = \"https://example.com/owner/private-repo\"\non-auth-failure = { action = \"error\" }\n",
    );
    let spec = registry.source_spec();

    let r = registry.mind_env(&["meld", &spec, "--register-only"], &[("PATH", &new_path)]);
    assert!(
        !r.success,
        "error action must cause non-zero exit: stdout={} stderr={}",
        r.stdout, r.stderr
    );
    assert!(
        r.stderr.contains("https://example.com/owner/private-repo")
            && r.stderr.contains("Authentication failed"),
        "the failure must name the nested source and why it failed: {}",
        r.stderr
    );
}

#[test]
fn on_auth_failure_error_prints_message() {
    // spec: DSC-68, DSC-69
    // action = "error" with message: the message and the standard auth-failure
    // line appear on stderr, in both plain and --json modes.
    let registry = Sandbox::bare("registry");
    let fake_dir = fake_git_bin_dir(&registry.base);
    let new_path = prepend_path(&fake_dir);

    registry.write_and_commit(
        "mind.toml",
        "[[discover.sources]]\nsource = \"https://example.com/owner/private-repo\"\non-auth-failure = { action = \"error\", message = \"Configure credentials.\" }\n",
    );
    let spec = registry.source_spec();

    // Plain mode.
    let r = registry.mind_env(&["meld", &spec, "--register-only"], &[("PATH", &new_path)]);
    assert!(!r.success, "error action must fail: {}", r.stderr);
    assert!(
        r.stderr.contains("unable to meld source"),
        "standard auth-failure line must appear: {}",
        r.stderr
    );
    assert!(
        r.stderr.contains("Configure credentials."),
        "curator message must appear on stderr: {}",
        r.stderr
    );

    // JSON mode: the auth-failure warning lines (printed by the meld command
    // before returning the error, DSC-69) still appear on stderr regardless of
    // --json. The final MindError goes to stdout as the CLI-181 envelope.
    let rj = registry.mind_env(
        &["meld", &spec, "--json", "--register-only"],
        &[("PATH", &new_path)],
    );
    assert!(!rj.success, "error action --json must fail: {}", rj.stderr);
    assert!(
        rj.stderr.contains("unable to meld source"),
        "standard auth-failure line must appear under --json: {}",
        rj.stderr
    );
    assert!(
        rj.stderr.contains("Configure credentials."),
        "curator message must appear on stderr under --json: {}",
        rj.stderr
    );
}

#[test]
fn on_auth_failure_error_json_emits_error_envelope() {
    // spec: DSC-68, DSC-69, CLI-181
    // action = "error" with --json: the process exits non-zero and emits the
    // JSON error envelope on stdout. The auth-failure warning is printed to
    // stderr by the meld command before the error is returned (DSC-69), and
    // the final MindError is wrapped in the CLI-181 envelope on stdout.
    let registry = Sandbox::bare("registry");
    let fake_dir = fake_git_bin_dir(&registry.base);
    let new_path = prepend_path(&fake_dir);

    registry.write_and_commit(
        "mind.toml",
        "[[discover.sources]]\nsource = \"https://example.com/owner/private-repo\"\non-auth-failure = { action = \"error\" }\n",
    );
    let spec = registry.source_spec();

    let r = registry.mind_env(
        &["meld", &spec, "--json", "--register-only"],
        &[("PATH", &new_path)],
    );
    assert!(
        !r.success,
        "error action --json must exit non-zero: {}",
        r.stderr
    );
    // The final MindError goes to stdout as a JSON error envelope (CLI-181).
    let v = parse_json(&r.stdout);
    assert_eq!(v["schema"], 1, "schema must be 1: {}", r.stdout);
    assert!(
        v["error"]["kind"].is_string(),
        "error envelope must have a kind: {}",
        r.stdout
    );
    assert!(
        v["error"]["message"]
            .as_str()
            .is_some_and(|s| !s.is_empty()),
        "error envelope must have a non-empty message: {}",
        r.stdout
    );
    // The auth-failure warning (printed before the error is returned) still
    // appears on stderr (DSC-69: always warn to stderr regardless of --json).
    assert!(
        r.stderr.contains("unable to meld source"),
        "auth-failure warning must appear on stderr: {}",
        r.stderr
    );
}

#[test]
fn on_auth_failure_absent_propagates_as_generic_error() {
    // spec: DSC-68
    // When a nested source fails auth and has NO on-auth-failure config, the
    // error propagates as a generic git error (hard failure, non-zero exit).
    // This is distinct from action = "error": no standardized DSC-69 message,
    // just the raw git output.
    let registry = Sandbox::bare("registry");
    let fake_dir = fake_git_bin_dir(&registry.base);
    let new_path = prepend_path(&fake_dir);

    // No on-auth-failure field at all.
    registry.write_and_commit(
        "mind.toml",
        "[[discover.sources]]\nsource = \"https://example.com/owner/unconfigured-private\"\n",
    );
    let spec = registry.source_spec();

    let r = registry.mind_env(&["meld", &spec, "--register-only"], &[("PATH", &new_path)]);
    assert!(
        !r.success,
        "auth failure without on-auth-failure must fail: {}",
        r.stderr
    );
    // The failure is the raw git error, NOT the structured DSC-69 message.
    assert!(
        r.stderr.contains("Authentication failed"),
        "the raw git error must be reported: {}",
        r.stderr
    );
    assert!(
        !r.stderr.contains("unable to meld source"),
        "no structured auth-failure message without on-auth-failure config: {}",
        r.stderr
    );
}

#[test]
fn on_auth_failure_multiple_nested_sources_all_skipped() {
    // spec: DSC-68, DSC-69
    // A super-source with two nested entries that both fail auth with
    // action = "skip": both are skipped, meld exits zero, and under --json
    // the skipped array has two entries.  Uses separate sandbox instances for
    // plain and JSON modes because a successful meld registers the source and
    // a second meld of the same source would hit SourceExists.
    let toml_body = "[[discover.sources]]\nsource = \"https://example.com/owner/private-one\"\non-auth-failure = { action = \"skip\" }\n\n[[discover.sources]]\nsource = \"https://example.com/owner/private-two\"\non-auth-failure = { action = \"skip\" }\n";

    // Plain mode: exit zero, two auth-failure warnings on stderr.
    {
        let registry = Sandbox::bare("registry");
        let fake_dir = fake_git_bin_dir(&registry.base);
        let new_path = prepend_path(&fake_dir);
        registry.write_and_commit("mind.toml", toml_body);
        let spec = registry.source_spec();
        let r = registry.mind_env(&["meld", &spec, "--register-only"], &[("PATH", &new_path)]);
        assert!(
            r.success,
            "two skipped nested sources must not abort meld: {}",
            r.stderr
        );
        assert_eq!(
            r.stderr.matches("unable to meld source").count(),
            2,
            "one warning per skipped source: {}",
            r.stderr
        );
    }

    // JSON mode: skipped array has exactly two entries, each with reason = "auth-failure".
    {
        let registry = Sandbox::bare("registry");
        let fake_dir = fake_git_bin_dir(&registry.base);
        let new_path = prepend_path(&fake_dir);
        registry.write_and_commit("mind.toml", toml_body);
        let spec = registry.source_spec();
        let rj = registry.mind_env(
            &["meld", &spec, "--json", "--register-only"],
            &[("PATH", &new_path)],
        );
        assert!(rj.success, "meld --json must succeed: {}", rj.stderr);
        let v = parse_json(&rj.stdout);
        let skipped = v["skipped"].as_array().expect("skipped must be an array");
        assert_eq!(
            skipped.len(),
            2,
            "two skipped sources must produce two skipped entries: {}",
            rj.stdout
        );
        for entry in skipped {
            assert_eq!(
                entry["reason"], "auth-failure",
                "each entry must have reason auth-failure: {}",
                rj.stdout
            );
        }
    }
}

#[test]
fn on_auth_failure_skip_during_sync_rewalk() {
    // spec: DSC-68, DSC-69
    // During sync's DSC-57 re-walk, a nested source that was previously skipped
    // (not registered) with action = "skip" is encountered again.  The sync
    // must complete successfully, not fail hard.  This exercises the bug path
    // where the sync re-walk loop did not carry on_auth_failure and let errors
    // propagate via `?`.
    let registry = Sandbox::bare("registry");
    let fake_dir = fake_git_bin_dir(&registry.base);
    let new_path = prepend_path(&fake_dir);

    registry.write_and_commit(
        "mind.toml",
        "[[discover.sources]]\nsource = \"https://example.com/owner/private-repo\"\non-auth-failure = { action = \"skip\" }\n",
    );
    let spec = registry.source_spec();

    // Initial meld: registry is registered; private-repo is skipped (auth fail).
    let rm = registry.mind_env(&["meld", &spec, "--register-only"], &[("PATH", &new_path)]);
    assert!(rm.success, "initial meld must succeed: {}", rm.stderr);
    let sources_after_meld = registry.mind(&["recall", "--sources"]).stdout;
    assert!(
        !sources_after_meld.contains("private-repo"),
        "private-repo must not be registered after skipped initial meld: {}",
        sources_after_meld
    );

    // sync: re-walks registry's mind.toml, finds private-repo not registered,
    // tries to meld it, hits auth failure again.  With on-auth-failure = skip,
    // sync must complete rather than failing hard.
    let rs = registry.mind_env(&["sync"], &[("PATH", &new_path)]);
    assert!(
        rs.success,
        "sync must complete when nested auth-failure has action=skip: stderr={}",
        rs.stderr
    );
    // The nested source is still not registered (skip, not absorbed).
    let sources_after_sync = registry.mind(&["recall", "--sources"]).stdout;
    assert!(
        !sources_after_sync.contains("private-repo"),
        "skipped source must remain unregistered after sync: {}",
        sources_after_sync
    );
    // The warning still appears on stderr.
    assert!(
        rs.stderr.contains("unable to meld source") && rs.stderr.contains("skipping"),
        "auth-failure skip warning must appear on stderr during sync: {}",
        rs.stderr
    );
}

#[test]
fn on_auth_failure_skip_sync_json_has_skipped_array() {
    // spec: DSC-68, DSC-69
    // Under sync --json, a skipped nested source (auth-fail, action=skip)
    // discovered during the re-walk appears in the "skipped" array of the
    // sync result object.
    let registry = Sandbox::bare("registry");
    let fake_dir = fake_git_bin_dir(&registry.base);
    let new_path = prepend_path(&fake_dir);

    registry.write_and_commit(
        "mind.toml",
        "[[discover.sources]]\nsource = \"https://example.com/owner/private-repo\"\non-auth-failure = { action = \"skip\" }\n",
    );
    let spec = registry.source_spec();

    // Initial meld (non-JSON): establishes registry; private-repo is skipped.
    let rm = registry.mind_env(&["meld", &spec, "--register-only"], &[("PATH", &new_path)]);
    assert!(rm.success, "initial meld must succeed: {}", rm.stderr);

    // sync --json: skipped entry from the re-walk appears in the result.
    let rs = registry.mind_env(&["sync", "--json"], &[("PATH", &new_path)]);
    assert!(
        rs.success,
        "sync --json must exit zero with skip: {}",
        rs.stderr
    );
    let v = parse_json(&rs.stdout);
    assert_eq!(v["action"], "sync", "action field: {}", rs.stdout);
    assert_eq!(v["outcome"], "synced", "outcome field: {}", rs.stdout);
    let skipped = v["skipped"].as_array().expect("skipped must be an array");
    assert_eq!(
        skipped.len(),
        1,
        "one skipped entry in sync result: {}",
        rs.stdout
    );
    assert_eq!(
        skipped[0]["reason"], "auth-failure",
        "reason must be auth-failure: {}",
        rs.stdout
    );
    assert!(
        skipped[0]["source"]
            .as_str()
            .unwrap_or("")
            .contains("private-repo"),
        "source must name the skipped repo: {}",
        rs.stdout
    );
    // Warning still on stderr under --json.
    assert!(
        rs.stderr.contains("unable to meld source"),
        "auth-failure warning must appear on stderr under sync --json: {}",
        rs.stderr
    );
}

#[test]
fn on_auth_failure_descendant_failure_propagates() {
    // spec: DSC-70
    // T declares A with on-auth-failure=skip; A declares B (no on-auth-failure).
    // When B fails auth, the failure must propagate as a hard error from T's meld;
    // T's skip policy for A must not fire because A itself cloned successfully.
    let a = Sandbox::bare("source_a");
    a.write_and_commit(
        "mind.toml",
        "[[discover.sources]]\nsource = \"https://example.com/owner/private-b\"\n",
    );
    let a_spec = a.source_spec();

    let t = Sandbox::bare("super_t");
    let toml = format!(
        "[[discover.sources]]\nsource = \"{a_spec}\"\non-auth-failure = {{ action = \"skip\" }}\n"
    );
    t.write_and_commit("mind.toml", &toml);
    let t_spec = t.source_spec();

    let fake_dir = fake_git_bin_dir(&t.base);
    let new_path = prepend_path(&fake_dir);

    let r = t.mind_env(
        &["meld", &t_spec, "--register-only"],
        &[("PATH", &new_path)],
    );

    // B's auth failure propagates as a hard error; A's skip policy in T must not suppress it.
    assert!(
        !r.success,
        "B's auth failure must exit non-zero, not be absorbed by A's on-auth-failure: stderr={}",
        r.stderr
    );
    // The DSC-69 "unable to meld source" line must not appear: that would mean T
    // misattributed B's failure to A and incorrectly applied A's skip policy.
    assert!(
        !r.stderr.contains("unable to meld source"),
        "B's failure must not be reported as A's auth failure: {}",
        r.stderr
    );
    // A is not persisted: the meld failed before registry.save() was reached.
    let sources = t.mind(&["recall", "--sources"]);
    assert!(
        !sources.stdout.contains("source_a"),
        "A must not remain registered after the failed meld: {}",
        sources.stdout
    );
}

#[test]
fn on_auth_failure_descendant_failure_propagates_during_sync() {
    // spec: DSC-70
    // The same scoping that prevents T's skip-on-A from absorbing B's auth
    // failure at meld time must also hold during sync's re-walk.
    //
    // Setup: T declares A with on-auth-failure=skip. A initially has no
    // mind.toml (so the first meld of T succeeds cleanly). After meld, A is
    // updated to declare B via https:// with no on-auth-failure. The next sync
    // re-walks A's mind.toml, finds B unregistered, attempts to clone B via
    // https://, and hits the fake-git auth failure. Because A is already in the
    // registry (it cloned OK), the code knows the failure came from a descendant
    // and must propagate it hard -- T's skip policy for A must not absorb it.
    let a = Sandbox::bare("source_a");
    // A starts without mind.toml so the initial meld has no nested sources to clone.
    let a_spec = a.source_spec();

    let t = Sandbox::bare("super_t");
    let toml = format!(
        "[[discover.sources]]\nsource = \"{a_spec}\"\non-auth-failure = {{ action = \"skip\" }}\n"
    );
    t.write_and_commit("mind.toml", &toml);
    let t_spec = t.source_spec();

    // Initial meld without fake git: A is a local path with no nested sources;
    // T and A are both registered successfully.
    let rm = t.mind(&["meld", &t_spec, "--register-only"]);
    assert!(rm.success, "initial meld must succeed: {}", rm.stderr);
    let sources_after_meld = t.mind(&["recall", "--sources"]).stdout;
    assert!(
        sources_after_meld.contains("source_a"),
        "A must be registered after meld: {}",
        sources_after_meld
    );

    // Now update A to declare B via https:// with no on-auth-failure.
    // Because A is a linked source (local path, no pin), sync reads its live
    // working tree, so this change is picked up without re-melding.
    a.write_and_commit(
        "mind.toml",
        "[[discover.sources]]\nsource = \"https://example.com/owner/private-b\"\n",
    );

    // Sync with the fake git binary: when the re-walk finds B (https://) unregistered
    // and tries to clone it, the fake git exits 128 (auth failure).
    let fake_dir = fake_git_bin_dir(&t.base);
    let new_path = prepend_path(&fake_dir);

    let rs = t.mind_env(&["sync"], &[("PATH", &new_path)]);

    // B's auth failure must propagate as a hard error; T's skip for A must not
    // absorb it because A itself is already in the registry (it cloned OK).
    assert!(
        !rs.success,
        "B's auth failure during sync re-walk must exit non-zero: stderr={}",
        rs.stderr
    );
    // The "unable to meld source" line must NOT appear: that line is only
    // printed when on-auth-failure is present, which it is not for B's entry.
    // Its presence would indicate the sync incorrectly applied T's skip for A
    // to B's failure.
    assert!(
        !rs.stderr.contains("unable to meld source"),
        "B's failure must not be attributed to A via the DSC-69 message: {}",
        rs.stderr
    );
}

#[test]
fn on_auth_failure_descendant_failure_propagates_during_sync_with_error_action() {
    // spec: DSC-70
    // Same descendant-scoping as on_auth_failure_descendant_failure_propagates_during_sync,
    // but T declares A with action = "error" (with a distinctive message) instead
    // of "skip". B (A's descendant, no policy) failing auth during the sync
    // re-walk must propagate hard -- and crucially A's "error" policy must not
    // fire, because A itself cloned fine. If A's policy were misapplied to B, the
    // DSC-69 lines (including A's message) would be printed; they must not be.
    let a = Sandbox::bare("source_a");
    let a_spec = a.source_spec();

    let t = Sandbox::bare("super_t");
    let toml = format!(
        "[[discover.sources]]\nsource = \"{a_spec}\"\non-auth-failure = {{ action = \"error\", message = \"A-LEVEL-CREDS-HINT\" }}\n"
    );
    t.write_and_commit("mind.toml", &toml);
    let t_spec = t.source_spec();

    // Initial meld without fake git: A is a local path with no nested sources.
    let rm = t.mind(&["meld", &t_spec, "--register-only"]);
    assert!(rm.success, "initial meld must succeed: {}", rm.stderr);
    assert!(
        t.mind(&["recall", "--sources"]).stdout.contains("source_a"),
        "A must be registered after meld"
    );

    // A now declares B via https:// with no on-auth-failure of its own.
    a.write_and_commit(
        "mind.toml",
        "[[discover.sources]]\nsource = \"https://example.com/owner/private-b\"\n",
    );

    let fake_dir = fake_git_bin_dir(&t.base);
    let new_path = prepend_path(&fake_dir);
    let rs = t.mind_env(&["sync"], &[("PATH", &new_path)]);

    // B's auth failure propagates as a hard error even though A's policy is
    // "error" rather than "skip": the outcome is non-zero either way, but the
    // failure must travel via B's generic error path, not A's policy.
    assert!(
        !rs.success,
        "B's auth failure during sync re-walk must exit non-zero with A's error action: stderr={}",
        rs.stderr
    );
    // A's policy must not fire for B: neither the DSC-69 line nor A's message.
    assert!(
        !rs.stderr.contains("unable to meld source"),
        "B's failure must not be reported via A's DSC-69 auth-failure line: {}",
        rs.stderr
    );
    assert!(
        !rs.stderr.contains("A-LEVEL-CREDS-HINT"),
        "A's curator message must not be printed for B's descendant failure: {}",
        rs.stderr
    );
}

#[test]
fn on_auth_failure_descendant_failure_during_sync_json_is_well_formed() {
    // spec: DSC-70
    // Under sync --json, a descendant (B) auth failure that must propagate hard
    // (it is not absorbed by A's skip policy) still exits non-zero, and the JSON
    // channel stays well-formed: no partial success object is emitted on stdout,
    // mirroring the meld error --json contract (stdout empty, diagnostics on
    // stderr).
    let a = Sandbox::bare("source_a");
    let a_spec = a.source_spec();

    let t = Sandbox::bare("super_t");
    let toml = format!(
        "[[discover.sources]]\nsource = \"{a_spec}\"\non-auth-failure = {{ action = \"skip\" }}\n"
    );
    t.write_and_commit("mind.toml", &toml);
    let t_spec = t.source_spec();

    let rm = t.mind(&["meld", &t_spec, "--register-only"]);
    assert!(rm.success, "initial meld must succeed: {}", rm.stderr);

    a.write_and_commit(
        "mind.toml",
        "[[discover.sources]]\nsource = \"https://example.com/owner/private-b\"\n",
    );

    let fake_dir = fake_git_bin_dir(&t.base);
    let new_path = prepend_path(&fake_dir);
    let rs = t.mind_env(&["sync", "--json"], &[("PATH", &new_path)]);

    assert!(
        !rs.success,
        "descendant failure under sync --json must exit non-zero: stderr={}",
        rs.stderr
    );
    // The error path must not emit a partial JSON success object on stdout; if
    // anything is emitted it must still be valid JSON.
    let out = rs.stdout.trim();
    if !out.is_empty() {
        let _: serde_json::Value =
            serde_json::from_str(out).expect("any sync --json stdout must be well-formed JSON");
    }
    // B's failure must not be misattributed to A's skip policy.
    assert!(
        !rs.stderr.contains("unable to meld source"),
        "B's failure must not be reported via A's DSC-69 auth-failure line: {}",
        rs.stderr
    );
}
