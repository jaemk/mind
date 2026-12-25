use super::*;

// ---------------------------------------------------------------------------
// hooks run -- item target, install/uninstall events (HOOK-102)
// ---------------------------------------------------------------------------

/// `hooks run --event install <source>#<item>` runs the item's install hook at
/// its store location (with --accept-hooks=install,update,uninstall).
#[test]
fn hooks_run_item_install_hook_runs() {
    // spec: HOOK-102 CLI-194
    let sb = Sandbox::new("item-install-src");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[items]]\n",
            "kind = \"skill\"\n",
            "name = \"scanner\"\n",
            "path = \"skills/scanner\"\n",
            "install = \"touch hook-ran.sentinel\"\n",
        ),
    );
    sb.write_and_commit(
        "skills/scanner/SKILL.md",
        "---\ndescription: scanner\n---\n# scanner\n",
    );

    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);
    // Learn the item; skip its install hook for the learn step.
    let r = sb.mind(&[
        "learn",
        "scanner",
        "--accept-hooks=install,update,uninstall",
    ]);
    assert!(r.success, "learn: {}", r.stderr);

    // Now explicitly run the item's install hook.
    let r = sb.mind(&[
        "hooks",
        "run",
        "--event",
        "install",
        "--accept-hooks=install,update,uninstall",
        "item-install-src#scanner",
    ]);
    assert!(
        r.success,
        "hooks run item install: {}\n{}",
        r.stdout, r.stderr
    );

    // The sentinel should now exist under the item's store dir at
    // mind_home/store/skill/scanner/.
    let store_sentinel = sb
        .mind_home
        .join("store")
        .join("skill")
        .join("scanner")
        .join("hook-ran.sentinel");
    assert!(
        store_sentinel.exists(),
        "item install hook should have created hook-ran.sentinel in the store at {}",
        store_sentinel.display()
    );
}

/// `hooks run --event uninstall <source>#<item>` in non-TTY skips the hook,
/// and (HOOK-108) reports that it could not consent to it rather than exiting
/// 0 as it did while the accounting was source-scoped.
#[test]
fn hooks_run_item_uninstall_hook_skips_in_non_tty() {
    // spec: HOOK-102 HOOK-108 CLI-194
    let sb = Sandbox::new("item-uninstall-src");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[items]]\n",
            "kind = \"skill\"\n",
            "name = \"fetcher\"\n",
            "path = \"skills/fetcher\"\n",
            "uninstall = \"echo fetcher-removed\"\n",
        ),
    );
    sb.write_and_commit(
        "skills/fetcher/SKILL.md",
        "---\ndescription: fetcher\n---\n# fetcher\n",
    );

    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);
    let r = sb.mind(&["learn", "fetcher"]);
    assert!(r.success, "learn: {}", r.stderr);

    // In non-TTY the uninstall hook is skipped, and the skip is reported.
    let r = sb.mind(&[
        "hooks",
        "run",
        "--event",
        "uninstall",
        "item-uninstall-src#fetcher",
    ]);
    assert!(
        r.stdout.contains("skipped uninstall hook"),
        "the hook must be skipped, not run: {}",
        r.stdout
    );
    assert!(
        !r.success,
        "an item uninstall hook skipped for want of a terminal must be \
         reported, not a silent exit 0: {}\n{}",
        r.stdout, r.stderr
    );
    // spec: HOOK-106 -- the resolved identity is shell-quoted (single quotes)
    // in the HooksNotRun error's remedy (`shell_quote`), even though it has no
    // metacharacters here.
    assert!(
        r.stderr.contains(
            "mind hooks run 'item-uninstall-src#fetcher' --event uninstall \
             --accept-hooks=uninstall"
        ),
        "the remedy must re-select the uninstall event: {}",
        r.stderr
    );
}

// ---------------------------------------------------------------------------
// hooks run -- item target, build event (HOOK-103)
// ---------------------------------------------------------------------------

