use super::tty_seam::{as_args, remedy_argv};
use super::*;

// ---------------------------------------------------------------------------
// HOOK-108: does the tally's PREDICTION match what actually happened?
//
// `HookTally::offered` mirrors install.rs's decision ladder rather than
// observing it, so these tests pin the cases where a mirror could drift: the
// count is of hooks (not items), a hard failure outranks the tally, and a
// bypassed run really did run.
// ---------------------------------------------------------------------------

/// An item target under the bypass runs its hook and never reports
/// `HooksNotRun`: the tally's `ran += count` prediction must match reality.
/// (The pre-existing bypass test uses a SOURCE target, so this arm was
/// unexercised.)
#[test]
fn hooks_run_item_target_under_bypass_runs_and_reports_nothing() {
    // spec: HOOK-108 HOOK-102
    let sb = Sandbox::new("item-bypass");
    sb.write_and_commit(
        "mind.toml",
        &format!(
            concat!(
                "[[items]]\n",
                "kind = \"skill\"\n",
                "name = \"scanner\"\n",
                "path = \"skills/scanner\"\n",
                "install = \"{}\"\n",
            ),
            sb.touch("bypass-item-ran.sentinel")
        ),
    );
    sb.write_and_commit(
        "skills/scanner/SKILL.md",
        "---\ndescription: scanner\n---\n# scanner\n",
    );
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);
    let r = sb.mind(&["learn", "scanner"]);
    assert!(r.success, "learn: {}", r.stderr);

    let r = sb.mind(&[
        "hooks",
        "run",
        "--event",
        "install",
        "--accept-hooks=install,update,uninstall",
        "item-bypass#scanner",
    ]);
    assert!(r.success, "bypassed item run: {}\n{}", r.stdout, r.stderr);
    assert!(
        !r.stderr.contains("want of consent"),
        "a bypassed run consents to every hook: {}",
        r.stderr
    );
    assert!(
        sb.sentinel("bypass-item-ran.sentinel").exists(),
        "the tally counted the hook as RAN, so it had better have run: {}",
        r.stdout
    );
}

/// The tally counts HOOKS, not items: one item declaring two install hooks
/// (the `install` scalar plus an `[[items.hooks]]` entry, HOOK-86) reports two.
/// A tally that incremented per item would say `1`.
#[test]
fn hooks_run_item_with_two_install_hooks_counts_hooks_not_items() {
    // spec: HOOK-108 HOOK-102
    let sb = Sandbox::new("item-two-hooks");
    sb.write_and_commit(
        "mind.toml",
        &format!(
            concat!(
                "[[items]]\n",
                "kind = \"skill\"\n",
                "name = \"dual\"\n",
                "path = \"skills/dual\"\n",
                "install = \"{}\"\n",
                "\n",
                "[[items.hooks]]\n",
                "name = \"second\"\n",
                "run = \"{}\"\n",
                "event = \"install\"\n",
            ),
            sb.touch("dual-one.sentinel"),
            sb.touch("dual-two.sentinel"),
        ),
    );
    sb.write_and_commit("skills/dual/SKILL.md", "---\ndescription: d\n---\n# d\n");
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);
    let r = sb.mind(&["learn", "dual"]);
    assert!(r.success, "learn: {}", r.stderr);

    let r = sb.mind(&["hooks", "run", "--event", "install", "item-two-hooks#dual"]);
    assert!(!r.success, "must fail: {}\n{}", r.stdout, r.stderr);
    assert!(
        r.stderr.contains("2 hook(s) had work to do"),
        "one item with two install hooks must be counted as two: {}",
        r.stderr
    );

    // And the tally's own prediction holds: the bypassed re-run runs both.
    let argv = remedy_argv(&r.stderr);
    let redo = sb.mind(&as_args(&argv));
    assert!(redo.success, "remedy: {}\n{}", redo.stdout, redo.stderr);
    assert!(
        sb.sentinel("dual-one.sentinel").exists() && sb.sentinel("dual-two.sentinel").exists(),
        "both counted hooks must actually run: {}",
        redo.stdout
    );
}

/// A glob matching a mix of items with and without a hook for the event counts
/// only the ones that had work: `existed` must not be inflated by the hookless
/// item, whose branch returns before `offered` is reached.
#[test]
fn hooks_run_item_glob_over_mixed_items_counts_only_the_hooked_one() {
    // spec: HOOK-108 CLI-194
    let sb = Sandbox::new("item-mixed");
    sb.write_and_commit(
        "mind.toml",
        &format!(
            concat!(
                "[[items]]\n",
                "kind = \"skill\"\n",
                "name = \"alpha\"\n",
                "path = \"skills/alpha\"\n",
                "install = \"{}\"\n",
                "\n",
                "[[items]]\n",
                "kind = \"skill\"\n",
                "name = \"beta\"\n",
                "path = \"skills/beta\"\n",
            ),
            sb.touch("mixed-alpha.sentinel")
        ),
    );
    sb.write_and_commit("skills/alpha/SKILL.md", "---\ndescription: a\n---\n# a\n");
    sb.write_and_commit("skills/beta/SKILL.md", "---\ndescription: b\n---\n# b\n");
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);
    let r = sb.mind(&["learn", "alpha"]);
    assert!(r.success, "learn alpha: {}", r.stderr);
    let r = sb.mind(&["learn", "beta"]);
    assert!(r.success, "learn beta: {}", r.stderr);

    let r = sb.mind(&["hooks", "run", "--event", "install", "item-mixed#*"]);
    assert!(!r.success, "must fail: {}\n{}", r.stdout, r.stderr);
    assert!(
        r.stderr.contains("1 hook(s) had work to do"),
        "the hookless item must contribute nothing to the count: {}",
        r.stderr
    );
    assert!(
        r.stdout.contains("no install hooks declared"),
        "the hookless item is still reported as having nothing to do: {}",
        r.stdout
    );
}

