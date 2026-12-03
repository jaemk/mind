use super::*;

#[test]
fn evolve_disabled_by_policy_rejects_both_check_and_run() {
    // spec: POL-52 -- self-update = false must gate both evolve and evolve --check
    // before any network call.
    let sb = Sandbox::new();
    let policy = write_policy(&sb, "[binary]\nself-update = false\n");

    // --check mode: must fail even though it normally makes no network call.
    let r = sb.mind_env(
        &["evolve", "--check", "--version", "9.9.9"],
        &[("MIND_POLICY_FILE", policy.as_str())],
    );
    assert!(
        !r.success,
        "evolve --check must be refused when self-update = false: {} {}",
        r.stdout, r.stderr
    );
    assert!(
        r.stderr.contains("disabled by the managed policy"),
        "error must name the policy: {}",
        r.stderr
    );
    // spec: POL-66 -- self-update = false errors BEFORE the PinnedBelowCurrent
    // decision, so the skew warning path must never be reached: no warning text on
    // stdout even though a --version below current is supplied.
    assert!(
        !r.stdout.contains("warning:") && !r.stdout.contains("upper bound"),
        "disabled policy must not reach/print the skew warning: {}",
        r.stdout
    );

    // run mode (--yes skips the interactive prompt): must also fail, no download.
    let r = sb.mind_env(
        &["evolve", "--yes", "--version", "9.9.9"],
        &[("MIND_POLICY_FILE", policy.as_str())],
    );
    assert!(
        !r.success,
        "evolve --yes must be refused when self-update = false: {} {}",
        r.stdout, r.stderr
    );
    assert!(
        r.stderr.contains("disabled by the managed policy"),
        "run error must also name the policy: {}",
        r.stderr
    );
    // spec: POL-66 -- likewise the run path must not reach the skew warning.
    assert!(
        !r.stdout.contains("warning:") && !r.stdout.contains("upper bound"),
        "disabled policy (run mode) must not reach/print the skew warning: {}",
        r.stdout
    );
}

#[test]
fn evolve_pinned_by_policy_check_is_offline_and_names_pin() {
    // spec: POL-53 -- self-update = "<version>" forces that version as the target
    // without any API call. evolve --check with the pin set must succeed offline
    // and mention the pinned version in its report.
    let sb = Sandbox::new();
    // Pin to "0.1.0", which is below any real build, so the decision is
    // PinnedBelowCurrent and the output says "not downgrading". No network needed.
    let policy = write_policy(&sb, "[binary]\nself-update = \"0.1.0\"\n");

    let r = sb.mind_env(
        &["evolve", "--check"],
        &[("MIND_POLICY_FILE", policy.as_str())],
    );
    assert!(
        r.success,
        "evolve --check with a pin below current must succeed (not-downgrading path): {} {}",
        r.stdout, r.stderr
    );
    // The output must reference the pinned version.
    assert!(
        r.stdout.contains("0.1.0"),
        "check output must name the pinned version: {}",
        r.stdout
    );
}

#[test]
fn evolve_pinned_mismatched_version_arg_fails() {
    // spec: POL-53 -- when policy pins to X and --version Y (Y != X) is given,
    // the command must fail naming the conflict.
    let sb = Sandbox::new();
    let policy = write_policy(&sb, "[binary]\nself-update = \"0.14.0\"\n");

    let r = sb.mind_env(
        &["evolve", "--check", "--version", "0.15.0"],
        &[("MIND_POLICY_FILE", policy.as_str())],
    );
    assert!(
        !r.success,
        "mismatched --version must be refused by a pinned policy: {} {}",
        r.stdout, r.stderr
    );
    assert!(
        r.stderr.contains("0.14.0"),
        "error must name the policy pin: {}",
        r.stderr
    );
    assert!(
        r.stderr.contains("conflicts"),
        "error must say 'conflicts': {}",
        r.stderr
    );
}

#[test]
fn evolve_pinned_matching_version_arg_succeeds() {
    // spec: POL-53 -- when --version matches the policy pin exactly, the command
    // proceeds normally. Pin = 0.1.0 (below current) with --version 0.1.0 ->
    // PinnedBelowCurrent report, exit 0.
    let sb = Sandbox::new();
    let policy = write_policy(&sb, "[binary]\nself-update = \"0.1.0\"\n");

    let r = sb.mind_env(
        &["evolve", "--check", "--version", "0.1.0"],
        &[("MIND_POLICY_FILE", policy.as_str())],
    );
    assert!(
        r.success,
        "matching --version must be accepted by a pinned policy: {} {}",
        r.stdout, r.stderr
    );
    assert!(
        r.stdout.contains("0.1.0"),
        "output must name the pinned version: {}",
        r.stdout
    );
}