/// `hooks run --event build <source>#<item>` re-installs the item transactionally.
/// With --accept-hooks=build, a build hook runs unattended.
#[test]
fn hooks_run_item_build_reinstalls() {
    // spec: HOOK-103 CLI-195
    let sb = Sandbox::new("item-bld");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[items]]\n",
            "kind = \"skill\"\n",
            "name = \"builder\"\n",
            "path = \"skills/builder\"\n",
        ),
    );
    sb.write_and_commit(
        "skills/builder/SKILL.md",
        "---\ndescription: builder\n---\n# builder\n",
    );

    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);
    let r = sb.mind(&["learn", "builder"]);
    assert!(r.success, "learn: {}", r.stderr);

    // Re-install via build event.
    let r = sb.mind(&[
        "hooks",
        "run",
        "--event",
        "build",
        "--accept-hooks=build",
        "item-bld#builder",
    ]);
    assert!(
        r.success,
        "hooks run build should reinstall: {}\n{}",
        r.stdout, r.stderr
    );
    let combined = format!("{}{}", r.stdout, r.stderr);
    assert!(
        combined.contains("rebuild")
            || combined.contains("reinstall")
            || combined.contains("builder"),
        "output should mention rebuild: {combined}"
    );
}

/// A source with one tool, installed by a profile, that has a build hook and an
/// install hook.
fn built_tool_sandbox(name: &str) -> Sandbox {
    let sb = Sandbox::new(name);
    sb.write_and_commit("tools/fmt/run.sh", "echo one\n");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[profiles]\ndefault = [\"tool:fmt\"]\n\n",
            "[[items]]\nkind = \"tool\"\nname = \"fmt\"\npath = \"tools/fmt\"\n",
            "build = \"echo built > out\"\ninstall = \"true\"\n",
        ),
    );
    let r = sb.mind(&["meld", &sb.source_spec(), "--yes", "--accept-hooks"]);
    assert!(r.success, "meld: {}\n{}", r.stdout, r.stderr);
    sb
}

fn manifest_items(sb: &Sandbox) -> serde_json::Value {
    let text = std::fs::read_to_string(sb.mind_home.join("manifest.json")).unwrap();
    serde_json::from_str::<serde_json::Value>(&text).unwrap()["items"].clone()
}

/// A rebuild is the same install over again, so its record is the same: the
/// profile that wanted it (else disabling the profile would leave it behind)
/// and the install hooks that ran (else they would be pending again).
#[test]
fn a_rebuild_keeps_the_items_record() {
    // spec: HOOK-201 HOOK-103 PROF-20 HOOK-110
    let sb = built_tool_sandbox("rebuild-record");
    let before = manifest_items(&sb);
    assert_eq!(before["tool:fmt"]["profiles"][0], "default", "{before}");
    assert!(
        before["tool:fmt"]["install_hooks"][0]["ran_at"].is_string(),
        "{before}"
    );
    let built = sb.mind_home.join("store/tool/fmt/out");
    std::fs::remove_file(&built).expect("the build ran at install");

    let r = sb.mind(&[
        "hooks",
        "run",
        "rebuild-record#fmt",
        "--event",
        "build",
        "--accept-hooks=build",
    ]);
    assert!(r.success, "{}\n{}", r.stdout, r.stderr);
    assert!(built.is_file(), "the build hook ran again");
    assert_eq!(manifest_items(&sb), before);
}

/// A rebuild consents to the build hook alone. With upstream changes waiting,
/// it would install them unreported and leave `upgrade` nothing to do, so that
/// version's own install or update hooks would never run.
#[test]
fn a_rebuild_does_not_apply_pending_upstream_changes() {
    // spec: HOOK-201
    let sb = built_tool_sandbox("rebuild-pending");
    sb.write_and_commit("tools/fmt/run.sh", "echo two\n");
    let r = sb.mind(&["sync"]);
    assert!(r.success, "sync: {}", r.stderr);
    let before = manifest_items(&sb);
    let script = sb.mind_home.join("store/tool/fmt/run.sh");

    let rebuild = [
        "hooks",
        "run",
        "rebuild-pending#fmt",
        "--event",
        "build",
        "--accept-hooks=build",
    ];
    let r = sb.mind(&rebuild);
    assert!(!r.success, "{}", r.stdout);
    assert!(
        r.stderr.contains("`mind upgrade 'tool:fmt'`"),
        "names the command that applies them: {}",
        r.stderr
    );
    assert_eq!(std::fs::read_to_string(&script).unwrap(), "echo one\n");
    assert_eq!(manifest_items(&sb), before);

    let r = sb.mind(&["upgrade", "tool:fmt", "--yes", "--accept-hooks"]);
    assert!(r.success, "{}\n{}", r.stdout, r.stderr);
    assert_eq!(std::fs::read_to_string(&script).unwrap(), "echo two\n");
    let r = sb.mind(&rebuild);
    assert!(r.success, "{}\n{}", r.stdout, r.stderr);
}