/// A hook that fails outranks the tally: `HookFailed` propagates out of the
/// per-item loop before `nothing_could_consent` is consulted, so the reported
/// error is the failure, not "could not get consent". The tally had already
/// optimistically counted the hook as RAN, which is exactly the prediction that
/// would be wrong if the failure were swallowed.
#[test]
fn hooks_run_item_hook_failure_outranks_the_hooks_not_run_report() {
    // spec: HOOK-108 HOOK-102
    let sb = Sandbox::new("item-fails");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[items]]\n",
            "kind = \"skill\"\n",
            "name = \"boom\"\n",
            "path = \"skills/boom\"\n",
            "install = \"exit 3\"\n",
        ),
    );
    sb.write_and_commit("skills/boom/SKILL.md", "---\ndescription: b\n---\n# b\n");
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);
    let r = sb.mind(&["learn", "boom"]);
    assert!(r.success, "learn: {}", r.stderr);

    let r = sb.mind(&[
        "hooks",
        "run",
        "--event",
        "install",
        "--accept-hooks=install,update,uninstall",
        "item-fails#boom",
    ]);
    assert!(!r.success, "a failing hook must fail the run: {}", r.stdout);
    assert!(
        !r.stderr.contains("want of consent"),
        "the reported error must be the failure, not a consent report: {}",
        r.stderr
    );
    assert!(
        r.stderr.contains("hook") && r.stderr.contains("failed"),
        "the failure must be reported as a hook failure: {}",
        r.stderr
    );
}

/// Under a glob, the first failing item's hook stops the batch: the second
/// item's hook never runs. This pins that the `?` in the per-item loop is not
/// deferred to the end-of-run tally check.
#[test]
fn hooks_run_item_glob_stops_at_the_first_failing_hook() {
    // spec: HOOK-108 CLI-194
    let sb = Sandbox::new("item-halt");
    sb.write_and_commit(
        "mind.toml",
        &format!(
            concat!(
                // The manifest is a BTreeMap keyed `kind:name`, so `alpha`
                // is visited before `zeta`.
                "[[items]]\n",
                "kind = \"skill\"\n",
                "name = \"alpha\"\n",
                "path = \"skills/alpha\"\n",
                "install = \"{} && exit 3\"\n",
                "\n",
                "[[items]]\n",
                "kind = \"skill\"\n",
                "name = \"zeta\"\n",
                "path = \"skills/zeta\"\n",
                "install = \"{}\"\n",
            ),
            sb.touch("halt-alpha.sentinel"),
            sb.touch("halt-zeta.sentinel"),
        ),
    );
    sb.write_and_commit("skills/alpha/SKILL.md", "---\ndescription: a\n---\n# a\n");
    sb.write_and_commit("skills/zeta/SKILL.md", "---\ndescription: z\n---\n# z\n");
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);
    let r = sb.mind(&["learn", "alpha"]);
    assert!(r.success, "learn alpha: {}", r.stderr);
    let r = sb.mind(&["learn", "zeta"]);
    assert!(r.success, "learn zeta: {}", r.stderr);

    let r = sb.mind(&[
        "hooks",
        "run",
        "--event",
        "install",
        "--accept-hooks=install,update,uninstall",
        "item-halt#*",
    ]);
    assert!(
        !r.success,
        "the batch must fail: {}\n{}",
        r.stdout, r.stderr
    );
    assert!(
        sb.sentinel("halt-alpha.sentinel").exists(),
        "the first item's hook must have started: {}",
        r.stdout
    );
    assert!(
        !sb.sentinel("halt-zeta.sentinel").exists(),
        "a failure must stop the batch before the next item: {}",
        r.stdout
    );
}

/// An item whose install hook has already been run by `learn` is NOT offered
/// again by a later `hooks run --event install`: item hooks now carry a
/// run-commit record (HOOK-110), so -- exactly like a source install hook --
/// a repeat run sees nothing pending and settles to a clean exit 0 instead of
/// reporting `HooksNotRun` forever. This is the provisioning-script case
/// HOOK-110 fixes: `learn --accept-hooks=install,update,uninstall && hooks run`
/// must not fail on the second command for a hook the first already ran.
#[test]
fn item_install_hooks_get_an_already_ran_record_so_a_repeat_run_settles() {
    // spec: HOOK-110 HOOK-108 HOOK-107
    let sb = Sandbox::new("item-reco");
    sb.write_and_commit(
        "mind.toml",
        &format!(
            concat!(
                "[[items]]\n",
                "kind = \"skill\"\n",
                "name = \"scanner\"\n",
                "path = \"skills/scanner\"\n",
                "install = \"{}\"\n",
            ),
            sb.touch("reco.sentinel")
        ),
    );
    sb.write_and_commit("skills/scanner/SKILL.md", "---\ndescription: s\n---\n# s\n");
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);
    let r = sb.mind(&[
        "learn",
        "scanner",
        "--accept-hooks=install,update,uninstall",
    ]);
    assert!(r.success, "learn: {}", r.stderr);
    assert!(
        sb.sentinel("reco.sentinel").exists(),
        "learn with the bypass must have run the item hook"
    );

    // Twice, to show the settled state holds, not just on the first retry.
    for attempt in 1..=2 {
        let r = sb.mind(&["hooks", "run", "--event", "install", "item-reco#scanner"]);
        assert!(
            r.success,
            "attempt {attempt}: an item hook already run by learn must not be \
             re-offered: {}\n{}",
            r.stdout, r.stderr
        );
        assert!(
            !r.stderr.contains("had work to do"),
            "attempt {attempt}: {}",
            r.stderr
        );
    }
}

