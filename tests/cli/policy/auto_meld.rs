use super::*;

#[test]
fn sync_provisions_auto_meld_under_lock_and_is_idempotent() {
    // spec: POL-32
    // The locked + pinned + allowed round-trip: a locked policy whose auto_meld
    // entry is pinned to a tag and satisfies allow (POL-31) is provisioned by
    // sync, and re-provisioning is idempotent. This exercises the full enforced
    // path (the meld inside provisioning runs under the same locked policy), not
    // just the unlocked provisioning above.
    let (sb, _v1, _v2) = make_pinnable_repo("automeld-locked");
    let spec = sb.source_spec();
    let escaped = spec.replace('\\', "\\\\");
    // allow must satisfy BOTH allowlist checks for this entry: POL-31 policy
    // validation matches the raw `repo` string (here the local fixture path), and
    // runtime meld enforcement matches the parsed identity `local/<base>/<name>`.
    // For a real `host/owner/repo` spec these coincide; for a local-path fixture
    // they differ in segment shape, so the allow list carries one pattern for each
    // form: `<base>/*` for the raw path and `local/*/automeld-locked` for the
    // identity. Both use a single-segment `*`, never crossing a `/`.
    let raw_pat = sb.base.join("*").to_string_lossy().replace('\\', "\\\\");
    let body = format!(
        "[sources]\nlock = true\npinned = true\nallow = [\"{raw_pat}\", \"local/*/automeld-locked\"]\n\n[[sources.auto-meld]]\nrepo = \"{escaped}\"\ntag = \"v1.0\"\n"
    );
    let policy = write_policy(&sb, &body);

    assert_eq!(source_count(&sb), 0, "registry starts empty");
    let r = sb.mind_env(&["sync"], &[("MIND_POLICY_FILE", policy.as_str())]);
    assert!(
        r.success,
        "locked+pinned auto-meld sync should succeed: {} {}",
        r.stdout, r.stderr
    );
    assert_eq!(
        source_count(&sb),
        1,
        "the allowed+pinned auto_meld entry should be provisioned under lock: {}",
        r.stdout
    );

    // The recorded pin is the declared tag, not a floating branch.
    let pin_json = read_source_pin_json(&sb);
    assert!(
        pin_json.contains("\"tag\"") && pin_json.contains("v1.0"),
        "auto_meld entry should be provisioned at its declared tag pin: {pin_json}"
    );

    // Idempotent under the same locked policy: no second provisioning, no error.
    let r2 = sb.mind_env(&["sync"], &[("MIND_POLICY_FILE", policy.as_str())]);
    assert!(
        r2.success,
        "second locked sync should succeed: {} {}",
        r2.stdout, r2.stderr
    );
    assert_eq!(
        source_count(&sb),
        1,
        "locked auto-meld provisioning must be idempotent: {}",
        r2.stdout
    );
}

#[test]
fn auto_meld_entry_already_melded_is_not_remelded() {
    // spec: POL-32
    // spec: POL-55
    // When the recorded pin already equals the declared pin, the entry is left
    // unchanged: no re-meld, no re-pin message, no duplicate registration.
    let (sb, _v1, _v2) = make_pinnable_repo("automeld-pre");
    let spec = sb.source_spec();

    // User melds it first (unmanaged), pinned to the tag.
    let pre = sb.mind(&["meld", &spec, "--pin", "tag=v1.0", "--register-only"]);
    assert!(
        pre.success,
        "pre-meld failed: {} {}",
        pre.stdout, pre.stderr
    );
    assert_eq!(source_count(&sb), 1, "source melded once");

    // A policy whose auto_meld declares the same pin: idempotent, no action.
    let escaped = spec.replace('\\', "\\\\");
    let body = format!("[[sources.auto-meld]]\nrepo = \"{escaped}\"\ntag = \"v1.0\"\n");
    let policy = write_policy(&sb, &body);
    let r = sb.mind_env(&["sync"], &[("MIND_POLICY_FILE", policy.as_str())]);
    assert!(r.success, "sync failed: {} {}", r.stdout, r.stderr);
    assert_eq!(
        source_count(&sb),
        1,
        "an already-melded auto_meld entry at the same pin must not be re-melded: {}",
        r.stdout
    );
    // No re-pin event: pins matched, so no message should appear.
    assert!(
        !r.stdout.contains("re-pinned"),
        "matching pin must not emit a re-pinned message: {}",
        r.stdout
    );
    // The recorded pin is still v1.0 (unchanged).
    let pin_json = read_source_pin_json(&sb);
    assert!(
        pin_json.contains("\"tag\"") && pin_json.contains("v1.0"),
        "pin must remain at tag v1.0: {pin_json}"
    );
}

#[test]
fn auto_meld_pin_bump_reconciles_on_sync() {
    // spec: POL-55
    // When a policy's auto_meld entry declares a pin that differs from the
    // registered source's recorded pin, sync updates the recorded pin and reports
    // "re-pinned <name> <old> -> <new>". The source stays registered (no
    // unmeld/remeld): only the pin field is updated so the subsequent sync fetch
    // lands the new ref.
    let (sb, _sha_v1, _sha_v2) = make_pinnable_repo("automeld-repin");
    let spec = sb.source_spec();

    // Add a v2.0 tag at the second commit (sha_v2, the tip of main after
    // make_pinnable_repo advanced it).
    git(&sb.source, &["tag", "v2.0"]);

    // First: pre-provision the source at v1.0.
    let pre = sb.mind(&["meld", &spec, "--pin", "tag=v1.0", "--register-only"]);
    assert!(pre.success, "pre-meld at v1.0 failed: {}", pre.stderr);
    assert_eq!(source_count(&sb), 1, "one source registered");
    let pin_before = read_source_pin_json(&sb);
    assert!(
        pin_before.contains("\"tag\"") && pin_before.contains("v1.0"),
        "initial pin must be tag v1.0: {pin_before}"
    );

    // IT bumps the policy pin to v2.0.
    let escaped = spec.replace('\\', "\\\\");
    let body = format!("[[sources.auto-meld]]\nrepo = \"{escaped}\"\ntag = \"v2.0\"\n");
    let policy = write_policy(&sb, &body);
    let r = sb.mind_env(&["sync"], &[("MIND_POLICY_FILE", policy.as_str())]);
    assert!(
        r.success,
        "sync with bumped pin failed: {} {}",
        r.stdout, r.stderr
    );

    // The source is still registered exactly once (no unmeld/remeld).
    assert_eq!(
        source_count(&sb),
        1,
        "source count must remain 1 after re-pin"
    );

    // The re-pin message must appear in the sync output.
    assert!(
        r.stdout.contains("re-pinned"),
        "sync must report the re-pin: {}",
        r.stdout
    );
    assert!(
        r.stdout.contains("v1.0") && r.stdout.contains("v2.0"),
        "re-pinned message must name old and new pins: {}",
        r.stdout
    );

    // The recorded pin is now v2.0.
    let pin_after = read_source_pin_json(&sb);
    assert!(
        pin_after.contains("\"tag\"") && pin_after.contains("v2.0"),
        "recorded pin must be updated to tag v2.0: {pin_after}"
    );
    assert!(
        !pin_after.contains("v1.0"),
        "old pin v1.0 must not remain in sources.json: {pin_after}"
    );
}