/// A source a locked allowlist no longer permits runs no hook on demand either,
/// except an uninstall hook, which `forget` and `unmeld` still run.
#[test]
fn hooks_run_is_refused_for_a_source_the_policy_locks_out() {
    // spec: POL-72 POL-12 POL-37
    let sb = Sandbox::new("locked-out");
    sb.write_and_commit("tools/fmt/run.sh", "echo one\n");
    sb.write_and_commit(
        "mind.toml",
        &format!(
            concat!(
                "[[hooks]]\nname = \"setup\"\nrun = \"{ran}\"\nevent = \"install\"\n\n",
                "[[hooks]]\nname = \"reg\"\nrun = \"{ran}\"\nevent = \"items\"\n\n",
                "[[hooks]]\nname = \"clean\"\nrun = \"{cleaned}\"\nevent = \"uninstall\"\n\n",
                "[[items]]\nkind = \"tool\"\nname = \"fmt\"\npath = \"tools/fmt\"\n",
                "build = \"{ran}\"\ninstall = \"{ran}\"\n",
            ),
            ran = sb.touch("ran.sentinel"),
            cleaned = sb.touch("cleaned.sentinel"),
        ),
    );
    let r = sb.mind(&["meld", &sb.source_spec(), "--yes"]);
    assert!(r.success, "meld: {}\n{}", r.stdout, r.stderr);

    let policy = sb.base.join("policy.toml");
    write(
        &policy,
        "[sources]\nlock = true\nallow = [\"github.com/other/*\"]\n",
    );
    let policy = policy.to_string_lossy().into_owned();
    let env = [("MIND_POLICY_FILE", policy.as_str())];
    for (target, event) in [
        ("locked-out", "install"),
        ("locked-out", "items"),
        ("locked-out#fmt", "install"),
        ("locked-out#fmt", "build"),
    ] {
        let args = ["hooks", "run", target, "--event", event, "--accept-hooks"];
        let r = sb.mind_env_stdin(&args, &env, "");
        assert!(
            !r.success && r.stderr.contains("not permitted by the managed policy"),
            "{args:?}: {}\n{}",
            r.stdout,
            r.stderr
        );
        assert!(r.stderr.contains("hint: managed policy at"), "{}", r.stderr);
        assert!(!sb.sentinel("ran.sentinel").exists(), "{args:?} ran a hook");
    }
    let args = [
        "hooks",
        "run",
        "locked-out",
        "--event",
        "uninstall",
        "--accept-hooks",
    ];
    let r = sb.mind_env_stdin(&args, &env, "");
    assert!(r.success, "{}\n{}", r.stdout, r.stderr);
    assert!(sb.sentinel("cleaned.sentinel").exists());
}

/// HOOK-110 / CLI-195: `--force` on `--event build` is a documented no-op --
/// the build path (`run_item_build`) reinstalls transactionally and never
/// consults the recorded-run filter that `--force` overrides, so passing
/// `--force` alongside `--event build` must behave identically to omitting it:
/// the item still rebuilds, and nothing misbehaves (no error, no double action,
/// no `HooksNotRun`). Guards against a future change that lets `--force` leak
/// into the build branch.
#[test]
fn hooks_run_item_build_with_force_is_a_benign_no_op() {
    // spec: HOOK-110 HOOK-103 CLI-195
    let sb = Sandbox::new("item-bld-force");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[items]]\n",
            "kind = \"skill\"\n",
            "name = \"builder\"\n",
            "path = \"skills/builder\"\n",
        ),
    );
    sb.write_and_commit(
        "skills/builder/SKILL.md",
        "---\ndescription: builder\n---\n# builder\n",
    );

    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);
    let r = sb.mind(&["learn", "builder"]);
    assert!(r.success, "learn: {}", r.stderr);

    // `--force` with `--event build`: must reinstall exactly as the plain build
    // event does, with no error and no HooksNotRun.
    let r = sb.mind(&[
        "hooks",
        "run",
        "--event",
        "build",
        "--force",
        "--accept-hooks=build",
        "item-bld-force#builder",
    ]);
    assert!(
        r.success,
        "--force on --event build must stay a benign no-op that still \
         reinstalls: {}\n{}",
        r.stdout, r.stderr
    );
    assert!(
        !r.stderr.contains("want of consent") && !r.stdout.contains("want of consent"),
        "--force on a build event must not fabricate a HooksNotRun: {}\n{}",
        r.stdout,
        r.stderr
    );
    let combined = format!("{}{}", r.stdout, r.stderr);
    assert!(
        combined.contains("rebuild")
            || combined.contains("reinstall")
            || combined.contains("builder"),
        "the build must still have happened under --force: {combined}"
    );
}