#[test]
fn evolve_self_update_true_allows_evolve() {
    // spec: POL-54 -- self-update = true is identical to the absent key.
    // evolve --check --version 9.9.9 (offline explicit check) must succeed.
    let sb = Sandbox::new();
    let policy = write_policy(&sb, "[binary]\nself-update = true\n");

    let r = sb.mind_env(
        &["evolve", "--check", "--version", "9.9.9"],
        &[("MIND_POLICY_FILE", policy.as_str())],
    );
    assert!(
        r.success,
        "self-update = true must allow evolve: {} {}",
        r.stdout, r.stderr
    );
    assert!(
        r.stdout.contains("9.9.9"),
        "output must name the target version: {}",
        r.stdout
    );
}

// ---- POL-66: policy pin skew warning -----------------------------------------

#[test]
fn evolve_policy_pin_below_running_emits_skew_warning_human_mode() {
    // spec: POL-66 -- when the running binary is above the policy pin
    // (PinnedBelowCurrent), evolve and evolve --check must print a human-readable
    // warning that the running version differs from the policy pin and that the
    // pin is an upper bound. Pin "0.1.0" is always below any real build version.
    let sb = Sandbox::new();
    let policy = write_policy(&sb, "[binary]\nself-update = \"0.1.0\"\n");

    // Test the --check path.
    let r = sb.mind_env(
        &["evolve", "--check"],
        &[("MIND_POLICY_FILE", policy.as_str())],
    );
    assert!(
        r.success,
        "evolve --check with a pin below current must exit 0: {} {}",
        r.stdout, r.stderr
    );
    assert!(
        r.stdout.contains("warning:"),
        "check mode must print a warning when running > policy pin: {}",
        r.stdout
    );
    assert!(
        r.stdout.contains("0.1.0"),
        "warning must name the policy pin: {}",
        r.stdout
    );
    assert!(
        r.stdout.contains("does not downgrade"),
        "warning must say the pin is an upper bound or does not downgrade: {}",
        r.stdout
    );

    // Test the non-check (evolve --yes --version 0.1.0) path. We cannot do a real
    // download, but we can test the PinnedBelowCurrent branch by letting the policy
    // pin steer the version. Without --yes the binary would prompt; with a policy
    // pin below current the PinnedBelowCurrent branch returns before the prompt.
    let r2 = sb.mind_env(&["evolve"], &[("MIND_POLICY_FILE", policy.as_str())]);
    assert!(
        r2.success,
        "evolve (no --check) with a pin below current must exit 0: {} {}",
        r2.stdout, r2.stderr
    );
    assert!(
        r2.stdout.contains("warning:"),
        "non-check evolve must also print the skew warning: {}",
        r2.stdout
    );
}

#[test]
fn evolve_policy_pin_skew_json_no_warning_on_stdout_outcome_is_not_downgrading() {
    // spec: POL-66 -- --json mode must NOT print the human warning text on stdout;
    // the machine-readable hook is the structured `outcome` field. Exit code 0.
    let sb = Sandbox::new();
    let policy = write_policy(&sb, "[binary]\nself-update = \"0.1.0\"\n");

    let r = sb.mind_env(
        &["evolve", "--check", "--json"],
        &[("MIND_POLICY_FILE", policy.as_str())],
    );
    assert!(
        r.success,
        "evolve --check --json with a pin below current must exit 0: {} {}",
        r.stdout, r.stderr
    );
    // The whole stdout must parse as ONE well-formed JSON object: a stray warning
    // line prepended/appended (or unescaped text) would corrupt it. Substring
    // matching alone would not catch such corruption, so parse it.
    let v: serde_json::Value = serde_json::from_str(r.stdout.trim()).unwrap_or_else(|e| {
        panic!(
            "evolve --json stdout must be valid JSON ({e}): {}",
            r.stdout
        )
    });
    assert_eq!(
        v.get("action").and_then(|a| a.as_str()),
        Some("evolve"),
        "structured action must be 'evolve': {}",
        r.stdout
    );
    // The structured outcome must be exactly "not-downgrading".
    assert_eq!(
        v.get("outcome").and_then(|o| o.as_str()),
        Some("not-downgrading"),
        "JSON outcome must be 'not-downgrading': {}",
        r.stdout
    );
    // The human warning text must not appear anywhere on stdout.
    assert!(
        !r.stdout.contains("warning:"),
        "JSON mode must not print the human warning on stdout: {}",
        r.stdout
    );
    assert!(
        !r.stdout.contains("upper bound"),
        "JSON mode must not leak the skew-warning wording onto stdout: {}",
        r.stdout
    );
}