/// A record from the OLD commit does not suppress the install hook after
/// `upgrade` moves the item to a NEW commit (HOOK-110): `upgrade` builds a
/// completely fresh manifest record for the upgraded item (the same fresh
/// record an ordinary `learn` would build), so the item's install hook is
/// re-offered whenever its source or its own content advances (HOOK-81/84),
/// exactly as before this fix -- the new record just happens to be tied to
/// the new commit instead of carrying no record at all.
#[test]
fn hooks_run_item_install_hook_pending_again_after_upgrade_to_a_new_commit() {
    // spec: HOOK-110
    let sb = Sandbox::new("item-upg");
    sb.write_and_commit(
        "mind.toml",
        &format!(
            concat!(
                "[[items]]\n",
                "kind = \"skill\"\n",
                "name = \"scanner\"\n",
                "path = \"skills/scanner\"\n",
                "install = \"{}\"\n",
            ),
            sb.touch("upg.sentinel")
        ),
    );
    sb.write_and_commit("skills/scanner/SKILL.md", "---\ndescription: s\n---\n# s\n");
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);
    let r = sb.mind(&[
        "learn",
        "scanner",
        "--accept-hooks=install,update,uninstall",
    ]);
    assert!(r.success, "learn: {}", r.stderr);
    assert!(
        sb.sentinel("upg.sentinel").exists(),
        "learn with the bypass must have run the item hook"
    );

    // Immediately after: the hook already ran at the current commit, so
    // nothing is pending.
    let r = sb.mind(&["hooks", "run", "--event", "install", "item-upg#scanner"]);
    assert!(
        r.success,
        "before upgrade, nothing should be pending: {}\n{}",
        r.stdout, r.stderr
    );

    // Bump the item's content (a new commit + new hash), then upgrade
    // (non-TTY, no bypass): the install hook is re-offered and skipped, but
    // the item is now recorded at the NEW commit.
    sb.write_and_commit(
        "skills/scanner/SKILL.md",
        "---\ndescription: s2\n---\n# s\n",
    );
    let r = sb.mind(&["upgrade", "--yes"]);
    assert!(r.success, "upgrade: {}\n{}", r.stdout, r.stderr);

    // The stale record from the OLD commit must not suppress the item's hook
    // at the NEW commit: a repeat `hooks run` must find it pending again.
    let r = sb.mind(&["hooks", "run", "--event", "install", "item-upg#scanner"]);
    assert!(
        !r.success,
        "after upgrade to a new commit, the install hook must be pending \
         again, not suppressed by the old commit's record: {}\n{}",
        r.stdout, r.stderr
    );
    assert!(
        r.stderr.contains("1 hook(s) had work to do"),
        "{}",
        r.stderr
    );
}

/// `--force` on an ITEM target re-runs an install hook already recorded as
/// run at the item's current commit (HOOK-110), exactly like `--force` on a
/// source target (`hooks_run_source_install_force_reruns_hook`): without
/// `--force`, a repeat `hooks run` on the same commit finds nothing pending
/// and settles to exit 0; with it, the hook is offered (and, under the
/// bypass, run) again regardless of the recorded commit.
#[test]
fn hooks_run_item_force_reruns_an_already_recorded_install_hook() {
    // spec: HOOK-110 CLI-195
    let sb = Sandbox::new("item-force");
    sb.write_and_commit(
        "mind.toml",
        &format!(
            concat!(
                "[[items]]\n",
                "kind = \"skill\"\n",
                "name = \"scanner\"\n",
                "path = \"skills/scanner\"\n",
                "install = \"{}\"\n",
            ),
            sb.touch("force.sentinel")
        ),
    );
    sb.write_and_commit("skills/scanner/SKILL.md", "---\ndescription: s\n---\n# s\n");
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);
    let r = sb.mind(&[
        "learn",
        "scanner",
        "--accept-hooks=install,update,uninstall",
    ]);
    assert!(r.success, "learn: {}", r.stderr);

    // Plain repeat: the hook already ran at the current commit, so nothing is
    // pending and the run settles to exit 0 without re-running it.
    let r = sb.mind(&["hooks", "run", "--event", "install", "item-force#scanner"]);
    assert!(
        r.success,
        "a repeat run with no --force must find nothing pending: {}\n{}",
        r.stdout, r.stderr
    );
    assert!(
        !r.stdout.contains("running install hook"),
        "a plain repeat run must not re-run the already-recorded hook: {}",
        r.stdout
    );

    // `--force`, still under the bypass so it can actually complete
    // unattended: the recorded hook is offered AND run again, despite being
    // recorded at the item's current (unchanged) commit.
    let r = sb.mind(&[
        "hooks",
        "run",
        "--event",
        "install",
        "--force",
        "--accept-hooks=install,update,uninstall",
        "item-force#scanner",
    ]);
    assert!(
        r.success,
        "--force must re-offer and (under the bypass) re-run the recorded \
         hook: {}\n{}",
        r.stdout, r.stderr
    );
    assert!(
        r.stdout.contains("running install hook"),
        "--force must have re-run the item's install hook, not filtered it \
         out as already-recorded: {}",
        r.stdout
    );
}

/// The HOOK-108 accounting side of the same fix: `--force` on an item target
/// makes an already-recorded hook count toward `existed` again, so a non-TTY
/// `--force` run (no bypass) reports `HooksNotRun` instead of settling to
/// exit 0 -- proving the hook was genuinely re-OFFERED (and skipped for want
/// of consent), not just silently skipped by the HOOK-110 filter as before.
#[test]
fn hooks_run_item_force_on_already_ran_hook_in_non_tty_is_hooks_not_run() {
    // spec: HOOK-110 HOOK-108
    let sb = Sandbox::new("item-force-nontty");
    sb.write_and_commit(
        "mind.toml",
        &format!(
            concat!(
                "[[items]]\n",
                "kind = \"skill\"\n",
                "name = \"scanner\"\n",
                "path = \"skills/scanner\"\n",
                "install = \"{}\"\n",
            ),
            sb.touch("force-nontty.sentinel")
        ),
    );
    sb.write_and_commit("skills/scanner/SKILL.md", "---\ndescription: s\n---\n# s\n");
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);
    let r = sb.mind(&[
        "learn",
        "scanner",
        "--accept-hooks=install,update,uninstall",
    ]);
    assert!(r.success, "learn: {}", r.stderr);

    // Without --force, nothing is pending, so the run stays exit 0.
    let r = sb.mind(&[
        "hooks",
        "run",
        "--event",
        "install",
        "item-force-nontty#scanner",
    ]);
    assert!(
        r.success,
        "no --force: nothing pending: {}\n{}",
        r.stdout, r.stderr
    );

    // With --force in a non-TTY run (no bypass): the hook is re-offered, has
    // no way to get consent, and the run reports HooksNotRun rather than a
    // silent exit 0.
    let r = sb.mind(&[
        "hooks",
        "run",
        "--event",
        "install",
        "--force",
        "item-force-nontty#scanner",
    ]);
    assert!(
        !r.success,
        "--force re-offers the recorded hook, which then has no consent \
         available in non-TTY: {}\n{}",
        r.stdout, r.stderr
    );
    assert!(
        r.stderr.contains("1 hook(s) had work to do"),
        "{}",
        r.stderr
    );
}

