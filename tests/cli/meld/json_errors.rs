use super::*;

/// `meld --yes --json` must emit exactly ONE top-level JSON object whose
/// `installed` array lists the items that were installed in this call.
/// Multiple JSON documents would break `json.loads`; silent installs would
/// make the meld result indistinguishable from a link-only run.
#[test]
fn meld_json_with_yes_installs_and_emits_single_object() {
    // spec: CLI-156 CLI-153
    let sb = Sandbox::new();
    let spec = sb.source_spec();
    let r = sb.mind(&["--json", "meld", &spec, "--yes"]);
    assert!(
        r.success,
        "meld --yes --json must succeed: stdout={} stderr={}",
        r.stdout, r.stderr
    );
    // stdout must parse as exactly one JSON object (no concatenated documents).
    let v: serde_json::Value = serde_json::from_str(r.stdout.trim()).unwrap_or_else(|e| {
        panic!(
            "meld --yes --json stdout must be one valid JSON object, got error {e}: '{}'",
            r.stdout
        )
    });
    assert_eq!(v["action"], "meld", "action must be 'meld': {v}");
    assert_eq!(v["outcome"], "melded", "outcome must be 'melded': {v}");
    // The fixture has skill:review, agent:dev, rule:style => at least one installed key.
    let installed = v["installed"]
        .as_array()
        .expect("installed must be an array");
    assert!(
        !installed.is_empty(),
        "installed must not be empty when --yes is given: {v}"
    );
}

/// `meld --json` (no `--yes`) on a non-TTY (piped stdin) must not block
/// waiting for a confirmation prompt and must emit exactly ONE JSON object
/// with `pending_items >= 1`.
#[test]
fn meld_json_no_yes_non_tty_emits_single_object_with_pending() {
    // spec: CLI-156
    let sb = Sandbox::new();
    let spec = sb.source_spec();
    // Passing empty stdin ensures this is non-TTY; no --yes so items are pending.
    let r = sb.mind_with_input(&["--json", "meld", &spec], Some(""));
    assert!(
        r.success,
        "meld --json (no --yes) must succeed: stdout={} stderr={}",
        r.stdout, r.stderr
    );
    let v: serde_json::Value = serde_json::from_str(r.stdout.trim()).unwrap_or_else(|e| {
        panic!(
            "meld --json stdout must be one valid JSON object, got error {e}: '{}'",
            r.stdout
        )
    });
    assert_eq!(v["action"], "meld", "action must be 'meld': {v}");
    assert_eq!(v["outcome"], "melded", "outcome must be 'melded': {v}");
    let pending = v["pending_items"].as_u64().unwrap_or(0);
    assert!(
        pending >= 1,
        "pending_items must be >= 1 when items exist but --yes was not given: {v}"
    );
}

// ---- re-learn noop (CLI-157) -------------------------------------------------

fn fake_git_proxy_bin_dir(dir: &Path) -> PathBuf {
    let real_git = String::from_utf8(
        std::process::Command::new("which")
            .arg("git")
            .output()
            .expect("which git")
            .stdout,
    )
    .expect("utf8")
    .trim()
    .to_string();

    let bin_dir = dir.join("fake-git-proxy-bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    let script = format!(
        "#!/bin/sh\nif [ \"$1\" = \"clone\" ]; then\n  for a; do\n    case \"$a\" in\n      https://*)\n        echo \"fatal: unable to access '$a': Received HTTP code 407 from proxy after CONNECT\" >&2\n        exit 128\n        ;;\n    esac\n  done\nfi\nexec \"{real_git}\" \"$@\"\n"
    );
    let script_path = bin_dir.join("git");
    std::fs::write(&script_path, &script).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&script_path, std::fs::Permissions::from_mode(0o755)).unwrap();
    bin_dir
}

#[test]
fn meld_top_level_auth_failure_prints_ssh_hint() {
    // spec: CLI-177 -- auth failure on a direct meld emits SSH/credential hints.
    let sb = Sandbox::bare("auth-hint-test");
    let fake_dir = fake_git_bin_dir(&sb.base);
    let new_path = prepend_path(&fake_dir);
    let r = sb.mind_env(
        &["meld", "https://example.com/owner/private-repo"],
        &[("PATH", &new_path)],
    );
    assert!(!r.success, "meld must fail on auth error: {}", r.stderr);
    assert!(
        r.stderr.contains("git@example.com:owner/private-repo"),
        "auth hint must include the SSH URL: {}",
        r.stderr
    );
    assert!(
        r.stderr.contains("ssh = true"),
        "auth hint must mention `ssh = true` config option: {}",
        r.stderr
    );
    assert!(
        r.stderr.contains("credential helper"),
        "auth hint must mention credential helper: {}",
        r.stderr
    );
}

#[test]
fn meld_top_level_proxy_failure_prints_proxy_hint() {
    // spec: CLI-178 -- 407 proxy error on a direct meld emits HTTPS_PROXY hint.
    let sb = Sandbox::bare("proxy-hint-test");
    let fake_dir = fake_git_proxy_bin_dir(&sb.base);
    let new_path = prepend_path(&fake_dir);
    let r = sb.mind_env(
        &["meld", "https://example.com/owner/repo"],
        &[("PATH", &new_path)],
    );
    assert!(!r.success, "meld must fail on proxy error: {}", r.stderr);
    assert!(
        r.stderr.contains("HTTPS_PROXY"),
        "proxy hint must mention HTTPS_PROXY: {}",
        r.stderr
    );
    assert!(
        r.stderr.contains("http.proxy"),
        "proxy hint must mention http.proxy: {}",
        r.stderr
    );
    // Auth hint must NOT be shown for a proxy failure.
    assert!(
        !r.stderr.contains("credential helper"),
        "auth hint must not appear for a proxy failure: {}",
        r.stderr
    );
}

