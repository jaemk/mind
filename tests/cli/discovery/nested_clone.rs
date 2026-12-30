use super::*;

// The path fed to a nested entry to force an immediate non-auth clone failure:
// git treats a non-existent local path as a clone error and exits non-zero at
// once, with no network and no auth prompt.
const UNREACHABLE_SOURCE: &str = "/nonexistent/mind-test-source-does-not-exist";

#[test]
fn meld_nested_clone_failure_degrades_gracefully() {
    // spec: DSC-79
    // A super-source with its own items plus one reachable and one unreachable
    // nested entry: the meld succeeds (exit 0), the reachable nested source is
    // registered, the unreachable one is absent, and a warning is on stderr.
    let tools = Sandbox::named("tools");
    let super_src = Sandbox::named("super");
    let toml = format!(
        "[[discover.sources]]\nsource = \"{}\"\n\n[[discover.sources]]\nsource = \"{}\"\n",
        tools.source_spec(),
        UNREACHABLE_SOURCE
    );
    super_src.write_and_commit("mind.toml", &toml);
    let spec = super_src.source_spec();

    let r = super_src.mind(&["meld", &spec, "--register-only"]);
    assert!(
        r.success,
        "a non-auth nested clone failure must not abort the meld: stderr={}",
        r.stderr
    );

    let sources = super_src.mind(&["recall", "--sources"]).stdout;
    assert!(
        sources.contains("tools"),
        "the reachable nested source must remain registered: {sources}"
    );
    assert!(
        sources.contains("super"),
        "the primary super-source must remain registered: {sources}"
    );
    assert!(
        !sources.contains("mind-test-source-does-not-exist"),
        "the unreachable nested source must not be registered: {sources}"
    );
    assert!(
        r.stderr.contains("skipping") && r.stderr.contains("clone"),
        "a clone-failure warning must appear on stderr: {}",
        r.stderr
    );
}

#[test]
fn meld_nested_clone_failure_json_skipped() {
    // spec: DSC-79
    // Under --json, the skipped nested entry appears in the outer result's
    // `skipped[]` array with `reason == "clone-failure"`.
    let tools = Sandbox::named("tools");
    let super_src = Sandbox::named("super");
    let toml = format!(
        "[[discover.sources]]\nsource = \"{}\"\n\n[[discover.sources]]\nsource = \"{}\"\n",
        tools.source_spec(),
        UNREACHABLE_SOURCE
    );
    super_src.write_and_commit("mind.toml", &toml);
    let spec = super_src.source_spec();

    let r = super_src.mind(&["meld", &spec, "--json", "--register-only"]);
    assert!(r.success, "meld --json must exit zero: stderr={}", r.stderr);
    let v = parse_json(&r.stdout);
    let skipped = v["skipped"].as_array().expect("skipped must be an array");
    assert_eq!(
        skipped.len(),
        1,
        "exactly one skipped entry expected: {}",
        r.stdout
    );
    assert_eq!(
        skipped[0]["reason"], "clone-failure",
        "reason must be clone-failure: {}",
        r.stdout
    );
    assert!(
        skipped[0]["source"]
            .as_str()
            .unwrap_or("")
            .contains("mind-test-source-does-not-exist"),
        "the skipped entry must name the unreachable source: {}",
        r.stdout
    );
}

#[test]
fn a_nested_source_that_was_not_a_failed_clone_says_why_it_was_skipped() {
    // spec: DSC-79 CLI-182
    let (refused, broken) = (Sandbox::named("refused"), Sandbox::named("broken"));
    broken.write_and_commit("mind.toml", "[source\n");
    let super_src = Sandbox::named("super");
    let entries: String = [&refused, &broken]
        .iter()
        .map(|s| format!("[[discover.sources]]\nsource = \"{}\"\n", s.source_spec()))
        .collect();
    super_src.write_and_commit("mind.toml", &entries);
    let policy = write_policy(
        &super_src,
        &format!(
            "[sources]\nlock = true\nallow-local = true\nallow = [\"local/{}/*\", \"local/{}/*\"]\n",
            super_src.base_name(),
            broken.base_name()
        ),
    );
    let env = [("MIND_POLICY_FILE", policy.as_str())];
    let spec = super_src.source_spec();
    let reasons = |r: &Run| -> Vec<String> {
        assert!(r.success, "{} {}", r.stdout, r.stderr);
        let doc = parse_json(&r.stdout);
        let skipped = doc["skipped"].as_array().unwrap().iter();
        skipped
            .map(|s| s["reason"].as_str().unwrap().to_string())
            .collect()
    };
    let r = super_src.mind_env(&["meld", &spec, "--json", "--register-only"], &env);
    assert_eq!(reasons(&r), ["source-not-allowed", "toml"]);
    assert!(!r.stderr.contains("clone failed"), "{}", r.stderr);
    let r = super_src.mind_env(&["sync", "--json"], &env);
    assert_eq!(reasons(&r), ["source-not-allowed", "toml"]);
}