/// `forget` drops the whole manifest entry, so an already-ran hook's record
/// (HOOK-110) does not survive it: a `forget` followed by a fresh `learn`
/// starts with no record at all, exactly like the item had never been
/// installed. Guards against a naive implementation that kept the record
/// keyed by something other than the manifest entry itself (e.g. a
/// source-wide table) and so leaked it across a forget/re-learn cycle.
#[test]
fn hooks_run_item_install_hook_record_does_not_survive_forget_and_relearn() {
    // spec: HOOK-110
    let sb = Sandbox::new("item-forget");
    sb.write_and_commit(
        "mind.toml",
        &format!(
            concat!(
                "[[items]]\n",
                "kind = \"skill\"\n",
                "name = \"scanner\"\n",
                "path = \"skills/scanner\"\n",
                "install = \"{}\"\n",
            ),
            sb.touch("forget.sentinel")
        ),
    );
    sb.write_and_commit("skills/scanner/SKILL.md", "---\ndescription: s\n---\n# s\n");
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);
    let r = sb.mind(&[
        "learn",
        "scanner",
        "--accept-hooks=install,update,uninstall",
    ]);
    assert!(r.success, "learn: {}", r.stderr);

    // Already ran at the current commit: nothing pending.
    let r = sb.mind(&["hooks", "run", "--event", "install", "item-forget#scanner"]);
    assert!(r.success, "before forget: {}\n{}", r.stdout, r.stderr);

    let r = sb.mind(&["forget", "scanner"]);
    assert!(r.success, "forget: {}\n{}", r.stdout, r.stderr);
    // A plain (non-TTY, no bypass) re-learn skips the hook and records
    // ran_at = None; if the old record had survived at the same commit it
    // would read as "already ran" and this would incorrectly stay exit 0.
    let r = sb.mind(&["learn", "scanner"]);
    assert!(r.success, "relearn: {}\n{}", r.stdout, r.stderr);

    let r = sb.mind(&["hooks", "run", "--event", "install", "item-forget#scanner"]);
    assert!(
        !r.success,
        "a re-learned item must start with no run record, not one carried \
         over from before forget: {}\n{}",
        r.stdout, r.stderr
    );
    assert!(
        r.stderr.contains("1 hook(s) had work to do"),
        "{}",
        r.stderr
    );
}

/// An INTERACTIVE (TTY) decline of an item install hook records `ran_at = null`,
/// NOT `ran_at = <commit>` (HOOK-110). A decline is the user's own choice, so it
/// is exit 0 (not a consent failure), the hook's side effect never runs, and --
/// crucially -- the persisted record must NOT mark the hook as run: a later
/// non-TTY `hooks run` must still find it pending. A bug that recorded a declined
/// hook as `ran_at = Some(commit)` would suppress it forever, exactly the failure
/// mode HOOK-110 fixes in the opposite direction. Reaches the interactive branch
/// through the `MIND_TTY` seam (HOOK-109) with a scripted "n" (skip) reply.
#[test]
fn hooks_run_item_install_hook_interactive_decline_records_not_run() {
    // spec: HOOK-110 HOOK-109
    let sb = Sandbox::new("item-decline");
    sb.write_and_commit(
        "mind.toml",
        &format!(
            concat!(
                "[[items]]\n",
                "kind = \"skill\"\n",
                "name = \"scanner\"\n",
                "path = \"skills/scanner\"\n",
                "install = \"{}\"\n",
            ),
            sb.touch("decline.sentinel")
        ),
    );
    sb.write_and_commit("skills/scanner/SKILL.md", "---\ndescription: s\n---\n# s\n");
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);
    // Plain (non-TTY) learn: the hook is offered and skipped (ran_at = None), so
    // it is still pending for the interactive run below.
    let r = sb.mind(&["learn", "scanner"]);
    assert!(r.success, "learn: {}", r.stderr);

    // Interactive (MIND_TTY=1) `hooks run`, declining the required hook with "n".
    let (r, timed_out) = sb.mind_env_stdin_bounded(
        &["hooks", "run", "--event", "install", "item-decline#scanner"],
        &[("MIND_TTY", "1")],
        "n\n",
        60,
    );
    assert!(
        !timed_out,
        "the run must terminate: {}\n{}",
        r.stdout, r.stderr
    );
    assert!(
        r.success,
        "an interactive decline is the user's choice, not a consent failure, so \
         it must exit 0: {}\n{}",
        r.stdout, r.stderr
    );
    assert!(
        !sb.sentinel("decline.sentinel").exists(),
        "a declined hook must not run its side effect: {}",
        r.stdout
    );

    // The manifest must record the declined hook as NOT run (ran_at = null),
    // never as run at the current commit.
    let manifest =
        std::fs::read_to_string(sb.mind_home.join("manifest.json")).expect("read manifest.json");
    assert!(
        manifest.contains("\"install_hooks\""),
        "the item's manifest record must carry an install_hooks field: {manifest}"
    );
    assert!(
        manifest.contains("\"ran_at\": null"),
        "a declined item install hook must be recorded with ran_at = null, not \
         a commit: {manifest}"
    );

    // Proof the record did not suppress the hook: a later non-TTY `hooks run`
    // still finds it pending (exit 1). Had the decline recorded ran_at =
    // Some(commit), this would wrongly settle to exit 0.
    let r = sb.mind(&["hooks", "run", "--event", "install", "item-decline#scanner"]);
    assert!(
        !r.success,
        "a declined (not run) hook must stay pending on a later non-TTY run: \
         {}\n{}",
        r.stdout, r.stderr
    );
    assert!(
        r.stderr.contains("1 hook(s) had work to do"),
        "{}",
        r.stderr
    );
}