#[test]
fn evolve_policy_pin_skew_non_check_json_no_warning_valid_json() {
    // spec: POL-66 -- the NON-check --json path (the second, distinct warning site
    // in commands::evolve::run, guarded by its own `if out.json { return }`) must also
    // emit only the structured outcome with no warning text and produce valid JSON.
    // The --check --json test above exercises the first site; this pins the second.
    let sb = Sandbox::new();
    let policy = write_policy(&sb, "[binary]\nself-update = \"0.1.0\"\n");

    let r = sb.mind_env(
        &["evolve", "--json"],
        &[("MIND_POLICY_FILE", policy.as_str())],
    );
    assert!(
        r.success,
        "evolve --json (non-check) with a pin below current must exit 0: {} {}",
        r.stdout, r.stderr
    );
    let v: serde_json::Value = serde_json::from_str(r.stdout.trim()).unwrap_or_else(|e| {
        panic!(
            "non-check evolve --json stdout must be valid JSON ({e}): {}",
            r.stdout
        )
    });
    assert_eq!(
        v.get("outcome").and_then(|o| o.as_str()),
        Some("not-downgrading"),
        "non-check JSON outcome must be 'not-downgrading': {}",
        r.stdout
    );
    assert!(
        !r.stdout.contains("warning:") && !r.stdout.contains("upper bound"),
        "non-check JSON mode must not print the skew warning on stdout: {}",
        r.stdout
    );
}

#[test]
fn evolve_policy_pin_equal_to_running_no_skew_warning() {
    // spec: POL-66 -- the skew warning fires only when the running version is
    // strictly ABOVE the pin (PinnedBelowCurrent). A pin at the running
    // version's numeric base is never above it, so no warning either way.
    let sb = Sandbox::new();
    // A policy pin must be dotted numeric, so pin the numeric base of the
    // running version. On a release build that pin equals the running version
    // (UpToDate); on a `-dev` build the prerelease compares strictly below its
    // own base (CLI-140: a dev build is offered its base release), so the pin
    // sits above and the base release is reported available. Neither case is
    // PinnedBelowCurrent.
    let running = env!("CARGO_PKG_VERSION");
    let base = running.split('-').next().unwrap();
    let policy = write_policy(&sb, &format!("[binary]\nself-update = \"{base}\"\n"));

    let r = sb.mind_env(
        &["evolve", "--check"],
        &[("MIND_POLICY_FILE", policy.as_str())],
    );
    assert!(
        r.success,
        "evolve --check with pin at the running base must exit 0: {} {}",
        r.stdout, r.stderr
    );
    assert!(
        !r.stdout.contains("warning:"),
        "no skew warning when the pin is not below the running version: {}",
        r.stdout
    );
    if running.contains('-') {
        // Dev build: strictly below its own base release (CLI-140).
        assert!(
            r.stdout.contains("available"),
            "a dev build must be offered its base release: {}",
            r.stdout
        );
    } else {
        assert!(
            r.stdout.contains("up to date"),
            "output must say 'up to date' when pin == running: {}",
            r.stdout
        );
    }
}

#[test]
fn evolve_explicit_version_below_running_no_policy_no_skew_warning() {
    // spec: POL-66 -- the skew warning is specific to the policy-pin case.
    // When the user passes --version X (below current) with no policy in effect,
    // the existing "not downgrading" message is sufficient; no skew warning.
    let sb = Sandbox::new();
    let r = sb.mind(&["evolve", "--check", "--version", "0.1.0"]);
    assert!(
        r.success,
        "evolve --check --version 0.1.0 (below current, no policy) must exit 0: {} {}",
        r.stdout, r.stderr
    );
    assert!(
        !r.stdout.contains("warning:"),
        "no skew warning when pin is from --version with no policy: {}",
        r.stdout
    );
    assert!(
        r.stdout.contains("not downgrading"),
        "output must say 'not downgrading': {}",
        r.stdout
    );
}

// ---- lifecycle-hook system tests (HOOK-50..58) --------------------------------
//
// These tests cover the extended hook system: multiple named [[hooks]] entries,
// optional hooks, uninstall hooks at `unmeld`, and the `init-source` scaffold.
// All tests run non-TTY (stdin piped), so interactive prompts never fire.
