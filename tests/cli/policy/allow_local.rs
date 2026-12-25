use super::*;

#[test]
fn meld_policy_refused_before_git_clone_no_clone_dir() {
    // spec: POL-36 -- the allow/lock refusal fires before any git network call
    // or directory creation; no clone dir should exist after a refused meld.
    let sb = Sandbox::bare("pol36-no-clone-test");
    let fake_dir = fake_git_bin_dir(&sb.base);
    let new_path = prepend_path(&fake_dir);
    // The lock excludes every external repo.
    let policy = write_policy(&sb, "[sources]\nlock = true\nallow = []\n");
    let r = sb.mind_env(
        &[
            "meld",
            "https://example.com/owner/refused-repo",
            "--register-only",
        ],
        &[("PATH", &new_path), ("MIND_POLICY_FILE", policy.as_str())],
    );
    assert!(!r.success, "locked meld must be refused: {}", r.stdout);
    // The error must name the policy refusal, not a git error.
    assert!(
        r.stderr.contains("not permitted"),
        "stderr must report SourceNotAllowed: {}",
        r.stderr
    );
    // The fake git emits "Authentication failed" on clone; if that appears, the
    // clone ran before the policy check (wrong order).
    assert!(
        !r.stderr.contains("Authentication failed"),
        "git clone must not have run: policy check must fire first: {}",
        r.stderr
    );
    // sources tree for the refused URL must not exist.
    let sources_root = sb.mind_home.join("sources");
    let clone_exists = sources_root.exists()
        && std::fs::read_dir(&sources_root)
            .map(|d| d.count() > 0)
            .unwrap_or(false);
    assert!(
        !clone_exists,
        "no clone directory should exist after a refused meld"
    );
}

#[test]
fn meld_policy_refused_prints_policy_file_hint() {
    // spec: POL-37 -- when SourceNotAllowed is returned, the effective policy
    // file path is printed to stderr as a hint.
    let sb = Sandbox::bare("pol37-hint-test");
    let policy = write_policy(&sb, "[sources]\nlock = true\nallow = []\n");
    let spec = sb.source_spec();
    let r = sb.mind_env(
        &["meld", &spec, "--register-only"],
        &[("MIND_POLICY_FILE", policy.as_str())],
    );
    assert!(!r.success, "locked meld must be refused: {}", r.stdout);
    // The hint line must name the policy file path.
    assert!(
        r.stderr.contains("policy") && r.stderr.contains("policy.toml"),
        "hint must mention the policy file path: {}",
        r.stderr
    );
}

// --- allow-local policy knob (POL-56/POL-57) ---------------------------------

#[test]
fn allow_local_false_refuses_local_path_meld_even_with_permissive_pattern() {
    // spec: POL-56 -- allow-local = false under lock refuses a local-path meld
    // regardless of allow patterns (even one that would otherwise match), leaves
    // no clone dir, and error text names the allow-local = false reason.
    let sb = Sandbox::named("agents");
    let spec = sb.source_spec();
    // The allow pattern would match the local identity, but allow-local = false
    // overrides it.
    let policy = write_policy(
        &sb,
        "[sources]\nlock = true\nallow-local = false\nallow = [\"local/*/*\"]\n",
    );
    let r = sb.mind_env(
        &["meld", &spec, "--register-only"],
        &[("MIND_POLICY_FILE", policy.as_str())],
    );
    assert!(
        !r.success,
        "allow-local = false under lock must refuse a local-path meld: {}",
        r.stdout
    );
    assert!(
        r.stderr.contains("allow-local"),
        "error must name the allow-local = false reason: {}",
        r.stderr
    );
    // The error must be distinct from the generic pattern-miss message.
    assert!(
        !r.stderr
            .contains("not permitted by the managed policy's allowlist"),
        "error must not be the generic SourceNotAllowed message: {}",
        r.stderr
    );
    assert_eq!(source_count(&sb), 0, "registry must be unchanged");
    // No clone dir left on disk.
    let clone_dir = sb
        .mind_home
        .join("sources")
        .join("local")
        .join(sb.base_name())
        .join("agents");
    assert!(
        !clone_dir.exists(),
        "no clone should be left at {}",
        clone_dir.display()
    );
}

#[test]
fn allow_local_false_under_no_lock_does_not_refuse() {
    // spec: POL-56 -- with lock absent or false, allow-local has no effect;
    // the meld proceeds regardless of the allow-local value.
    let sb = Sandbox::named("agents");
    let spec = sb.source_spec();
    let policy = write_policy(&sb, "[sources]\nlock = false\nallow-local = false\n");
    let r = sb.mind_env(
        &["meld", &spec, "--register-only"],
        &[("MIND_POLICY_FILE", policy.as_str())],
    );
    assert!(
        r.success,
        "allow-local = false with lock = false must not refuse: {}",
        r.stderr
    );
    assert_eq!(source_count(&sb), 1, "source should be registered");
}