/// The partial-failure record path (HOOK-110): when an item declares several
/// install hooks and a LATER one fails, the records of the hooks that already
/// ran (or were offered) before the failure survive, so an EARLIER hook that
/// already ran its side effect is NOT re-offered (or re-run) on a later
/// `hooks run` retry.
///
/// This mirrors the source-hook path, which persists the records of the hooks
/// that ran before saving-and-propagating a mid-batch failure
/// (`run_source_hooks`, "propagate the error after saving whatever was recorded
/// so far", HOOK-53). For an ITEM `hooks run` the item stays installed on a
/// hook failure, so a dropped record for an already-run earlier hook would
/// mean its side effect runs again next time; this test pins that it does not.
/// The `learn`/`upgrade` path is unaffected: a hook failure there rolls the
/// whole item back, so there is genuinely no record to keep
/// (`run_item_install_hooks` in `src/install/hooks.rs`, used only by that path,
/// still discards on error).
#[test]
fn hooks_run_item_partial_failure_keeps_the_records_of_hooks_that_already_ran() {
    // spec: HOOK-110 HOOK-108
    let sb = Sandbox::new("item-partial");
    let counter = sb.sentinel("partial-counter").display().to_string();
    sb.write_and_commit(
        "mind.toml",
        &format!(
            concat!(
                "[[items]]\n",
                "kind = \"skill\"\n",
                "name = \"scanner\"\n",
                "path = \"skills/scanner\"\n",
                // First install hook (the scalar shorthand): appends one byte to
                // a counter file each time it runs. Idempotent-looking, but the
                // file length is an observable run count.
                "install = \"sh -c 'printf x >> {}'\"\n",
                "\n",
                // Second install hook: always fails, aborting the batch AFTER the
                // first hook already ran.
                "[[items.hooks]]\n",
                "name = \"boom\"\n",
                "run = \"exit 7\"\n",
                "event = \"install\"\n",
            ),
            counter,
        ),
    );
    sb.write_and_commit("skills/scanner/SKILL.md", "---\ndescription: s\n---\n# s\n");
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);
    // Plain (non-TTY) learn: both hooks are skipped (recorded ran_at = None), so
    // the item installs clean and both hooks are still pending.
    let r = sb.mind(&["learn", "scanner"]);
    assert!(r.success, "learn: {}\n{}", r.stdout, r.stderr);
    assert!(
        !std::path::Path::new(&counter).exists(),
        "the counting hook must not have run during a plain learn"
    );

    // First bypass run: hook 1 runs (counter = 1 byte), hook 2 fails -> error.
    let r = sb.mind(&[
        "hooks",
        "run",
        "--event",
        "install",
        "--accept-hooks=install,update,uninstall",
        "item-partial#scanner",
    ]);
    assert!(
        !r.success,
        "the batch must fail on hook 2: {}\n{}",
        r.stdout, r.stderr
    );
    let after_first = std::fs::read(&counter).expect("counter after first run");
    assert_eq!(
        after_first.len(),
        1,
        "hook 1 must have run exactly once so far"
    );

    // The manifest must already carry hook 1's record with a non-null ran_at,
    // persisted even though the batch as a whole errored on hook 2. (Hook 2's
    // own entry legitimately stays ran_at = null: the plain `learn` above
    // recorded it as skipped, and it never ran to completion in the bypass
    // run either, since it errored.)
    let manifest =
        std::fs::read_to_string(sb.mind_home.join("manifest.json")).expect("read manifest.json");
    let doc: serde_json::Value =
        serde_json::from_str(&manifest).expect("manifest.json is valid JSON");
    let install_hooks = doc["items"]["skill:scanner"]["install_hooks"]
        .as_array()
        .expect("skill:scanner has an install_hooks array");
    let counting_hook = install_hooks
        .iter()
        .find(|h| {
            h["command"]
                .as_str()
                .unwrap_or_default()
                .contains("printf x")
        })
        .expect("the counting hook is recorded in install_hooks");
    assert!(
        counting_hook["ran_at"].is_string(),
        "the counting hook ran, so it must be recorded with ran_at = Some(commit), \
         not null: {manifest}"
    );

    // Second bypass run: hook 1's record survived the first batch's failure, so
    // it is NOT re-offered; only hook 2 (still failing) runs, and the counter
    // stays at 1.
    let r = sb.mind(&[
        "hooks",
        "run",
        "--event",
        "install",
        "--accept-hooks=install,update,uninstall",
        "item-partial#scanner",
    ]);
    assert!(
        !r.success,
        "the batch must fail again on hook 2: {}\n{}",
        r.stdout, r.stderr
    );
    let after_second = std::fs::read(&counter).expect("counter after second run");
    assert_eq!(
        after_second.len(),
        1,
        "the earlier hook's record must have survived the first batch's \
         failure, so it must NOT be offered (or re-run) again"
    );
}