#[test]
fn meld_curator_all_nested_fail_hard_fails() {
    // spec: DSC-80
    // A curator-only super-source (no items of its own) whose every nested entry
    // fails to register produces no discoverable items, so the meld hard-fails.
    let super_src = Sandbox::bare("curator");
    let toml = format!("[[discover.sources]]\nsource = \"{UNREACHABLE_SOURCE}\"\n");
    super_src.write_and_commit("mind.toml", &toml);
    let spec = super_src.source_spec();

    let r = super_src.mind(&["meld", &spec, "--register-only"]);
    assert!(
        !r.success,
        "a curator with zero own items and all nested sources failing must hard-fail: stdout={} stderr={}",
        r.stdout, r.stderr
    );
    assert!(
        r.stderr.contains(
            "produced no discoverable items: it has no items of its own \
             and every nested source failed to register"
        ),
        "the failure must be the all-nested-failed refusal: {}",
        r.stderr
    );
}

#[test]
fn meld_curator_one_nested_succeeds_passes() {
    // spec: DSC-80
    // A curator-only super-source with at least one nested source that registers
    // succeeds even when another nested entry fails to clone.
    let tools = Sandbox::named("tools");
    let super_src = Sandbox::bare("curator");
    let toml = format!(
        "[[discover.sources]]\nsource = \"{}\"\n\n[[discover.sources]]\nsource = \"{}\"\n",
        tools.source_spec(),
        UNREACHABLE_SOURCE
    );
    super_src.write_and_commit("mind.toml", &toml);
    let spec = super_src.source_spec();

    let r = super_src.mind(&["meld", &spec, "--register-only"]);
    assert!(
        r.success,
        "a curator with one nested source registered must succeed: stderr={}",
        r.stderr
    );
    let sources = super_src.mind(&["recall", "--sources"]).stdout;
    assert!(
        sources.contains("curator"),
        "the curator must be registered: {sources}"
    );
    assert!(
        sources.contains("tools"),
        "the reachable nested source must be registered: {sources}"
    );
}

#[test]
fn meld_nested_clone_failure_descendant_propagates() {
    // spec: DSC-79
    // A super-source T declares A (a reachable curator that clones OK). A declares
    // only B (unreachable). B's non-auth clone failure leaves A a curator with no
    // discoverable items, so A's meld hard-fails (DSC-80). Because A itself is
    // already in the registry, that error came from a descendant and must
    // propagate as a hard failure -- it must NOT be silently swallowed as a
    // clone-failure skip of A by T (the DSC-70 scoping applied to DSC-79).
    let a = Sandbox::bare("source_a");
    a.write_and_commit(
        "mind.toml",
        &format!("[[discover.sources]]\nsource = \"{UNREACHABLE_SOURCE}\"\n"),
    );
    let a_spec = a.source_spec();

    // T has its own items so it is not itself a curator-empty case; the only
    // failure in play originates from A's descendant.
    let t = Sandbox::named("super_t");
    t.write_and_commit(
        "mind.toml",
        &format!("[[discover.sources]]\nsource = \"{a_spec}\"\n"),
    );
    let t_spec = t.source_spec();

    let r = t.mind(&["meld", &t_spec, "--register-only"]);
    assert!(
        !r.success,
        "A's descendant failure must propagate as a hard error, not be absorbed as a skip: stderr={}",
        r.stderr
    );
    // A must not be reported as a skipped clone-failure of T: the error is A's own
    // hard failure, arriving after A was already registered.
    assert!(
        !r.stderr.contains("skipping 'source_a'"),
        "A's failure must not be misattributed as a clone-failure skip of A: {}",
        r.stderr
    );
    let sources = t.mind(&["recall", "--sources"]).stdout;
    assert!(
        !sources.contains("source_a"),
        "A must not remain registered after the failed meld: {sources}"
    );
}

#[test]
fn meld_curator_all_nested_fail_error_message() {
    // spec: DSC-80
    // The hard-fail produced by a curator-only source with all nested clone
    // failures must carry the CuratorAllNestedFailed message text, not just
    // any non-zero exit.  A different error (e.g. a bad mind.toml parse)
    // would also produce non-zero exit, so this test pins the exact message.
    let super_src = Sandbox::bare("curator-msg");
    let toml = format!("[[discover.sources]]\nsource = \"{UNREACHABLE_SOURCE}\"\n");
    super_src.write_and_commit("mind.toml", &toml);
    let spec = super_src.source_spec();

    let r = super_src.mind(&["meld", &spec, "--register-only"]);
    assert!(
        !r.success,
        "curator with all nested failing must exit non-zero: stdout={} stderr={}",
        r.stdout, r.stderr
    );
    assert!(
        r.stderr.contains(
            "produced no discoverable items: it has no items of its own \
             and every nested source failed to register"
        ),
        "CuratorAllNestedFailed error message must appear on stderr: {}",
        r.stderr
    );
    assert!(
        r.stderr.contains("curator-msg"),
        "error message must name the super-source: {}",
        r.stderr
    );
}

