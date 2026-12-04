use super::*;

#[test]
fn mind_default_lobe_env_var_overrides_claude_home() {
    // spec: CLI-170 - MIND_DEFAULT_LOBE takes precedence over CLAUDE_HOME as the
    // default agent home. Items must be linked into the MIND_DEFAULT_LOBE dir, not
    // the CLAUDE_HOME dir set by the sandbox.
    //
    // All commands use MIND_DEFAULT_LOBE so that ensure_config() (called during
    // meld) bakes alt_lobe into config.toml, not sb.claude_home.
    let sb = Sandbox::new();
    let spec = sb.source_spec();

    // Create an alternative lobe directory first.
    let alt_lobe = sb.mind_home.join("alt_lobe");
    std::fs::create_dir_all(&alt_lobe).expect("create alt_lobe");
    let alt_lobe_str = alt_lobe.to_str().unwrap().to_string();

    // Meld with MIND_DEFAULT_LOBE so the written config.toml records alt_lobe.
    assert!(
        sb.mind_env(
            &["meld", &spec, "--register-only"],
            &[("MIND_DEFAULT_LOBE", alt_lobe_str.as_str())]
        )
        .success,
        "register-only meld with MIND_DEFAULT_LOBE failed"
    );

    // Install with MIND_DEFAULT_LOBE still set.
    let r = sb.mind_env(
        &["learn", "review"],
        &[("MIND_DEFAULT_LOBE", alt_lobe_str.as_str())],
    );
    assert!(
        r.success,
        "learn with MIND_DEFAULT_LOBE failed: {}",
        r.stderr
    );

    // Item must be linked in alt_lobe, not the sandbox's CLAUDE_HOME.
    let in_alt =
        alt_lobe.join("skills/review").exists() || alt_lobe.join("skills/review/SKILL.md").exists();
    let in_claude = sb.claude_home.join("skills/review").exists()
        || sb.claude_home.join("skills/review/SKILL.md").exists();

    assert!(
        in_alt,
        "item must be linked in MIND_DEFAULT_LOBE: {alt_lobe:?}"
    );
    assert!(
        !in_claude,
        "item must NOT be linked in CLAUDE_HOME when MIND_DEFAULT_LOBE is set: {:?}",
        sb.claude_home
    );
}

#[test]
fn visible_aliases_present_in_help() {
    // spec: CLI-172 - `add`, `install`, `uninstall`, `update`, `search`, `list`,
    // `doctor`, `self-update` must appear as visible aliases in the top-level help.
    let sb = Sandbox::new();
    let r = sb.mind(&["--help"]);
    assert!(r.success, "--help failed: {}", r.stderr);
    let out = r.stdout;
    for alias in &[
        "add",
        "install",
        "uninstall",
        "update",
        "search",
        "list",
        "doctor",
    ] {
        assert!(
            out.contains(alias),
            "visible alias `{alias}` must appear in --help: {out}"
        );
    }
    // `detach` and `target` must NOT appear (demoted to hidden).
    assert!(
        !out.contains("detach"),
        "`detach` must not appear in --help (hidden alias): {out}"
    );
    assert!(
        !out.contains("target"),
        "`target` must not appear in --help (hidden alias): {out}"
    );
}

#[test]
fn meld_help_mentions_install_default() {
    // spec: CLI-173 - the meld one-line help must mention that it installs by default.
    let sb = Sandbox::new();
    let r = sb.mind(&["meld", "--help"]);
    assert!(r.success, "meld --help failed: {}", r.stderr);
    let out = r.stdout + &r.stderr;
    assert!(
        out.contains("install") || out.contains("Install"),
        "meld --help must mention install: {out}"
    );
}

#[test]
fn unmeld_long_help_leads_with_uninstall() {
    // spec: CLI-174 - the unmeld long help must lead with the uninstall default and
    // mention --keep-items.
    let sb = Sandbox::new();
    let r = sb.mind(&["unmeld", "--help"]);
    assert!(r.success, "unmeld --help failed: {}", r.stderr);
    let out = r.stdout + &r.stderr;
    assert!(
        out.contains("uninstall") || out.contains("Uninstalls"),
        "unmeld --help must mention uninstall: {out}"
    );
    assert!(
        out.contains("--keep-items"),
        "unmeld --help must mention --keep-items: {out}"
    );
}

#[test]
fn exit_codes_distinguish_runtime_and_usage_errors() {
    // spec: CLI-175 - 0 for success, 1 for a runtime error (MindError), 2 for a
    // usage error (clap parse failure).
    let sb = Sandbox::new();

    let ok = Command::new(env!("CARGO_BIN_EXE_mind"))
        .args(["recall"])
        .env("MIND_HOME", &sb.mind_home)
        .env("CLAUDE_HOME", &sb.claude_home)
        .output()
        .expect("run mind");
    assert_eq!(ok.status.code(), Some(0), "recall in a fresh home exits 0");

    let runtime = Command::new(env!("CARGO_BIN_EXE_mind"))
        .args(["learn", "no-such-item"])
        .env("MIND_HOME", &sb.mind_home)
        .env("CLAUDE_HOME", &sb.claude_home)
        .output()
        .expect("run mind");
    assert_eq!(
        runtime.status.code(),
        Some(1),
        "a MindError exits 1: {}",
        String::from_utf8_lossy(&runtime.stderr)
    );

    let usage = Command::new(env!("CARGO_BIN_EXE_mind"))
        .args(["probe", "--definitely-not-a-flag"])
        .env("MIND_HOME", &sb.mind_home)
        .env("CLAUDE_HOME", &sb.claude_home)
        .output()
        .expect("run mind");
    assert_eq!(
        usage.status.code(),
        Some(2),
        "a clap parse failure exits 2: {}",
        String::from_utf8_lossy(&usage.stderr)
    );
}

#[test]
fn removed_aliases_are_usage_errors() {
    // spec: CLI-172 - the former `detach` (unmeld) and `target` (config lobes)
    // aliases are removed, not hidden; both are usage errors now.
    let sb = Sandbox::new();
    let detach = sb.mind(&["detach", "whatever"]);
    assert!(
        !detach.success && detach.stderr.contains("unrecognized subcommand 'detach'"),
        "`mind detach` must be an unknown subcommand: {} {}",
        detach.stdout,
        detach.stderr
    );
    let target = sb.mind(&["config", "target", "list"]);
    assert!(
        !target.success && target.stderr.contains("unrecognized subcommand 'target'"),
        "`mind config target` must be an unknown subcommand: {} {}",
        target.stdout,
        target.stderr
    );
}

#[test]
fn self_update_alias_works() {
    // spec: CLI-172 - `self-update` is a visible alias for `evolve`.
    let sb = Sandbox::new();
    // --help on the alias should succeed and show evolve content.
    let r = sb.mind(&["self-update", "--help"]);
    assert!(r.success, "self-update --help: {} {}", r.stdout, r.stderr);
    let canonical = sb.mind(&["evolve", "--help"]);
    assert!(
        r.stdout.contains("--check") && r.stdout.contains("--to"),
        "the alias must show evolve's flags: {}",
        r.stdout
    );
    assert_eq!(
        r.stdout, canonical.stdout,
        "the alias must print the same help as `evolve`"
    );
}

// ---- gap-closing tests added by qa agent ------------------------------------