/// The partial-failure record path over a batch LONGER than two hooks
/// (HOOK-110): with a mid-batch failure, EVERY hook that ran before the failing
/// one must keep its record, not just the one immediately preceding the failure.
///
/// The two-hook sibling test above can only exercise a single pre-failure hook,
/// so it cannot distinguish "persist every prior record" from "persist the last
/// prior record". This uses THREE hooks -- two independent side-effect counters
/// then a failing hook -- and pins that both counters are recorded as run and
/// neither is re-offered (re-run) on retry. An off-by-one in the accumulation
/// (e.g. only the record for the hook immediately before the failure surviving)
/// would leave the FIRST counter unrecorded, so a retry would re-run it and its
/// counter would tick to 2.
#[test]
fn hooks_run_item_partial_failure_in_a_long_batch_keeps_every_earlier_record() {
    // spec: HOOK-110 HOOK-108
    let sb = Sandbox::new("item-long");
    let counter1 = sb.sentinel("long-counter-1").display().to_string();
    let counter2 = sb.sentinel("long-counter-2").display().to_string();
    sb.write_and_commit(
        "mind.toml",
        &format!(
            concat!(
                "[[items]]\n",
                "kind = \"skill\"\n",
                "name = \"scanner\"\n",
                "path = \"skills/scanner\"\n",
                // Hook 1 (scalar shorthand, folds in first): appends a byte to
                // counter 1 each time it runs.
                "install = \"sh -c 'printf x >> {c1}'\"\n",
                "\n",
                // Hook 2 (first array entry): appends a byte to counter 2.
                "[[items.hooks]]\n",
                "name = \"second\"\n",
                "run = \"sh -c 'printf x >> {c2}'\"\n",
                "event = \"install\"\n",
                "\n",
                // Hook 3 (second array entry): always fails, aborting the batch
                // AFTER hooks 1 and 2 have both run.
                "[[items.hooks]]\n",
                "name = \"boom\"\n",
                "run = \"exit 7\"\n",
                "event = \"install\"\n",
            ),
            c1 = counter1,
            c2 = counter2,
        ),
    );
    sb.write_and_commit("skills/scanner/SKILL.md", "---\ndescription: s\n---\n# s\n");
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);
    let r = sb.mind(&["learn", "scanner"]);
    assert!(r.success, "learn: {}\n{}", r.stdout, r.stderr);

    // First bypass run: hooks 1 and 2 both run (each counter = 1 byte), hook 3
    // fails -> error.
    let r = sb.mind(&[
        "hooks",
        "run",
        "--event",
        "install",
        "--accept-hooks=install,update,uninstall",
        "item-long#scanner",
    ]);
    assert!(
        !r.success,
        "the batch must fail on hook 3: {}\n{}",
        r.stdout, r.stderr
    );
    assert_eq!(
        std::fs::read(&counter1)
            .expect("counter1 after first run")
            .len(),
        1,
        "hook 1 must have run exactly once so far"
    );
    assert_eq!(
        std::fs::read(&counter2)
            .expect("counter2 after first run")
            .len(),
        1,
        "hook 2 must have run exactly once so far"
    );

    // Both earlier hooks' records must have persisted with a non-null ran_at,
    // even though the batch as a whole errored on hook 3. This is the off-by-one
    // guard: dropping the FIRST record (keeping only the one immediately before
    // the failure) would leave hook 1 with ran_at = null.
    let manifest =
        std::fs::read_to_string(sb.mind_home.join("manifest.json")).expect("read manifest.json");
    let doc: serde_json::Value =
        serde_json::from_str(&manifest).expect("manifest.json is valid JSON");
    let install_hooks = doc["items"]["skill:scanner"]["install_hooks"]
        .as_array()
        .expect("skill:scanner has an install_hooks array");
    for (needle, which) in [("long-counter-1", "hook 1"), ("long-counter-2", "hook 2")] {
        let rec = install_hooks
            .iter()
            .find(|h| h["command"].as_str().unwrap_or_default().contains(needle))
            .unwrap_or_else(|| panic!("{which} is recorded in install_hooks: {manifest}"));
        assert!(
            rec["ran_at"].is_string(),
            "{which} ran, so it must be recorded with ran_at = Some(commit): {manifest}"
        );
    }

    // Second bypass run: hooks 1 and 2 are filtered out (already ran at the
    // current commit), so ONLY hook 3 runs again and fails. Both counters stay
    // at 1 -- proof that neither earlier record was dropped.
    let r = sb.mind(&[
        "hooks",
        "run",
        "--event",
        "install",
        "--accept-hooks=install,update,uninstall",
        "item-long#scanner",
    ]);
    assert!(
        !r.success,
        "the batch must fail again on hook 3: {}\n{}",
        r.stdout, r.stderr
    );
    assert_eq!(
        std::fs::read(&counter1)
            .expect("counter1 after second run")
            .len(),
        1,
        "hook 1's record must have survived, so it must NOT be re-run"
    );
    assert_eq!(
        std::fs::read(&counter2)
            .expect("counter2 after second run")
            .len(),
        1,
        "hook 2's record must have survived, so it must NOT be re-run"
    );
}

/// Retry accounting after a partial failure (HOOK-108 / HOOK-110): once an
/// earlier hook's run is recorded, a later non-TTY `hooks run` must offer only
/// the still-pending hook, and the HOOK-108 tally must NOT count the filtered-out
/// already-ran hook. Observed through the `HooksNotRun` "N hook(s) had work to
/// do" count: after hook 1 ran and hook 2 is skipped for want of consent, the
/// count must be 1, not 2. Were the already-ran hook still counted, the message
/// would report 2.
#[test]
fn hooks_run_item_retry_tally_excludes_the_already_ran_hook() {
    // spec: HOOK-108 HOOK-110
    let sb = Sandbox::new("item-retry-tally");
    let counter = sb.sentinel("retry-counter").display().to_string();
    sb.write_and_commit(
        "mind.toml",
        &format!(
            concat!(
                "[[items]]\n",
                "kind = \"skill\"\n",
                "name = \"scanner\"\n",
                "path = \"skills/scanner\"\n",
                // Hook 1: a side effect, recorded as run under the bypass below.
                "install = \"sh -c 'printf x >> {}'\"\n",
                "\n",
                // Hook 2: always fails, so the first (bypass) run aborts here and
                // hook 2 is never recorded as run.
                "[[items.hooks]]\n",
                "name = \"boom\"\n",
                "run = \"exit 7\"\n",
                "event = \"install\"\n",
            ),
            counter,
        ),
    );
    sb.write_and_commit("skills/scanner/SKILL.md", "---\ndescription: s\n---\n# s\n");
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);
    let r = sb.mind(&["learn", "scanner"]);
    assert!(r.success, "learn: {}\n{}", r.stdout, r.stderr);

    // Bypass run: hook 1 runs (recorded ran_at = commit), hook 2 fails.
    let r = sb.mind(&[
        "hooks",
        "run",
        "--event",
        "install",
        "--accept-hooks=install,update,uninstall",
        "item-retry-tally#scanner",
    ]);
    assert!(!r.success, "hook 2 must fail: {}\n{}", r.stdout, r.stderr);
    assert_eq!(
        std::fs::read(&counter).expect("counter").len(),
        1,
        "hook 1 must have run once"
    );

    // Non-TTY retry (no bypass): hook 1 is filtered out (already ran), hook 2 is
    // offered and skipped for want of consent. The tally therefore existed = 1,
    // ran = 0, skipped = 1 -> HooksNotRun reporting exactly ONE skipped hook.
    let r = sb.mind(&[
        "hooks",
        "run",
        "--event",
        "install",
        "item-retry-tally#scanner",
    ]);
    assert!(
        !r.success,
        "the pending hook 2 has no consent in a non-TTY run: {}\n{}",
        r.stdout, r.stderr
    );
    assert!(
        r.stderr.contains("1 hook(s) had work to do"),
        "the already-ran hook 1 must be filtered out of the tally, so exactly 1 \
         hook is reported skipped, not 2: {}",
        r.stderr
    );
    assert!(
        !r.stderr.contains("2 hook(s) had work to do"),
        "the already-ran hook must not be re-counted: {}",
        r.stderr
    );
    // The retry did not re-run hook 1's side effect.
    assert_eq!(
        std::fs::read(&counter).expect("counter after retry").len(),
        1,
        "the non-TTY retry must not re-run hook 1"
    );
}

// ---------------------------------------------------------------------------
// HOOK-108 boundary: --event build stays outside the accounting.
// ---------------------------------------------------------------------------

