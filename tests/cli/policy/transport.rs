use super::*;

#[test]
fn auto_meld_partial_failure_does_not_persist_partial_entry() {
    // spec: POL-35 -- when a provisioning entry fails after meld_recursive has
    // pushed sources into the registry, the registry is rolled back so a
    // subsequent save does not persist the partial entry.
    //
    // Setup:
    //   entry-1 (first-source): succeeds, gets provisioned -> provisioned += 1.
    //   entry-2 (super-source): has a nested source but install-items names an
    //     item that does not exist -> meld_recursive returns Err(BadReference)
    //     after pushing super-source (and nested source) into registry.sources.
    //
    // Without the rollback, registry.save would persist entry-2's partial data.
    // With the rollback, only entry-1 is in the registry after the save.
    //
    // NOTE: the discover-nested field is `install-items` (kebab), not the
    // underscore form -- the underscore form is an unknown-field TOML *parse*
    // error that fails before the super-source is ever pushed, which would make
    // this test pass trivially without exercising the rollback at all.
    let sb = Sandbox::new(); // provides "first-source" with the standard fixture
    let first_spec = sb.source_spec();

    // Build the nested source (has real-skill, but NOT nonexistent-skill).
    let nested = sb.base.join("nested-src");
    write(
        &nested.join("skills/real-skill/SKILL.md"),
        "---\nname: real-skill\ndescription: a real skill\n---\n# real skill\n",
    );
    git(&nested, &["-c", "init.defaultBranch=main", "init", "-q"]);
    git(&nested, &["config", "user.email", "t@t"]);
    git(&nested, &["config", "user.name", "t"]);
    git(&nested, &["add", "-A"]);
    git(&nested, &["commit", "-qm", "initial"]);

    // Build the super-source: discover.sources -> nested, install-items -> bad ref.
    let super_src = sb.base.join("super-src");
    let nested_str = nested.to_string_lossy();
    let super_toml = format!(
        "[[discover.sources]]\nsource = \"{nested_str}\"\ninstall-items = [\"skill:nonexistent-skill\"]\n"
    );
    write(&super_src.join("mind.toml"), &super_toml);
    git(&super_src, &["-c", "init.defaultBranch=main", "init", "-q"]);
    git(&super_src, &["config", "user.email", "t@t"]);
    git(&super_src, &["config", "user.name", "t"]);
    git(&super_src, &["add", "-A"]);
    git(&super_src, &["commit", "-qm", "initial"]);

    let super_str = super_src.to_string_lossy();
    let first_str = first_spec.as_str();
    let policy_body = format!(
        "[[sources.auto_meld]]\nrepo = \"{first_str}\"\n\n[[sources.auto_meld]]\nrepo = \"{super_str}\"\n"
    );
    let policy = write_policy(&sb, &policy_body);

    let r = sb.mind_env(&["sync"], &[("MIND_POLICY_FILE", policy.as_str())]);
    // sync exits non-zero because the second entry failed.
    assert!(
        !r.success,
        "sync must fail due to provisioning failure: stdout={} stderr={}",
        r.stdout, r.stderr
    );
    // The failure must be the DSC-63 BadReference (which fires only after the
    // super-source AND its nested source are pushed into the registry), not an
    // earlier parse/clone error that would never push anything and make the
    // rollback assertion pass for the wrong reason.
    assert!(
        r.stderr.contains("nonexistent-skill") && r.stderr.contains("does not match"),
        "failure must be the DSC-63 bad-reference error (fires post-push): {}",
        r.stderr
    );
    // Only the first (successful) entry should be in the registry.
    assert_eq!(
        source_count(&sb),
        1,
        "only the first source should be persisted; the failed entry must be rolled back: stderr={}",
        r.stderr
    );
}

#[test]
fn auto_meld_rollback_on_dsc64_validate_failure() {
    // spec: POL-35 -- a second, distinct failure mode from the install_items
    // bad-ref case above. Here meld_recursive pushes the super-source into the
    // registry, then a DSC-64 validation error (install = true and install_items
    // both set on a nested entry) propagates out. Without the POL-35 rollback the
    // partially-pushed super-source would be persisted by the save; with it, only
    // the first successful entry survives.
    let sb = Sandbox::new();
    let first_spec = sb.source_spec();

    // A nested source that offers a real skill (never reached: validate errors
    // before the nested meld runs, but the entry must parse as a valid source).
    let nested = sb.base.join("nested-dsc64-src");
    write(
        &nested.join("skills/real-skill/SKILL.md"),
        "---\nname: real-skill\ndescription: a real skill\n---\n# real skill\n",
    );
    git(&nested, &["-c", "init.defaultBranch=main", "init", "-q"]);
    git(&nested, &["config", "user.email", "t@t"]);
    git(&nested, &["config", "user.name", "t"]);
    git(&nested, &["add", "-A"]);
    git(&nested, &["commit", "-qm", "initial"]);

    // Super-source: install = true AND install_items set is a DSC-64 violation.
    let super_src = sb.base.join("super-dsc64-src");
    let nested_str = nested.to_string_lossy();
    let super_toml = format!(
        "[[discover.sources]]\nsource = \"{nested_str}\"\ninstall = true\ninstall-items = [\"skill:real-skill\"]\n"
    );
    write(&super_src.join("mind.toml"), &super_toml);
    git(&super_src, &["-c", "init.defaultBranch=main", "init", "-q"]);
    git(&super_src, &["config", "user.email", "t@t"]);
    git(&super_src, &["config", "user.name", "t"]);
    git(&super_src, &["add", "-A"]);
    git(&super_src, &["commit", "-qm", "initial"]);

    let super_str = super_src.to_string_lossy();
    let first_str = first_spec.as_str();
    let policy_body = format!(
        "[[sources.auto_meld]]\nrepo = \"{first_str}\"\n\n[[sources.auto_meld]]\nrepo = \"{super_str}\"\n"
    );
    let policy = write_policy(&sb, &policy_body);

    let r = sb.mind_env(&["sync"], &[("MIND_POLICY_FILE", policy.as_str())]);
    assert!(
        !r.success,
        "sync must fail on the DSC-64 provisioning error: stdout={} stderr={}",
        r.stdout, r.stderr
    );
    // The failure must be the DSC-64 mutual-exclusion error (reached only after
    // the super-source was pushed), not some earlier parse/clone error that would
    // never push the super and make this test trivially pass.
    assert!(
        r.stderr.contains("mutually exclusive"),
        "failure must be the DSC-64 validate error (fires after the super push): {}",
        r.stderr
    );
    // Only the first (successful) entry survives; the super-source pushed before
    // the validate error must be rolled back, not persisted.
    assert_eq!(
        source_count(&sb),
        1,
        "the DSC-64-failing entry must be rolled back, leaving only the first: stderr={}",
        r.stderr
    );
}