#[test]
fn an_auto_meld_ref_that_names_a_branch_is_resolved_once() {
    // spec: POL-55 CLI-55
    let (sb, sha_v1, sha_v2) = make_pinnable_repo("automeld-named-ref");
    let spec = sb.source_spec();
    let r = sb.mind(&["meld", &spec, "--pin", "tag=v1.0", "--register-only"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert_eq!(read_source_commit(&sb), sha_v1);

    let escaped = spec.replace('\\', "\\\\");
    let body = format!("[[sources.auto-meld]]\nrepo = \"{escaped}\"\nref = \"main\"\n");
    let policy = write_policy(&sb, &body);
    let sync = || {
        let r = sb.mind_env(&["sync"], &[("MIND_POLICY_FILE", policy.as_str())]);
        assert!(r.success, "{} {}", r.stdout, r.stderr);
        read_source_commit(&sb)
    };
    assert_eq!(sync(), sha_v2, "the new pin is applied");

    sb.write_and_commit("agents/dev.md", "---\nname: dev\ndescription: v3\n---\n");
    assert_eq!(sync(), sha_v2, "and stays at its commit");
}

#[test]
fn auto_meld_repin_default_branch_to_follow_branch_reconciles() {
    // spec: POL-55
    // A re-pin transition with NO Tag on either side: the recorded pin is the
    // default branch (no explicit pin) and the policy declares a follow_branch.
    // sync reconciles the drift, reports it with the human pin descriptions
    // ("default branch" -> "branch <b>"), lands the branch tip, and leaves the
    // source registered exactly once. Guards the non-Tag pin_description arms and
    // the DefaultBranch == am.pin comparison for a non-Tag declared pin.
    let (sb, sha_v1, sha_v2) = make_pinnable_repo("automeld-db-to-branch");
    let spec = sb.source_spec();

    // Pre-meld with no pin: recorded pin is DefaultBranch, commit at main tip.
    let pre = sb.mind(&["meld", &spec, "--register-only"]);
    assert!(
        pre.success,
        "pre-meld (default branch) failed: {}",
        pre.stderr
    );
    assert_eq!(source_count(&sb), 1, "one source registered");
    assert_eq!(
        read_source_commit(&sb),
        sha_v2,
        "a default-branch meld records the main tip (sha_v2)"
    );
    let pin_before = read_source_pin_json(&sb);
    assert!(
        pin_before.contains("default-branch"),
        "initial pin must be default-branch: {pin_before}"
    );

    // Policy declares follow_branch = stable (which points at sha_v1).
    let escaped = spec.replace('\\', "\\\\");
    let body = format!("[[sources.auto-meld]]\nrepo = \"{escaped}\"\nfollow-branch = \"stable\"\n");
    let policy = write_policy(&sb, &body);
    let r = sb.mind_env(&["sync"], &[("MIND_POLICY_FILE", policy.as_str())]);
    assert!(r.success, "re-pin sync failed: {} {}", r.stdout, r.stderr);

    // The transition is reported with both non-Tag pin descriptions.
    assert!(
        r.stdout.contains("re-pinned"),
        "sync must report the re-pin: {}",
        r.stdout
    );
    assert!(
        r.stdout.contains("default branch") && r.stdout.contains("branch stable"),
        "re-pin message must name the default-branch -> follow-branch transition: {}",
        r.stdout
    );

    // The recorded pin is now follow-branch stable, and the branch tip landed.
    let pin_after = read_source_pin_json(&sb);
    assert!(
        pin_after.contains("follow-branch") && pin_after.contains("stable"),
        "recorded pin must be follow-branch stable: {pin_after}"
    );
    assert_eq!(
        read_source_commit(&sb),
        sha_v1,
        "the follow_branch (stable) tip (sha_v1) must be landed after re-pin"
    );
    assert_eq!(source_count(&sb), 1, "source stays registered exactly once");
}

#[test]
fn auto_meld_repin_lands_new_ref_and_second_sync_is_idempotent() {
    // spec: POL-55
    // spec: POL-32
    // The re-pin-only save path: a sync that provisions NO new source but
    // reconciles one pin must (a) persist the updated pin, (b) actually LAND the
    // new ref -- the recorded commit moves to the new tag's commit, not just the
    // pin field -- and (c) a second sync with the now-matching pin is a silent
    // idempotent no-op (POL-32) that keeps the landed commit.
    let (sb, sha_v1, sha_v2) = make_pinnable_repo("automeld-repin-land");
    let spec = sb.source_spec();
    // Tag the second commit v2.0 (make_pinnable_repo only tags v1.0 at sha_v1).
    git(&sb.source, &["tag", "v2.0"]);

    // Pre-provision at v1.0: recorded commit is sha_v1.
    let pre = sb.mind(&["meld", &spec, "--pin", "tag=v1.0", "--register-only"]);
    assert!(pre.success, "pre-meld at v1.0 failed: {}", pre.stderr);
    assert_eq!(read_source_commit(&sb), sha_v1, "v1.0 pin lands sha_v1");

    // Bump the policy pin to v2.0 and sync.
    let escaped = spec.replace('\\', "\\\\");
    let body = format!("[[sources.auto-meld]]\nrepo = \"{escaped}\"\ntag = \"v2.0\"\n");
    let policy = write_policy(&sb, &body);
    let r = sb.mind_env(&["sync"], &[("MIND_POLICY_FILE", policy.as_str())]);
    assert!(r.success, "re-pin sync failed: {} {}", r.stdout, r.stderr);
    assert!(
        r.stdout.contains("re-pinned"),
        "first sync must re-pin: {}",
        r.stdout
    );

    // The new ref actually landed: recorded commit advanced to sha_v2 on the same
    // sync (the per-source fetch after the re-pin resolved the new tag).
    assert_eq!(
        read_source_commit(&sb),
        sha_v2,
        "the re-pinned v2.0 tag's commit (sha_v2) must be fetched and landed on the same sync"
    );
    let pin_after = read_source_pin_json(&sb);
    assert!(
        pin_after.contains("\"tag\"") && pin_after.contains("v2.0"),
        "recorded pin must be persisted as tag v2.0: {pin_after}"
    );

    // Second sync: pins now match, so it is a silent no-op and the commit holds.
    let r2 = sb.mind_env(&["sync"], &[("MIND_POLICY_FILE", policy.as_str())]);
    assert!(
        r2.success,
        "second sync failed: {} {}",
        r2.stdout, r2.stderr
    );
    assert!(
        !r2.stdout.contains("re-pinned"),
        "a matching pin on the second sync must not re-pin again: {}",
        r2.stdout
    );
    assert_eq!(
        read_source_commit(&sb),
        sha_v2,
        "the landed commit must remain at sha_v2 after the idempotent second sync"
    );
    assert_eq!(source_count(&sb), 1, "still exactly one source");
}

#[test]
fn auto_meld_repin_message_suppressed_under_json() {
    // spec: POL-55
    // The `if !out.json` guard on the re-pin message: under `sync --json` the
    // human "re-pinned" line must NOT appear on stdout, yet the reconciliation
    // still happens (the recorded pin is updated and the new ref lands).
    let (sb, _sha_v1, sha_v2) = make_pinnable_repo("automeld-repin-json");
    let spec = sb.source_spec();
    git(&sb.source, &["tag", "v2.0"]);

    let pre = sb.mind(&["meld", &spec, "--pin", "tag=v1.0", "--register-only"]);
    assert!(pre.success, "pre-meld at v1.0 failed: {}", pre.stderr);

    let escaped = spec.replace('\\', "\\\\");
    let body = format!("[[sources.auto-meld]]\nrepo = \"{escaped}\"\ntag = \"v2.0\"\n");
    let policy = write_policy(&sb, &body);
    let r = sb.mind_env(
        &["sync", "--json"],
        &[("MIND_POLICY_FILE", policy.as_str())],
    );
    assert!(r.success, "sync --json failed: {} {}", r.stdout, r.stderr);

    // The human re-pin line must be fully suppressed under --json.
    assert!(
        !r.stdout.contains("re-pinned"),
        "the re-pin message must not be emitted under --json: {}",
        r.stdout
    );

    // But the reconciliation still took effect: pin updated and new ref landed.
    let pin_after = read_source_pin_json(&sb);
    assert!(
        pin_after.contains("\"tag\"") && pin_after.contains("v2.0"),
        "the pin must still be reconciled to v2.0 under --json: {pin_after}"
    );
    assert_eq!(
        read_source_commit(&sb),
        sha_v2,
        "the new ref must still land under --json"
    );
}

#[test]
fn auto_meld_repin_touches_only_the_drifting_source() {
    // spec: POL-55
    // spec: POL-32
    // With several registered sources, only the entry whose recorded pin differs
    // from its declared pin is re-pinned; entries whose pins already match are
    // left untouched (POL-32). Exactly one re-pin line is emitted and it names the
    // drifting source, not the stable one.
    let (sb, _sha_a_v1, sha_a_v2) = make_pinnable_repo("automeld-multi-a");
    let spec_a = sb.source_spec();
    git(&sb.source, &["tag", "v2.0"]); // drift target for A

    // Build a second source repo (B) under the same sandbox base, tagged v1.0.
    let src_b = sb.base.join("automeld-multi-b");
    write(
        &src_b.join("agents/dev.md"),
        "---\nname: dev\ndescription: dev b\n---\n# dev b\n",
    );
    git(&src_b, &["-c", "init.defaultBranch=main", "init", "-q"]);
    git(&src_b, &["config", "user.email", "t@t"]);
    git(&src_b, &["config", "user.name", "t"]);
    git(&src_b, &["add", "-A"]);
    git(&src_b, &["commit", "-qm", "initial"]);
    git(&src_b, &["tag", "v1.0"]);
    let spec_b = src_b.to_string_lossy().into_owned();

    // Pre-meld both, each pinned to v1.0.
    assert!(
        sb.mind(&["meld", &spec_a, "--pin", "tag=v1.0", "--register-only"])
            .success,
        "meld A at v1.0 failed"
    );
    assert!(
        sb.mind(&["meld", &spec_b, "--pin", "tag=v1.0", "--register-only"])
            .success,
        "meld B at v1.0 failed"
    );
    assert_eq!(source_count(&sb), 2, "two sources registered");

    // Policy: A drifts to v2.0, B stays at v1.0 (matching -> untouched).
    let esc_a = spec_a.replace('\\', "\\\\");
    let esc_b = spec_b.replace('\\', "\\\\");
    let body = format!(
        "[[sources.auto-meld]]\nrepo = \"{esc_a}\"\ntag = \"v2.0\"\n\n[[sources.auto-meld]]\nrepo = \"{esc_b}\"\ntag = \"v1.0\"\n"
    );
    let policy = write_policy(&sb, &body);
    let r = sb.mind_env(&["sync"], &[("MIND_POLICY_FILE", policy.as_str())]);
    assert!(r.success, "sync failed: {} {}", r.stdout, r.stderr);

    // Exactly one re-pin, and it names A (the drifting source), not B.
    assert_eq!(
        r.stdout.matches("re-pinned").count(),
        1,
        "exactly one source must be re-pinned: {}",
        r.stdout
    );
    let a_name = format!("local/{}/automeld-multi-a", sb.base_name());
    let b_name = format!("local/{}/automeld-multi-b", sb.base_name());
    let repin_line = r
        .stdout
        .lines()
        .find(|l| l.contains("re-pinned"))
        .unwrap_or("");
    assert!(
        repin_line.contains(&a_name),
        "the re-pin line must name the drifting source A: {repin_line}"
    );
    assert!(
        !repin_line.contains(&b_name),
        "the stable source B must not be re-pinned: {repin_line}"
    );

    // Both still registered; A landed its new v2.0 commit (A is first in the
    // registry, having been melded first).
    assert_eq!(source_count(&sb), 2, "both sources remain registered");
    assert_eq!(
        read_source_commit(&sb),
        sha_a_v2,
        "the drifting source A must have landed its new v2.0 commit"
    );
    // The full registry still records B's unchanged v1.0 tag pin alongside A's v2.0.
    let sources_json = read_sources_json(&sb);
    assert!(
        sources_json.contains("v2.0") && sources_json.contains("v1.0"),
        "A must be re-pinned to v2.0 while B keeps v1.0: {sources_json}"
    );
}

#[test]
fn sync_auto_meld_provisioning_soft_fails_on_unreachable_entry() {
    // spec: POL-34
    // When an auto_meld entry cannot be provisioned (here a nonexistent local
    // path that git cannot clone -- fully offline), `sync` warns and continues
    // rather than aborting. The already-melded source still syncs, and the
    // command exits non-zero with the failed entry named in stderr.
    let sb = Sandbox::named("good-src-pol34");
    let good_spec = sb.source_spec();

    // Meld the good source up front (unmanaged).
    let meld = sb.mind(&["meld", &good_spec, "--register-only"]);
    assert!(meld.success, "meld good source failed: {}", meld.stderr);
    assert_eq!(source_count(&sb), 1, "good source should be melded");

    // Policy: one entry already melded (idempotent skip), one pointing at a
    // nonexistent path that will fail to clone without any network access.
    let bad_repo = "/nonexistent/path/that/cannot/be/cloned";
    let escaped_good = good_spec.replace('\\', "\\\\");
    let body = format!(
        "[[sources.auto-meld]]\nrepo = \"{escaped_good}\"\n\n[[sources.auto-meld]]\nrepo = \"{bad_repo}\"\n"
    );
    let policy = write_policy(&sb, &body);

    let r = sb.mind_env(&["sync"], &[("MIND_POLICY_FILE", policy.as_str())]);

    // (b) exits non-zero because provisioning the bad entry failed.
    assert!(
        !r.success,
        "sync must exit non-zero when an auto_meld entry fails to provision: stdout={} stderr={}",
        r.stdout, r.stderr
    );

    // (c) the failed entry is named in the output.
    assert!(
        r.stderr.contains(bad_repo) || r.stdout.contains(bad_repo),
        "the failed entry must be named in the output: stderr={} stdout={}",
        r.stderr,
        r.stdout
    );

    // (a) the already-melded good source is still in the registry: the sync
    // loop ran past the provisioning failure rather than aborting.
    assert_eq!(
        source_count(&sb),
        1,
        "the already-melded source must still be registered after a provisioning failure"
    );
}

#[test]
fn policy_min_mind_version_gate_surfaces_clean_error_end_to_end() {
    // spec: POL-61
    // spec: POL-62
    // The whole point of the version gate: a real command that loads the policy
    // must stop with a clear "requires mind >=" message instead of failing
    // opaquely. The policy also carries an UNKNOWN top-level table ([future]),
    // which the strict deny_unknown_fields parse would otherwise reject first --
    // asserting the version error wins proves phase 1 runs before phase 2 all the
    // way through the binary, not just in a unit test.
    let running = env!("CARGO_PKG_VERSION");
    let sb = Sandbox::named("agents");
    let spec = sb.source_spec();
    let policy = write_policy(
        &sb,
        "min-mind-version = \"999.0.0\"\n[future]\nunknown-key = 1\n",
    );
    let r = sb.mind_env(
        &["meld", &spec, "--register-only"],
        &[("MIND_POLICY_FILE", policy.as_str())],
    );
    assert!(
        !r.success,
        "a too-new policy must fail closed: stdout={} stderr={}",
        r.stdout, r.stderr
    );
    assert!(
        r.stderr.contains("requires mind >=") && r.stderr.contains("999.0.0"),
        "must surface the version gate error naming the required version: {}",
        r.stderr
    );
    // spec: H2 -- the remedy points at the actual self-update verb (`mind
    // evolve`); `mind upgrade` upgrades installed items, not the binary.
    assert!(
        r.stderr.contains("mind evolve"),
        "must tell the user to run `mind evolve`: {}",
        r.stderr
    );
    // Ordering proof: the version error wins over the unknown-field error even
    // though [future] is an unknown table the strict parse would also reject.
    assert!(
        !r.stderr.contains("unknown field") && !r.stderr.contains("unknown-key"),
        "version gate must fire BEFORE the strict unknown-field parse: {}",
        r.stderr
    );
    // The gate fired before any provisioning: nothing registered on disk.
    assert_eq!(
        source_count(&sb),
        0,
        "no source registered when the gate fires"
    );
    // Sanity: the running binary version really is below the gate.
    assert_ne!(running, "999.0.0");
}

// ---------------------------------------------------------------------------
// auto_meld install = true (POL-58/59/60)
// ---------------------------------------------------------------------------

#[test]
fn auto_meld_install_true_installs_items_after_provisioning() {
    // spec: POL-58
    // When an auto_meld entry carries `install = true`, `sync` provisions the
    // source AND installs all its items headlessly. `recall --json` shows every
    // item with "installed": true.
    let sb = Sandbox::named("am-install-src");
    let spec = sb.source_spec();
    let escaped = spec.replace('\\', "\\\\");
    let body = format!("[[sources.auto-meld]]\nrepo = \"{escaped}\"\ninstall = true\n");
    let policy = write_policy(&sb, &body);

    let r = sb.mind_env(&["sync"], &[("MIND_POLICY_FILE", policy.as_str())]);
    assert!(
        r.success,
        "sync with install=true should succeed: stdout={} stderr={}",
        r.stdout, r.stderr
    );

    // All three items must be installed.
    let recall = sb.mind_env(
        &["recall", "--json"],
        &[("MIND_POLICY_FILE", policy.as_str())],
    );
    assert!(
        recall.success,
        "recall after sync+install should succeed: {}",
        recall.stderr
    );
    assert!(
        recall.stdout.contains("\"installed\": true"),
        "items must be installed after auto_meld with install=true: {}",
        recall.stdout
    );
    // None should be uninstalled.
    assert!(
        !recall.stdout.contains("\"installed\": false"),
        "no items should be uninstalled: {}",
        recall.stdout
    );
}

#[test]
fn auto_meld_install_absent_registers_only() {
    // spec: POL-58
    // When `install` is absent (default false), `sync` registers the source but
    // installs nothing. `recall --json` shows all items with "installed": false.
    let sb = Sandbox::named("am-register-only");
    let spec = sb.source_spec();
    let escaped = spec.replace('\\', "\\\\");
    // No `install` field: default is false, same as `install = false`.
    let body = format!("[[sources.auto-meld]]\nrepo = \"{escaped}\"\n");
    let policy = write_policy(&sb, &body);

    let r = sb.mind_env(&["sync"], &[("MIND_POLICY_FILE", policy.as_str())]);
    assert!(
        r.success,
        "sync with default install should succeed: stdout={} stderr={}",
        r.stdout, r.stderr
    );

    // Source must be registered.
    assert_eq!(source_count(&sb), 1, "source must be provisioned");

    // No items should be installed (recall shows them as available but not installed).
    let recall = sb.mind_env(
        &["recall", "--json"],
        &[("MIND_POLICY_FILE", policy.as_str())],
    );
    assert!(
        !recall.stdout.contains("\"installed\": true"),
        "no items must be installed when install is absent: {}",
        recall.stdout
    );
}

#[test]
fn auto_meld_install_true_build_hook_skipped_by_default() {
    // spec: POL-59
    // With `install = true` and `run-build-hooks` absent (default false), a
    // tool's build hook is skipped. The item installs but the hook does not run
    // (sentinel file absent).
    let sb = Sandbox::bare("am-bld-skip");
    let sentinel_name = "built.txt";
    let toml = format!(
        concat!(
            "[[items]]\n",
            "kind = \"tool\"\n",
            "name = \"mytool\"\n",
            "path = \"tools/mytool\"\n",
            "build = \"touch {sentinel}\"\n",
        ),
        sentinel = sentinel_name
    );
    write(
        &sb.source.join("tools/mytool/TOOL.md"),
        "---\ndescription: tool with build hook\n---\n# mytool\n",
    );
    write(&sb.source.join("mind.toml"), &toml);
    git(&sb.source, &["add", "-A"]);
    git(&sb.source, &["commit", "-qm", "add tool"]);

    let spec = sb.source_spec();
    let escaped = spec.replace('\\', "\\\\");
    // install = true, run-build-hooks absent (default false).
    let body = format!("[[sources.auto-meld]]\nrepo = \"{escaped}\"\ninstall = true\n");
    let policy = write_policy(&sb, &body);

    let r = sb.mind_env(&["sync"], &[("MIND_POLICY_FILE", policy.as_str())]);
    assert!(
        r.success,
        "sync should succeed even with a build hook present: stdout={} stderr={}",
        r.stdout, r.stderr
    );

    // The tool must be installed (symlink or store copy exists).
    let store_path = sb.mind_home.join("store/tool/mytool");
    assert!(
        store_path.exists(),
        "tool must be installed in the store: {store_path:?}"
    );

    // The sentinel file must NOT exist: build hook was skipped (HOOK-72 / POL-59).
    let sentinel = store_path.join(sentinel_name);
    assert!(
        !sentinel.exists(),
        "build hook must be skipped without run-build-hooks=true (POL-59): {sentinel:?}"
    );
}

#[test]
fn auto_meld_install_true_build_hook_runs_when_enabled() {
    // spec: POL-59
    // With `install = true` and `run-build-hooks = true`, the tool's build hook
    // executes during the headless install pass. The sentinel file appears in the
    // store proving the hook ran.
    let sb = Sandbox::bare("am-bld-run");
    let sentinel_name = "built.txt";
    let toml = format!(
        concat!(
            "[[items]]\n",
            "kind = \"tool\"\n",
            "name = \"mytool\"\n",
            "path = \"tools/mytool\"\n",
            "build = \"touch {sentinel}\"\n",
        ),
        sentinel = sentinel_name
    );
    write(
        &sb.source.join("tools/mytool/TOOL.md"),
        "---\ndescription: tool with build hook\n---\n# mytool\n",
    );
    write(&sb.source.join("mind.toml"), &toml);
    git(&sb.source, &["add", "-A"]);
    git(&sb.source, &["commit", "-qm", "add tool"]);

    let spec = sb.source_spec();
    let escaped = spec.replace('\\', "\\\\");
    // install = true AND run-build-hooks = true.
    let body = format!(
        "[[sources.auto-meld]]\nrepo = \"{escaped}\"\ninstall = true\nrun-build-hooks = true\n"
    );
    let policy = write_policy(&sb, &body);

    let r = sb.mind_env(&["sync"], &[("MIND_POLICY_FILE", policy.as_str())]);
    assert!(
        r.success,
        "sync with run-build-hooks=true should succeed: stdout={} stderr={}",
        r.stdout, r.stderr
    );

    // The sentinel file must exist: build hook ran (POL-59).
    let sentinel = sb.mind_home.join("store/tool/mytool").join(sentinel_name);
    assert!(
        sentinel.exists(),
        "build hook must run when run-build-hooks=true (POL-59): {sentinel:?}"
    );
}

#[test]
fn auto_meld_install_item_failure_soft_fails_and_continues() {
    // spec: POL-60
    // When one item's install fails during the auto_meld install pass, the
    // failure is soft: `sync` warns and continues installing the remaining items.
    // The good items land installed; the overall exit code is non-zero.
    //
    // A build hook that exits non-zero (with run-build-hooks=true) causes its
    // tool's install to fail (HOOK-71 rolls it back). The other items (a skill
    // and an agent) carry no build hook and succeed.
    let sb = Sandbox::bare("am-soft-fail");
    // Write a failing tool.
    let fail_toml = concat!(
        "[[items]]\n",
        "kind = \"tool\"\n",
        "name = \"badtool\"\n",
        "path = \"tools/badtool\"\n",
        "build = \"exit 9\"\n",
        "\n",
        "[[items]]\n",
        "kind = \"skill\"\n",
        "name = \"review\"\n",
        "path = \"skills/review\"\n",
    );
    write(
        &sb.source.join("tools/badtool/TOOL.md"),
        "---\ndescription: tool that fails to build\n---\n# badtool\n",
    );
    write(
        &sb.source.join("skills/review/SKILL.md"),
        "---\nname: review\ndescription: review skill\n---\n# review\n",
    );
    write(&sb.source.join("mind.toml"), fail_toml);
    git(&sb.source, &["add", "-A"]);
    git(&sb.source, &["commit", "-qm", "add items"]);

    let spec = sb.source_spec();
    let escaped = spec.replace('\\', "\\\\");
    // install = true + run-build-hooks = true so the failing build hook fires.
    let body = format!(
        "[[sources.auto-meld]]\nrepo = \"{escaped}\"\ninstall = true\nrun-build-hooks = true\n"
    );
    let policy = write_policy(&sb, &body);

    let r = sb.mind_env(&["sync"], &[("MIND_POLICY_FILE", policy.as_str())]);

    // Non-zero exit because badtool's install failed (POL-60 / POL-34).
    assert!(
        !r.success,
        "sync must exit non-zero when an item install fails: stdout={} stderr={}",
        r.stdout, r.stderr
    );

    // The good skill must still be installed (soft-fail: other items proceed).
    let skill_store = sb.mind_home.join("store/skill/review");
    assert!(
        skill_store.exists(),
        "the good skill must be installed despite the tool failure (POL-60): {skill_store:?}"
    );

    // The bad tool's store copy must be absent (hook failure rolled it back).
    let tool_store = sb.mind_home.join("store/tool/badtool");
    assert!(
        !tool_store.exists(),
        "the bad tool must not be in the store after a failed build hook: {tool_store:?}"
    );

    // The failure is named in stderr (POL-60 reporting).
    assert!(
        r.stderr.contains("badtool"),
        "failed item must be named in stderr: {}",
        r.stderr
    );
}

#[test]
fn auto_meld_install_true_second_sync_is_idempotent() {
    // spec: POL-58
    // A second `sync` under the same install = true policy must be idempotent: the
    // source is already registered at its declared pin (the POL-32 skip), the
    // items stay installed, no reinstall is attempted, no item-failure is warned,
    // and the command exits zero (nothing else failed). Guards against a
    // regression where a repeat sync re-runs install and errors or double-registers.
    let sb = Sandbox::named("am-install-idem");
    let spec = sb.source_spec();
    let escaped = spec.replace('\\', "\\\\");
    let body = format!("[[sources.auto-meld]]\nrepo = \"{escaped}\"\ninstall = true\n");
    let policy = write_policy(&sb, &body);

    // First sync: provisions the source AND installs its items.
    let first = sb.mind_env(&["sync"], &[("MIND_POLICY_FILE", policy.as_str())]);
    assert!(
        first.success,
        "first sync must succeed: stdout={} stderr={}",
        first.stdout, first.stderr
    );
    let recall1 = sb.mind_env(
        &["recall", "--json"],
        &[("MIND_POLICY_FILE", policy.as_str())],
    );
    assert!(
        recall1.stdout.contains("\"installed\": true"),
        "items must be installed after the first sync: {}",
        recall1.stdout
    );

    // Second sync: idempotent no-op for this source. Exit zero, no item-failure
    // warning, no duplicate registration.
    let second = sb.mind_env(&["sync"], &[("MIND_POLICY_FILE", policy.as_str())]);
    assert!(
        second.success,
        "second sync must exit zero (idempotent): stdout={} stderr={}",
        second.stdout, second.stderr
    );
    assert!(
        !second.stderr.contains("item install failed"),
        "second sync must not warn about any item install failure: {}",
        second.stderr
    );
    assert_eq!(
        source_count(&sb),
        1,
        "the source must remain singly registered after a second sync"
    );

    // The items remain installed and none flipped to uninstalled.
    let recall2 = sb.mind_env(
        &["recall", "--json"],
        &[("MIND_POLICY_FILE", policy.as_str())],
    );
    assert!(
        recall2.stdout.contains("\"installed\": true"),
        "items must remain installed after the second sync: {}",
        recall2.stdout
    );
    assert!(
        !recall2.stdout.contains("\"installed\": false"),
        "no item may become uninstalled after the second sync: {}",
        recall2.stdout
    );
}

#[test]
fn auto_meld_install_leaves_an_item_installed_under_an_older_name() {
    // spec: POL-58 CLI-321
    let sb = Sandbox::named("am-install-old-name");
    let spec = sb.source_spec();
    let body = format!("[[sources.auto-meld]]\nrepo = {spec:?}\ninstall = true\n");
    let policy = write_policy(&sb, &body);
    let env = [("MIND_POLICY_FILE", policy.as_str())];
    let names = || {
        let r = sb.mind_env(&["recall", "--json"], &env);
        let raw = std::fs::read_to_string(sb.mind_home.join("manifest.json")).unwrap();
        let v: serde_json::Value = serde_json::from_str(&raw).unwrap();
        let keys: Vec<String> = v["items"].as_object().unwrap().keys().cloned().collect();
        assert!(r.success && !keys.is_empty(), "{} {}", r.stdout, r.stderr);
        keys
    };
    let r = sb.mind_env(&["sync"], &env);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    let before = names();

    sb.write_and_commit("mind.toml", "[source]\nnamespace = \"new\"\n");
    let r = sb.mind_env(&["sync"], &env);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert_eq!(names(), before, "{}", r.stdout);
}

#[test]
fn auto_meld_register_only_then_install_true_converges() {
    // spec: POL-58
    // Regression for the defect where the install pass was only reached on a fresh
    // meld.  A source provisioned register-only (install absent), then given
    // `install = true` in policy at the SAME pin, must install its items on the
    // next sync (POL-32 same-pin path now falls through to the install pass).
    let sb = Sandbox::named("am-converge");
    let spec = sb.source_spec();
    let escaped = spec.replace('\\', "\\\\");

    // First sync: register only (install absent -> default false).
    let body_reg = format!("[[sources.auto-meld]]\nrepo = \"{escaped}\"\n");
    let policy_reg = write_policy(&sb, &body_reg);
    let r1 = sb.mind_env(&["sync"], &[("MIND_POLICY_FILE", policy_reg.as_str())]);
    assert!(
        r1.success,
        "register-only sync must succeed: stdout={} stderr={}",
        r1.stdout, r1.stderr
    );
    assert_eq!(
        source_count(&sb),
        1,
        "source must be registered after first sync"
    );

    // Confirm nothing is installed yet.
    let recall1 = sb.mind_env(
        &["recall", "--json"],
        &[("MIND_POLICY_FILE", policy_reg.as_str())],
    );
    assert!(
        !recall1.stdout.contains("\"installed\": true"),
        "items must NOT be installed after register-only sync: {}",
        recall1.stdout
    );

    // Second sync: flip to install = true at the SAME pin (POL-32 same-pin path).
    let body_ins = format!("[[sources.auto-meld]]\nrepo = \"{escaped}\"\ninstall = true\n");
    let policy_ins = write_policy(&sb, &body_ins);
    let r2 = sb.mind_env(&["sync"], &[("MIND_POLICY_FILE", policy_ins.as_str())]);
    assert!(
        r2.success,
        "install=true sync at same pin must succeed: stdout={} stderr={}",
        r2.stdout, r2.stderr
    );

    // Items must now be installed (convergence).
    let recall2 = sb.mind_env(
        &["recall", "--json"],
        &[("MIND_POLICY_FILE", policy_ins.as_str())],
    );
    assert!(
        recall2.stdout.contains("\"installed\": true"),
        "items must be installed after flipping to install=true at same pin: {}",
        recall2.stdout
    );
    assert!(
        !recall2.stdout.contains("\"installed\": false"),
        "no item may remain uninstalled after convergence sync: {}",
        recall2.stdout
    );
}

#[test]
fn auto_meld_repin_with_install_true_installs_at_new_ref() {
    // spec: POL-58
    // spec: POL-55
    // When a source is registered at pin A with install=false, and the policy
    // bumps to pin B with install=true, the sync must both re-pin the source AND
    // install its items (the POL-55 re-pin path now falls through to the install
    // pass).
    let (sb, _sha_v1, _sha_v2) = make_pinnable_repo("am-repin-install");
    let spec = sb.source_spec();

    // Tag v2.0 at the current tip.
    git(&sb.source, &["tag", "v2.0"]);

    // First: register at v1.0 with no install.
    let escaped = spec.replace('\\', "\\\\");
    let body_v1 = format!("[[sources.auto-meld]]\nrepo = \"{escaped}\"\ntag = \"v1.0\"\n");
    let policy_v1 = write_policy(&sb, &body_v1);
    let r1 = sb.mind_env(&["sync"], &[("MIND_POLICY_FILE", policy_v1.as_str())]);
    assert!(
        r1.success,
        "first sync (register at v1.0) must succeed: {} {}",
        r1.stdout, r1.stderr
    );
    assert_eq!(source_count(&sb), 1, "one source registered");

    let recall1 = sb.mind_env(
        &["recall", "--json"],
        &[("MIND_POLICY_FILE", policy_v1.as_str())],
    );
    assert!(
        !recall1.stdout.contains("\"installed\": true"),
        "nothing installed after register-only at v1.0: {}",
        recall1.stdout
    );

    // Second sync: bump to v2.0 AND enable install=true.
    let body_v2 =
        format!("[[sources.auto-meld]]\nrepo = \"{escaped}\"\ntag = \"v2.0\"\ninstall = true\n");
    let policy_v2 = write_policy(&sb, &body_v2);
    let r2 = sb.mind_env(&["sync"], &[("MIND_POLICY_FILE", policy_v2.as_str())]);
    assert!(
        r2.success,
        "re-pin+install sync must succeed: stdout={} stderr={}",
        r2.stdout, r2.stderr
    );

    // Re-pin must be reported.
    assert!(
        r2.stdout.contains("re-pinned"),
        "sync must report the re-pin: {}",
        r2.stdout
    );

    // Source stays registered exactly once.
    assert_eq!(
        source_count(&sb),
        1,
        "source count must remain 1 after re-pin+install"
    );

    // Items must be installed.
    let recall2 = sb.mind_env(
        &["recall", "--json"],
        &[("MIND_POLICY_FILE", policy_v2.as_str())],
    );
    assert!(
        recall2.stdout.contains("\"installed\": true"),
        "items must be installed after re-pin+install sync: {}",
        recall2.stdout
    );
    assert!(
        !recall2.stdout.contains("\"installed\": false"),
        "no item may remain uninstalled after re-pin+install: {}",
        recall2.stdout
    );
}

#[test]
fn auto_meld_repin_install_persists_new_pin_and_lands_ref_durably() {
    // spec: POL-55
    // spec: POL-58
    // spec: POL-32
    // Registry-save / `provisioned`-counter interaction on the re-pin + install
    // path.  The restructured loop increments `provisioned` on a POL-55 re-pin,
    // the install pass then saves the registry and resets `provisioned` to 0 (so
    // the outer `if provisioned > 0` does NOT redundantly save).  This test
    // certifies the OBSERVABLE contract that a missed save would break: after a
    // re-pin+install sync the NEW pin must be durably on disk (sources.json, not
    // just in memory) and the new ref's commit must have landed -- neither is
    // asserted by auto_meld_repin_with_install_true_installs_at_new_ref, which
    // only checks in-process recall output.  It then flips to the POL-32 same-pin
    // path (where `provisioned` is never incremented, so the install pass does NOT
    // pre-save) and confirms nothing on disk is lost by the counter being 0.
    let (sb, _sha_v1, sha_v2) = make_pinnable_repo("am-repin-install-durable");
    let spec = sb.source_spec();
    // Tag v2.0 at the current main tip (sha_v2); make_pinnable_repo tags v1.0 at sha_v1.
    git(&sb.source, &["tag", "v2.0"]);
    let escaped = spec.replace('\\', "\\\\");

    // First sync: register at v1.0, install = false.
    let body_v1 = format!("[[sources.auto-meld]]\nrepo = \"{escaped}\"\ntag = \"v1.0\"\n");
    let policy_v1 = write_policy(&sb, &body_v1);
    let r1 = sb.mind_env(&["sync"], &[("MIND_POLICY_FILE", policy_v1.as_str())]);
    assert!(
        r1.success,
        "first sync (register at v1.0) must succeed: {} {}",
        r1.stdout, r1.stderr
    );
    let pin_v1 = read_source_pin_json(&sb);
    assert!(
        pin_v1.contains("\"tag\"") && pin_v1.contains("v1.0"),
        "initial recorded pin must be tag v1.0: {pin_v1}"
    );

    // Second sync: re-pin to v2.0 AND install = true (POL-55 + POL-58).
    let body_v2 =
        format!("[[sources.auto-meld]]\nrepo = \"{escaped}\"\ntag = \"v2.0\"\ninstall = true\n");
    let policy_v2 = write_policy(&sb, &body_v2);
    let r2 = sb.mind_env(&["sync"], &[("MIND_POLICY_FILE", policy_v2.as_str())]);
    assert!(
        r2.success,
        "re-pin+install sync must succeed: {} {}",
        r2.stdout, r2.stderr
    );
    assert!(
        r2.stdout.contains("re-pinned"),
        "sync must report the re-pin: {}",
        r2.stdout
    );

    // DURABILITY: reload sources.json from disk. The new pin must be persisted and
    // the old one gone -- the install-pass save must not have dropped the re-pin,
    // and the outer save must not have clobbered it back.
    let pin_after = read_source_pin_json(&sb);
    assert!(
        pin_after.contains("\"tag\"") && pin_after.contains("v2.0"),
        "re-pinned tag v2.0 must be durably persisted to sources.json: {pin_after}"
    );
    assert!(
        !pin_after.contains("v1.0"),
        "old pin v1.0 must not remain on disk after re-pin+install: {pin_after}"
    );
    // The new ref actually landed: the per-source fetch after the re-pin advanced
    // the recorded commit to sha_v2 and the final save persisted it.
    assert_eq!(
        read_source_commit(&sb),
        sha_v2,
        "the re-pinned v2.0 commit (sha_v2) must be landed and persisted on disk"
    );
    assert_eq!(
        source_count(&sb),
        1,
        "source must stay registered exactly once after re-pin+install"
    );
    // Items installed on the re-pin path.
    let recall2 = sb.mind_env(
        &["recall", "--json"],
        &[("MIND_POLICY_FILE", policy_v2.as_str())],
    );
    assert!(
        recall2.stdout.contains("\"installed\": true"),
        "items must be installed after re-pin+install sync: {}",
        recall2.stdout
    );

    // Third sync: pins now match (POL-32 same-pin path, `provisioned` never
    // incremented, so the install pass does NOT pre-save the registry). Nothing on
    // disk may be lost by the counter being 0: no re-pin, pin/commit hold, items
    // stay installed, exit zero.
    let r3 = sb.mind_env(&["sync"], &[("MIND_POLICY_FILE", policy_v2.as_str())]);
    assert!(
        r3.success,
        "third sync (same-pin + install) must succeed: {} {}",
        r3.stdout, r3.stderr
    );
    assert!(
        !r3.stdout.contains("re-pinned"),
        "a matching pin must not re-pin again on the same-pin path: {}",
        r3.stdout
    );
    let pin_final = read_source_pin_json(&sb);
    assert!(
        pin_final.contains("v2.0") && !pin_final.contains("v1.0"),
        "the same-pin install pass must leave the persisted pin at v2.0: {pin_final}"
    );
    assert_eq!(
        read_source_commit(&sb),
        sha_v2,
        "the landed commit must remain at sha_v2 after the same-pin+install sync"
    );
    let recall3 = sb.mind_env(
        &["recall", "--json"],
        &[("MIND_POLICY_FILE", policy_v2.as_str())],
    );
    assert!(
        recall3.stdout.contains("\"installed\": true"),
        "items must remain installed after the same-pin+install sync: {}",
        recall3.stdout
    );
    assert!(
        !recall3.stdout.contains("\"installed\": false"),
        "no item may flip to uninstalled on the same-pin+install path: {}",
        recall3.stdout
    );
    assert_eq!(
        source_count(&sb),
        1,
        "source must stay registered exactly once after the same-pin+install sync"
    );
}

#[test]
fn auto_meld_install_true_with_zero_items_succeeds() {
    // spec: POL-58
    // install = true on a source that offers NO items (a pure registry) must
    // provision successfully with an empty install pass: the source is registered,
    // no item failure is reported, and sync exits zero. Guards against the empty
    // catalog being treated as an error.
    let sb = Sandbox::bare("am-install-empty");
    let spec = sb.source_spec();
    let escaped = spec.replace('\\', "\\\\");
    let body = format!("[[sources.auto-meld]]\nrepo = \"{escaped}\"\ninstall = true\n");
    let policy = write_policy(&sb, &body);

    let r = sb.mind_env(&["sync"], &[("MIND_POLICY_FILE", policy.as_str())]);
    assert!(
        r.success,
        "sync with install=true on an item-less source must succeed: stdout={} stderr={}",
        r.stdout, r.stderr
    );
    assert!(
        !r.stderr.contains("item install failed"),
        "an item-less source must not report any item failure: {}",
        r.stderr
    );
    assert_eq!(
        source_count(&sb),
        1,
        "the item-less source must still be registered"
    );
}

#[test]
fn auto_meld_mixed_install_flags_install_only_the_opted_in_source() {
    // spec: POL-58
    // Two auto_meld entries: one carries install = true, the other does not. Only
    // the opted-in source's items are installed; the other registers only. Each
    // source ships a uniquely named skill so the two are unambiguous even though
    // they are provisioned in the same run.
    let sb = Sandbox::bare("am-mixed");

    // Source A: opted in (install = true), ships skill:alpha.
    let src_a = sb.base.join("am-mixed-a");
    write(
        &src_a.join("skills/alpha/SKILL.md"),
        "---\nname: alpha\ndescription: alpha skill\n---\n# alpha\n",
    );
    git(&src_a, &["-c", "init.defaultBranch=main", "init", "-q"]);
    git(&src_a, &["config", "user.email", "t@t"]);
    git(&src_a, &["config", "user.name", "t"]);
    git(&src_a, &["add", "-A"]);
    git(&src_a, &["commit", "-qm", "initial"]);
    let spec_a = src_a.to_string_lossy().into_owned();

    // Source B: register-only (no install), ships skill:beta.
    let src_b = sb.base.join("am-mixed-b");
    write(
        &src_b.join("skills/beta/SKILL.md"),
        "---\nname: beta\ndescription: beta skill\n---\n# beta\n",
    );
    git(&src_b, &["-c", "init.defaultBranch=main", "init", "-q"]);
    git(&src_b, &["config", "user.email", "t@t"]);
    git(&src_b, &["config", "user.name", "t"]);
    git(&src_b, &["add", "-A"]);
    git(&src_b, &["commit", "-qm", "initial"]);
    let spec_b = src_b.to_string_lossy().into_owned();

    let esc_a = spec_a.replace('\\', "\\\\");
    let esc_b = spec_b.replace('\\', "\\\\");
    let body = format!(
        "[[sources.auto-meld]]\nrepo = \"{esc_a}\"\ninstall = true\n\n[[sources.auto-meld]]\nrepo = \"{esc_b}\"\n"
    );
    let policy = write_policy(&sb, &body);

    let r = sb.mind_env(&["sync"], &[("MIND_POLICY_FILE", policy.as_str())]);
    assert!(
        r.success,
        "mixed-policy sync must succeed: stdout={} stderr={}",
        r.stdout, r.stderr
    );

    // Both sources registered.
    assert_eq!(
        source_count(&sb),
        2,
        "both auto_meld sources must be registered"
    );
    // A's item is installed; B's item is not (register-only).
    assert!(
        sb.claude_home.join("skills/alpha").exists(),
        "alpha from the install=true source must be installed: {:?}",
        sb.claude_home
    );
    assert!(
        !sb.claude_home.join("skills/beta").exists(),
        "beta from the register-only source must NOT be installed"
    );
}

#[test]
fn auto_meld_run_build_hooks_without_install_is_inert() {
    // spec: POL-58
    // spec: POL-59
    // run-build-hooks = true WITHOUT install = true is a harmless no-op: run-build-hooks
    // only gates build hooks during the install pass, and there is no install pass
    // when install is absent. The policy parses, the source registers only, nothing
    // is installed, and sync exits zero.
    let sb = Sandbox::named("am-rbh-noinstall");
    let spec = sb.source_spec();
    let escaped = spec.replace('\\', "\\\\");
    // run-build-hooks set, install absent (default false).
    let body = format!("[[sources.auto-meld]]\nrepo = \"{escaped}\"\nrun-build-hooks = true\n");
    let policy = write_policy(&sb, &body);

    let r = sb.mind_env(&["sync"], &[("MIND_POLICY_FILE", policy.as_str())]);
    assert!(
        r.success,
        "run-build-hooks without install must be a harmless no-op: stdout={} stderr={}",
        r.stdout, r.stderr
    );

    // Source registered, nothing installed.
    assert_eq!(
        source_count(&sb),
        1,
        "the source must be registered when only run-build-hooks is set"
    );
    let recall = sb.mind_env(
        &["recall", "--json"],
        &[("MIND_POLICY_FILE", policy.as_str())],
    );
    assert!(
        !recall.stdout.contains("\"installed\": true"),
        "no items may be installed when install is absent (run-build-hooks alone is inert): {}",
        recall.stdout
    );
}