/// `--event build` re-installs the item transactionally, which runs the BUILD
/// hook only. An item that declares both a build and an install hook has its
/// install hook left alone, so a "rebuild" does not re-apply the install side
/// effect. Pinned because the two hooks read as a pair in `mind.toml` and the
/// asymmetry is invisible from the CLI.
#[test]
fn hooks_run_item_build_does_not_rerun_the_items_install_hook() {
    // spec: HOOK-103 HOOK-108
    let sb = Sandbox::new("build-vs-install");
    sb.write_and_commit(
        "mind.toml",
        &format!(
            concat!(
                "[[items]]\n",
                "kind = \"tool\"\n",
                "name = \"builder\"\n",
                "path = \"tools/builder\"\n",
                "build = \"{}\"\n",
                "install = \"{}\"\n",
            ),
            sb.touch("built.sentinel"),
            sb.touch("installed.sentinel"),
        ),
    );
    sb.write_and_commit("tools/builder/run.sh", "#!/bin/sh\necho hi\n");
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);
    let r = sb.mind(&["learn", "builder"]);
    assert!(r.success, "learn: {}", r.stderr);
    assert!(
        !sb.sentinel("built.sentinel").exists() && !sb.sentinel("installed.sentinel").exists(),
        "a non-TTY learn skips both hooks"
    );

    let r = sb.mind(&[
        "hooks",
        "run",
        "--event",
        "build",
        "--accept-hooks=build",
        "build-vs-install#builder",
    ]);
    assert!(r.success, "build run: {}\n{}", r.stdout, r.stderr);
    assert!(
        sb.sentinel("built.sentinel").exists(),
        "the build hook must have run under its own bypass flag: {}",
        r.stdout
    );
    assert!(
        !sb.sentinel("installed.sentinel").exists(),
        "a --event build run must not re-run the item's INSTALL hook: {}",
        r.stdout
    );
}

/// `--event build` over a glob mixing an item with a build hook and one
/// without: the hookless item is a plain transactional re-install and the run
/// stays exit 0 (the HOOK-108 predicate is never consulted on this path, even
/// though the build hook was skipped for want of a terminal).
#[test]
fn hooks_run_item_build_glob_over_mixed_items_stays_exit_zero() {
    // spec: HOOK-103 HOOK-108 CLI-194
    let sb = Sandbox::new("build-mixed");
    sb.write_and_commit(
        "mind.toml",
        &format!(
            concat!(
                "[[items]]\n",
                "kind = \"tool\"\n",
                "name = \"alpha\"\n",
                "path = \"tools/alpha\"\n",
                "build = \"{}\"\n",
                "\n",
                "[[items]]\n",
                "kind = \"tool\"\n",
                "name = \"zeta\"\n",
                "path = \"tools/zeta\"\n",
            ),
            sb.touch("mixed-build.sentinel")
        ),
    );
    sb.write_and_commit("tools/alpha/run.sh", "#!/bin/sh\n");
    sb.write_and_commit("tools/zeta/run.sh", "#!/bin/sh\n");
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);
    let r = sb.mind(&["learn", "alpha"]);
    assert!(r.success, "learn alpha: {}", r.stderr);
    let r = sb.mind(&["learn", "zeta"]);
    assert!(r.success, "learn zeta: {}", r.stderr);

    let r = sb.mind(&["hooks", "run", "--event", "build", "build-mixed#*"]);
    assert!(
        r.success,
        "a build run over a mixed glob stays exit 0 even with the build hook \
         skipped: {}\n{}",
        r.stdout, r.stderr
    );
    assert!(
        !sb.sentinel("mixed-build.sentinel").exists(),
        "the build hook is still skipped in a non-TTY run: {}",
        r.stdout
    );
    assert!(
        r.stdout.contains("rebuilding tool:alpha") && r.stdout.contains("rebuilding tool:zeta"),
        "both matched items must be re-installed: {}",
        r.stdout
    );
}

/// CLI-222 over a MULTI-match item glob: the tally accumulates across every
/// matched item and stdout is still ONE document. The implementor exercised
/// only single-match targets, where a per-item emit and an accumulate-then-emit
/// are indistinguishable.
#[test]
fn hooks_run_json_item_glob_accumulates_one_tally_over_all_matches() {
    // spec: CLI-217 CLI-222 HOOK-108 CLI-194
    let sb = Sandbox::new("tally-glob");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[items]]\n",
            "kind = \"tool\"\n",
            "name = \"alpha\"\n",
            "path = \"tools/alpha\"\n",
            "install = \"echo a\"\n",
            "\n",
            "[[items]]\n",
            "kind = \"tool\"\n",
            "name = \"zeta\"\n",
            "path = \"tools/zeta\"\n",
            "install = \"echo z\"\n",
        ),
    );
    sb.write_and_commit("tools/alpha/run.sh", "#!/bin/sh\n");
    sb.write_and_commit("tools/zeta/run.sh", "#!/bin/sh\n");
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    // Plain (non-TTY) learn: the install hooks are recorded as SKIPPED
    // (ran_at = None, HOOK-110), still pending below. Learning with the bypass
    // would have already run and recorded them, filtering them out of the
    // `hooks run` below (which is exactly what HOOK-110 fixes) and defeating
    // this test's purpose (accumulating a nonzero tally across a glob).
    assert!(sb.mind(&["learn", "*"]).success);

    let r = sb.mind(&[
        "--json",
        "hooks",
        "run",
        "--event",
        "install",
        "--accept-hooks=install,update,uninstall",
        "tally-glob#*",
    ]);
    assert!(
        r.success,
        "hooks run --json glob: {} {}",
        r.stdout, r.stderr
    );
    let doc: serde_json::Value = serde_json::from_str(r.stdout.trim()).unwrap_or_else(|e| {
        panic!(
            "a multi-item glob must still be ONE document ({e}): {:?}",
            r.stdout
        )
    });
    assert_eq!(doc["action"], "hooks-run", "{doc}");
    assert_eq!(doc["target"], "tally-glob#*", "{doc}");
    assert_eq!(doc["existed"], 2, "one hook per matched item: {doc}");
    assert_eq!(doc["ran"], 2, "{doc}");
    assert_eq!(doc["skipped"], 0, "{doc}");
}