#[test]
fn meld_top_level_clone_error_leads_with_git_stderr() {
    // spec: CLI-180 -- git's stderr leads the output; the explicitly constructed
    // "  command:" and "  store:" lines are suppressed without --verbose.
    let sb = Sandbox::new();
    let spec = sb.source_spec();
    // Clone a valid local repo but request a branch that does not exist; this
    // exercises the re-clone-at-pin error path (top_level=true).
    let r = sb.mind_env(
        &["meld", &spec, "--follow-branch", "nonexistent-branch"],
        &[("LC_ALL", "C")],
    );
    assert!(!r.success, "meld must fail: {}", r.stderr);
    // Git writes its clone progress line before the missing-branch diagnostic.
    assert!(
        r.stderr.starts_with("Cloning into "),
        "stderr must begin with Git's clone output: {}",
        r.stderr
    );
    assert!(
        r.stderr.contains("fatal: Remote branch nonexistent-branch"),
        "stderr must include Git's missing-branch diagnostic: {}",
        r.stderr
    );
    // Without --verbose the explicitly constructed "  command:" and "  store:"
    // lines must NOT appear (they expose the internal store path).
    assert!(
        !r.stderr.contains("  command: git clone"),
        "explicit command line must be absent without --verbose: {}",
        r.stderr
    );
    assert!(
        !r.stderr.contains("  store:   "),
        "explicit store path line must be absent without --verbose: {}",
        r.stderr
    );
}

#[test]
fn meld_top_level_clone_error_verbose_shows_command_and_store() {
    // spec: CLI-180 -- under --verbose the command line and store path lines appear.
    let sb = Sandbox::new();
    let spec = sb.source_spec();
    let branch = "nonexistent-branch";
    let r = sb.mind_env(
        &["meld", "--verbose", &spec, "--follow-branch", branch],
        &[("LC_ALL", "C")],
    );
    assert!(!r.success, "meld must fail: {}", r.stderr);
    let store = clone_dir_of(&sb, "agents");
    let command = format!(
        "  command: git clone --depth 1 --branch {branch} -- {spec} {}",
        store.display()
    );
    let store_line = format!("  store:   {}", store.display());
    let diagnostic = r.stderr.find("fatal: Remote branch nonexistent-branch");
    let verbose_command = r.stderr.find(&command);
    assert!(
        r.stderr.lines().any(|line| line == command),
        "verbose output must report the failed clone command: {}",
        r.stderr
    );
    assert!(
        r.stderr.lines().any(|line| line == store_line),
        "verbose output must name the clone destination: {}",
        r.stderr
    );
    assert!(
        diagnostic.is_some() && diagnostic < verbose_command,
        "Git's diagnostic must precede the verbose command: {}",
        r.stderr
    );
}

#[test]
fn meld_json_clone_error_message_contains_git_cause() {
    // spec: CLI-184 -- under --json the JSON envelope's `message` field contains
    // the actual git stderr (the real cause) rather than the literal `<no stderr>`.
    let sb = Sandbox::bare("json-git-cause-test");
    let fake_dir = fake_git_bin_dir(&sb.base);
    let new_path = prepend_path(&fake_dir);
    let r = sb.mind_env(
        &["--json", "meld", "https://example.com/owner/repo"],
        &[("PATH", &new_path)],
    );
    assert!(!r.success, "meld must fail: {}", r.stdout);
    // In --json mode the JSON envelope is on stdout; stderr should be empty.
    assert!(
        r.stderr.is_empty(),
        "no stderr output expected in --json mode: {}",
        r.stderr
    );
    let v = parse_json(&r.stdout);
    let msg = v["error"]["message"]
        .as_str()
        .expect("error.message must be a string");
    // The message must include the git failure text (the fake git says "Authentication failed").
    assert!(
        msg.contains("Authentication failed"),
        "message must contain the git error cause, not a placeholder: {msg}"
    );
    // The placeholder must NOT appear.
    assert!(
        !msg.contains("<no stderr>"),
        "message must not contain `<no stderr>` placeholder: {msg}"
    );
}

#[test]
fn meld_human_clone_error_no_no_stderr_literal() {
    // spec: CLI-185 -- in human mode, after git stderr is printed to the
    // terminal, the error trailer shows "(git output above)" not `<no stderr>`.
    let sb = Sandbox::bare("human-no-stderr-literal-test");
    let fake_dir = fake_git_bin_dir(&sb.base);
    let new_path = prepend_path(&fake_dir);
    let r = sb.mind_env(
        &["meld", "https://example.com/owner/repo"],
        &[("PATH", &new_path)],
    );
    assert!(!r.success, "meld must fail: {}", r.stderr);
    assert!(
        !r.stderr.contains("<no stderr>"),
        "the literal `<no stderr>` must not appear in human output: {}",
        r.stderr
    );
    // Git's actual error text must appear (printed directly before the hint).
    assert!(
        r.stderr.contains("Authentication failed"),
        "git's stderr must appear in human output: {}",
        r.stderr
    );
}