// --- allow-insecure-transport policy knob (POL-70/POL-71) -------------------

const NO_CLEARTEXT: &str = "[sources]\nallow-insecure-transport = false\n";

#[test]
fn insecure_transport_false_refuses_a_cleartext_meld_before_any_clone() {
    // spec: POL-70 -- refused with or without lock, before any clone, naming
    // the knob; the hint names the policy file.
    let sb = Sandbox::named("agents");
    let policy = write_policy(&sb, NO_CLEARTEXT);
    for spec in [
        "http://example.com/acme/agents",
        "git://example.com/acme/agents",
    ] {
        let r = sb.mind_env(
            &["meld", spec, "--register-only"],
            &[("MIND_POLICY_FILE", policy.as_str())],
        );
        assert!(!r.success, "{spec} must be refused: {}", r.stdout);
        assert!(
            r.stderr.contains("allow-insecure-transport"),
            "{spec}: error must name the knob: {}",
            r.stderr
        );
        assert!(
            r.stderr.contains("hint: managed policy at"),
            "{spec}: the policy path hint must print: {}",
            r.stderr
        );
    }
    assert_eq!(source_count(&sb), 0, "registry must be unchanged");
    assert!(
        !sb.mind_home.join("sources").join("example.com").exists(),
        "no clone dir may be created"
    );
}

#[test]
fn insecure_transport_false_reports_its_own_error_kind() {
    // spec: POL-70
    let sb = Sandbox::named("agents");
    let policy = write_policy(&sb, NO_CLEARTEXT);
    let r = sb.mind_env(
        &[
            "--json",
            "meld",
            "http://example.com/acme/agents",
            "--register-only",
        ],
        &[("MIND_POLICY_FILE", policy.as_str())],
    );
    assert!(!r.success);
    let v: serde_json::Value = serde_json::from_str(&r.stdout).expect("json envelope");
    assert_eq!(
        v["error"]["kind"], "insecure-transport-forbidden",
        "{}",
        r.stdout
    );
}

#[test]
fn insecure_transport_false_limits_every_git_command_mind_runs() {
    // spec: POL-70 -- the GIT_ALLOW_PROTOCOL backstop: `review` clones without
    // the meld gate, and git itself refuses the cleartext transport. The
    // address is loopback; git refuses before connecting either way.
    let sb = Sandbox::named("agents");
    let policy = write_policy(&sb, NO_CLEARTEXT);
    let r = sb.mind_env(
        &["review", "git://127.0.0.1:1/acme/agents"],
        &[("MIND_POLICY_FILE", policy.as_str())],
    );
    assert!(!r.success, "review must fail: {}", r.stdout);
    assert!(
        r.stderr.contains("transport 'git' not allowed"),
        "git must refuse the transport: {}",
        r.stderr
    );
}

#[test]
fn insecure_transport_false_still_clones_a_local_source() {
    // spec: POL-70 -- local paths stay allowed (`file` is in the list): a
    // pinned local meld clones a snapshot through git.
    let sb = Sandbox::named("agents");
    let spec = sb.source_spec();
    let policy = write_policy(&sb, NO_CLEARTEXT);
    let r = sb.mind_env(
        &["meld", &spec, "--pin", "HEAD", "--register-only"],
        &[("MIND_POLICY_FILE", policy.as_str())],
    );
    assert!(
        r.success,
        "pinned local meld must succeed: {} {}",
        r.stdout, r.stderr
    );
    assert_eq!(source_count(&sb), 1);
}

#[test]
fn insecure_transport_default_does_not_restrict() {
    // spec: POL-71 -- absent, git gets no protocol restriction: the same
    // review reaches the connection attempt instead of a transport refusal.
    let sb = Sandbox::named("agents");
    let policy = write_policy(&sb, "[sources]\nlock = false\n");
    let r = sb.mind_env(
        &["review", "git://127.0.0.1:1/acme/agents"],
        &[("MIND_POLICY_FILE", policy.as_str())],
    );
    assert!(!r.success, "nothing listens on port 1: {}", r.stdout);
    assert!(
        r.stderr.contains("127.0.0.1"),
        "the review must reach the connection attempt: {}",
        r.stderr
    );
    assert!(
        !r.stderr.contains("not allowed"),
        "no transport restriction may apply by default: {}",
        r.stderr
    );
}