/// CLI-222 says `--event build`'s tally is always zero. Driven over a two-item
/// glob so the claim is pinned where it would be easiest to get wrong (two
/// items really were rebuilt, and the counts still read zero), and so the
/// `rebuilding ...` progress lines -- plain `println!`s -- are proven to land
/// on stderr rather than corrupting the document.
#[test]
fn hooks_run_json_build_event_answers_with_a_zeroed_tally() {
    // spec: CLI-217 CLI-222 HOOK-103
    let sb = Sandbox::new("tally-build");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[items]]\n",
            "kind = \"tool\"\n",
            "name = \"alpha\"\n",
            "path = \"tools/alpha\"\n",
            "\n",
            "[[items]]\n",
            "kind = \"tool\"\n",
            "name = \"zeta\"\n",
            "path = \"tools/zeta\"\n",
        ),
    );
    sb.write_and_commit("tools/alpha/run.sh", "#!/bin/sh\n");
    sb.write_and_commit("tools/zeta/run.sh", "#!/bin/sh\n");
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    assert!(sb.mind(&["learn", "*"]).success);

    let r = sb.mind(&[
        "--json",
        "hooks",
        "run",
        "--event",
        "build",
        "tally-build#*",
    ]);
    assert!(
        r.success,
        "hooks run --json build: {} {}",
        r.stdout, r.stderr
    );
    let doc: serde_json::Value = serde_json::from_str(r.stdout.trim())
        .unwrap_or_else(|e| panic!("one JSON document ({e}): {:?}", r.stdout));
    assert_eq!(doc["event"], "build", "{doc}");
    assert_eq!(
        doc["existed"], 0,
        "a build run has no hook-by-hook count: {doc}"
    );
    assert_eq!(doc["ran"], 0, "{doc}");
    assert_eq!(doc["skipped"], 0, "{doc}");
    assert!(
        r.stderr.contains("rebuilding tool:alpha") && r.stderr.contains("rebuilding tool:zeta"),
        "both rebuild lines must reach the user on stderr: {:?}",
        r.stderr
    );
}

/// An install hook already recorded at the current commit is not even
/// considered (HOOK-101's already-ran skip is a `continue` BEFORE the tally is
/// bumped), so a repeat `hooks run --json` reports `existed: 0` -- the same
/// zeroed document as "no hooks declared", and distinguishable from the first
/// run's `existed: 1, ran: 1`. Pins that the "nothing to do" document really is
/// reachable from a source that HAS hooks, not just from one that has none.
#[test]
fn hooks_run_json_already_ran_hook_answers_with_a_zeroed_tally() {
    // spec: CLI-222 HOOK-101 HOOK-107
    let sb = Sandbox::new("tally-again");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[hooks]]\n",
            "name = \"setup\"\n",
            "run = \"echo setup\"\n",
            "event = \"install\"\n",
        ),
    );
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );

    let first = sb.mind(&[
        "--json",
        "hooks",
        "run",
        "--accept-hooks=install,update,uninstall",
        "tally-again",
    ]);
    assert!(
        first.success,
        "first run: {} {}",
        first.stdout, first.stderr
    );
    let doc: serde_json::Value = serde_json::from_str(first.stdout.trim())
        .unwrap_or_else(|e| panic!("one JSON document ({e}): {:?}", first.stdout));
    assert_eq!(doc["existed"], 1, "{doc}");
    assert_eq!(doc["ran"], 1, "{doc}");

    let again = sb.mind(&[
        "--json",
        "hooks",
        "run",
        "--accept-hooks=install,update,uninstall",
        "tally-again",
    ]);
    assert!(
        again.success,
        "repeat run: {} {}",
        again.stdout, again.stderr
    );
    let doc: serde_json::Value = serde_json::from_str(again.stdout.trim())
        .unwrap_or_else(|e| panic!("one JSON document ({e}): {:?}", again.stdout));
    assert_eq!(
        doc["existed"], 0,
        "an already-ran hook is never considered: {doc}"
    );
    assert_eq!(doc["ran"], 0, "{doc}");
    assert_eq!(doc["skipped"], 0, "{doc}");

    // ...and `--force` reconsiders it, so the zero above is the already-ran
    // skip and not a broken counter.
    let forced = sb.mind(&[
        "--json",
        "hooks",
        "run",
        "--force",
        "--accept-hooks=install,update,uninstall",
        "tally-again",
    ]);
    let doc: serde_json::Value = serde_json::from_str(forced.stdout.trim())
        .unwrap_or_else(|e| panic!("one JSON document ({e}): {:?}", forced.stdout));
    assert_eq!(doc["existed"], 1, "--force reconsiders it: {doc}");
    assert_eq!(doc["ran"], 1, "{doc}");
}

/// The CLI-222 field most likely to be misread: `skipped` counts ONLY skips for
/// want of consent (a non-TTY run), never an interactive decline. A user who
/// answers "no" at the prompt gets `existed: 1, ran: 0, skipped: 0` and exit 0
/// -- the counts do not add up to `existed`, by design (HOOK-107 keeps an
/// interactive decline out of the "could not consent" bucket, which is what
/// keeps it exit 0). Without this test the whole non-zero-`skipped` story is
/// untested from the outside, since every OTHER way to skip is an error path.
#[test]
fn hooks_run_json_interactive_decline_reports_zero_ran_and_zero_skipped() {
    // spec: CLI-222 HOOK-107 HOOK-109
    let sb = Sandbox::new("tty-decline-json");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[hooks]]\n",
            "name = \"setup\"\n",
            "run = \"touch declined.sentinel\"\n",
            "event = \"install\"\n",
        ),
    );
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );

    let r = sb.mind_env_stdin(
        &[
            "--json",
            "hooks",
            "run",
            "--event",
            "install",
            "tty-decline-json",
        ],
        &[("MIND_TTY", "1")],
        "n\n",
    );
    assert!(
        r.success,
        "an interactive decline stays exit 0: {} {}",
        r.stdout, r.stderr
    );
    assert!(
        !sb.source.join("declined.sentinel").exists(),
        "the declined hook must not have run: {} {}",
        r.stdout,
        r.stderr
    );
    let doc: serde_json::Value = serde_json::from_str(r.stdout.trim())
        .unwrap_or_else(|e| panic!("one JSON document ({e}): {:?}", r.stdout));
    assert_eq!(doc["existed"], 1, "the hook was considered: {doc}");
    assert_eq!(doc["ran"], 0, "and declined: {doc}");
    assert_eq!(
        doc["skipped"], 0,
        "`skipped` is the want-of-consent bucket only; an interactive decline \
         is not one: {doc}"
    );
}