#[test]
fn meld_non_curator_all_nested_fail_still_succeeds() {
    // spec: DSC-80
    // DSC-80 fires only when the primary has ZERO items of its own.  A source
    // with at least one own item must succeed even when every nested source
    // fails to clone (the curator-empty guard does not apply).
    let super_src = Sandbox::named("non-curator");
    // Add a mind.toml pointing only to an unreachable nested source.
    let toml = format!("[[discover.sources]]\nsource = \"{UNREACHABLE_SOURCE}\"\n");
    super_src.write_and_commit("mind.toml", &toml);
    let spec = super_src.source_spec();

    let r = super_src.mind(&["meld", &spec, "--register-only"]);
    assert!(
        r.success,
        "a source with own items must succeed even when all nested sources fail: stderr={}",
        r.stderr
    );
    // The primary source must still be registered.
    let sources = super_src.mind(&["recall", "--sources"]).stdout;
    assert!(
        sources.contains("non-curator"),
        "primary source must be registered: {sources}"
    );
    // The unreachable source must not be registered.
    assert!(
        !sources.contains("mind-test-source-does-not-exist"),
        "the unreachable nested source must not be registered: {sources}"
    );
    // A clone-failure warning must still be emitted.
    assert!(
        r.stderr.contains("skipping") && r.stderr.contains("clone"),
        "a clone-failure warning must appear even for a non-curator: {}",
        r.stderr
    );
}

#[test]
fn sync_nested_clone_failure_is_skipped() {
    // spec: DSC-79
    // The same non-auth clone-failure skip that applies during meld also applies
    // during sync's DSC-57 re-walk.  Scenario: a super-source is melded without
    // nested sources, then its mind.toml is updated to add an unreachable one.
    // sync re-walks, discovers the new entry, fails to clone it, and must exit
    // zero with a warning rather than hard-failing.
    let super_src = Sandbox::named("rewalk-host");
    let spec = super_src.source_spec();

    // Initial meld: no nested sources, just the super-source itself.
    let r = super_src.mind(&["meld", &spec, "--register-only"]);
    assert!(r.success, "initial meld must succeed: {}", r.stderr);

    // Add an unreachable nested source to the super-source's mind.toml.
    let toml = format!("[[discover.sources]]\nsource = \"{UNREACHABLE_SOURCE}\"\n");
    super_src.write_and_commit("mind.toml", &toml);

    // sync re-walks: encounters the new (unreachable) entry, skips it.
    let rs = super_src.mind(&["sync"]);
    assert!(
        rs.success,
        "sync must exit zero when a newly-listed nested source fails to clone: stderr={}",
        rs.stderr
    );
    // The warning must appear.
    assert!(
        rs.stderr.contains("skipping") && rs.stderr.contains("clone"),
        "a clone-failure warning must appear on stderr during sync re-walk: {}",
        rs.stderr
    );
    // The unreachable source must not have been registered.
    let sources = super_src.mind(&["recall", "--sources"]).stdout;
    assert!(
        !sources.contains("mind-test-source-does-not-exist"),
        "unreachable source must not be registered after sync re-walk: {sources}"
    );
}

#[test]
fn sync_nested_clone_failure_json_has_skipped_entry() {
    // spec: DSC-79
    // Under sync --json, a non-auth clone failure discovered during the
    // DSC-57 re-walk must appear in the result's skipped[] array with
    // reason = "clone-failure".
    let super_src = Sandbox::named("rewalk-json");
    let spec = super_src.source_spec();

    let r = super_src.mind(&["meld", &spec, "--register-only"]);
    assert!(r.success, "initial meld must succeed: {}", r.stderr);

    let toml = format!("[[discover.sources]]\nsource = \"{UNREACHABLE_SOURCE}\"\n");
    super_src.write_and_commit("mind.toml", &toml);

    let rs = super_src.mind(&["sync", "--json"]);
    assert!(
        rs.success,
        "sync --json must exit zero on nested clone failure during re-walk: stderr={}",
        rs.stderr
    );
    let v = parse_json(&rs.stdout);
    assert_eq!(v["action"], "sync", "action field: {}", rs.stdout);
    let skipped = v["skipped"].as_array().expect("skipped must be an array");
    assert_eq!(
        skipped.len(),
        1,
        "exactly one skipped entry expected in sync --json result: {}",
        rs.stdout
    );
    assert_eq!(
        skipped[0]["reason"], "clone-failure",
        "reason must be clone-failure: {}",
        rs.stdout
    );
    assert!(
        skipped[0]["source"]
            .as_str()
            .unwrap_or("")
            .contains("mind-test-source-does-not-exist"),
        "skipped entry must name the unreachable source: {}",
        rs.stdout
    );
}