#[test]
fn allow_local_true_still_requires_allow_pattern_under_lock() {
    // spec: POL-57 -- allow-local = true (explicit or absent default) preserves
    // existing behavior: a local-path meld still requires an allow pattern match
    // when lock = true. A meld that fails the pattern is refused as SourceNotAllowed.
    let sb = Sandbox::named("agents");
    let spec = sb.source_spec();
    let policy = write_policy(
        &sb,
        "[sources]\nlock = true\nallow-local = true\nallow = [\"local/*/other-repo\"]\n",
    );
    let r = sb.mind_env(
        &["meld", &spec, "--register-only"],
        &[("MIND_POLICY_FILE", policy.as_str())],
    );
    assert!(
        !r.success,
        "allow-local = true with lock must still enforce allow patterns: {}",
        r.stdout
    );
    assert!(
        r.stderr.contains("not permitted"),
        "error should be the standard SourceNotAllowed message: {}",
        r.stderr
    );
    assert_eq!(source_count(&sb), 0, "registry must be unchanged");
}

#[test]
fn allow_local_true_default_allows_local_meld_matching_pattern() {
    // spec: POL-57 -- absent allow-local (default true) allows a local-path meld
    // that satisfies the allow pattern under lock.
    let sb = Sandbox::named("agents");
    let spec = sb.source_spec();
    // Pattern matches the local identity local/<base>/agents.
    let policy = write_policy(
        &sb,
        "[sources]\nlock = true\nallow = [\"local/*/agents\"]\n",
    );
    let r = sb.mind_env(
        &["meld", &spec, "--register-only"],
        &[("MIND_POLICY_FILE", policy.as_str())],
    );
    assert!(
        r.success,
        "default allow-local (true) with matching pattern must succeed: {}",
        r.stderr
    );
    assert_eq!(source_count(&sb), 1, "source should be registered");
}

#[test]
fn allow_local_false_refuses_file_url_meld() {
    // spec: POL-56 -- the `file://` spelling of a local source parses to
    // host == "local" (Source::is_local), so allow-local = false under a lock
    // must refuse it exactly as it refuses a bare absolute path. Guards against a
    // regression where the guard only catches the `/`-prefixed spelling and lets
    // the `file://` URL through.
    let sb = Sandbox::named("agents");
    // `file://` + an absolute path yields the canonical `file:///abs/path` URL.
    let spec = format!("file://{}", sb.source_spec());
    // A permissive allow pattern would match the identity, but allow-local = false
    // overrides it.
    let policy = write_policy(
        &sb,
        "[sources]\nlock = true\nallow-local = false\nallow = [\"local/*/*\"]\n",
    );
    let r = sb.mind_env(
        &["meld", &spec, "--register-only"],
        &[("MIND_POLICY_FILE", policy.as_str())],
    );
    assert!(
        !r.success,
        "allow-local = false under lock must refuse a file:// meld: {}",
        r.stdout
    );
    assert!(
        r.stderr.contains("allow-local"),
        "error must name the allow-local = false reason: {}",
        r.stderr
    );
    // Must be LocalMeldForbidden, not the generic pattern-miss error (proves the
    // guard fired on is_local, not that the pattern happened to miss).
    assert!(
        !r.stderr
            .contains("not permitted by the managed policy's allowlist"),
        "error must be LocalMeldForbidden, not the generic SourceNotAllowed: {}",
        r.stderr
    );
    assert_eq!(source_count(&sb), 0, "registry must be unchanged");
}

#[test]
fn allow_local_false_meld_json_error_envelope_has_kind_slug() {
    // spec: POL-56 -- under --json a refused local meld emits the structured
    // error envelope {"schema":1,"error":{"kind":"local-meld-forbidden",...}}
    // with the stable kind slug and the allow-local message, rather than a human
    // string. Mirrors the Phase-1 --json error-envelope tests.
    let sb = Sandbox::named("agents");
    let spec = sb.source_spec();
    let policy = write_policy(
        &sb,
        "[sources]\nlock = true\nallow-local = false\nallow = [\"local/*/*\"]\n",
    );
    let r = sb.mind_env(
        &["--json", "meld", &spec, "--register-only"],
        &[("MIND_POLICY_FILE", policy.as_str())],
    );
    assert!(!r.success, "meld must fail: {}", r.stdout);
    let v = parse_json(&r.stdout);
    assert_eq!(v["schema"], 1, "schema must be 1: {}", r.stdout);
    assert_eq!(
        v["error"]["kind"].as_str(),
        Some("local-meld-forbidden"),
        "kind slug must be local-meld-forbidden: {}",
        r.stdout
    );
    let msg = v["error"]["message"]
        .as_str()
        .expect("error.message must be a string");
    assert!(
        msg.contains("allow-local"),
        "message must name the allow-local reason, not a placeholder: {msg}"
    );
    assert_eq!(source_count(&sb), 0, "registry must be unchanged");
}

#[test]
fn allow_local_false_no_lock_emits_no_allow_local_warning() {
    // spec: POL-56 -- with lock = false the allow-local guard is inert: the meld
    // proceeds and NO allow-local text appears on stderr (the only warning is the
    // unrelated POL-13 advisory allowlist notice). Guards against the guard
    // dropping its `policy.lock()` precondition and warning/refusing with the lock
    // off.
    let sb = Sandbox::named("agents");
    let spec = sb.source_spec();
    let policy = write_policy(&sb, "[sources]\nlock = false\nallow-local = false\n");
    let r = sb.mind_env(
        &["meld", &spec, "--register-only"],
        &[("MIND_POLICY_FILE", policy.as_str())],
    );
    assert!(r.success, "lock = false must not refuse: {}", r.stderr);
    assert!(
        !r.stderr.contains("allow-local"),
        "no allow-local warning must be emitted when lock is false: {}",
        r.stderr
    );
    assert_eq!(source_count(&sb), 1, "source should be registered");
}
