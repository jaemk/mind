use super::*;

#[test]
fn example_policy_validates() {
    // spec: POL-50
    // The shipped example managed policy validates clean via `review --policy`,
    // so the example cannot rot as the policy parser/validator changes.
    let sb = Sandbox::new();
    let policy = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/policy/policy.toml");
    let r = sb.mind(&["review", "--policy", policy.to_str().unwrap()]);
    assert!(
        r.success,
        "example policy must validate clean:\nstdout: {}\nstderr: {}",
        r.stdout, r.stderr
    );
    assert!(
        r.stdout.contains("valid (no issues found)"),
        "the review must report a clean bill, not merely exit 0: {}",
        r.stdout
    );
}

#[test]
fn meld_refused_when_not_in_allow_and_locked() {
    // spec: POL-11
    let sb = Sandbox::named("agents");
    let spec = sb.source_spec();
    // allow lists a different repo name; lock enforces it.
    let policy = write_policy(
        &sb,
        "[sources]\nlock = true\nallow = [\"local/*/other-repo\"]\n",
    );
    let r = sb.mind_env(
        &["meld", &spec, "--register-only"],
        &[("MIND_POLICY_FILE", policy.as_str())],
    );
    assert!(
        !r.success,
        "locked non-allowed meld must fail: {}",
        r.stdout
    );
    assert!(
        r.stderr.contains("not permitted by the managed"),
        "error should mention the source is not permitted: {}",
        r.stderr
    );
    // Nothing registered and no clone left on disk for the source. The source's
    // clone dir is sources/local/<base>/agents; the refusal removes it.
    assert_eq!(source_count(&sb), 0, "registry must be unchanged");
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
fn meld_allowed_when_not_in_allow_but_unlocked() {
    // spec: POL-13
    let sb = Sandbox::named("agents");
    let spec = sb.source_spec();
    // lock is off, so allow is advisory: a non-match warns but proceeds.
    let policy = write_policy(
        &sb,
        "[sources]\nlock = false\nallow = [\"local/*/other-repo\"]\n",
    );
    let r = sb.mind_env(
        &["meld", &spec, "--register-only"],
        &[("MIND_POLICY_FILE", policy.as_str())],
    );
    assert!(
        r.success,
        "unlocked non-allowed meld must succeed: {}",
        r.stderr
    );
    assert!(
        r.stderr.contains("not in the managed policy"),
        "a warning should be printed: {}",
        r.stderr
    );
    assert_eq!(source_count(&sb), 1, "source should be registered");
}

#[test]
fn policy_is_authoritative_over_explicit_user_meld() {
    // spec: POL-3
    // The user explicitly asks to meld this exact source, but a locked policy
    // that does not allow it refuses regardless of user intent.
    let sb = Sandbox::named("agents");
    let spec = sb.source_spec();
    let policy = write_policy(&sb, "[sources]\nlock = true\nallow = []\n");
    let r = sb.mind_env(
        &["meld", &spec, "--register-only"],
        &[("MIND_POLICY_FILE", policy.as_str())],
    );
    assert!(
        !r.success,
        "policy must override the user's explicit meld request: {}",
        r.stdout
    );
    assert!(
        r.stderr.contains("not permitted"),
        "refusal should be explained: {}",
        r.stderr
    );
    assert_eq!(source_count(&sb), 0, "registry must be unchanged");
}

#[test]
fn meld_pinned_policy_refuses_floating_branch_and_allows_tag() {
    // spec: POL-20
    let (sb, _sha_v1, _sha_v2) = make_pinnable_repo("pintest-policy");
    let spec = sb.source_spec();
    // pinned requires a tag/ref. allow matches this repo so only the pin gates.
    let policy = write_policy(
        &sb,
        "[sources]\npinned = true\nlock = true\nallow = [\"local/*/pintest-policy\"]\n",
    );

    // No pin flag => default branch => refused.
    let floating = sb.mind_env(
        &["meld", &spec, "--register-only"],
        &[("MIND_POLICY_FILE", policy.as_str())],
    );
    assert!(
        !floating.success,
        "pinned policy must refuse a default-branch meld: {}",
        floating.stdout
    );
    assert!(
        floating.stderr.contains("must be pinned"),
        "refusal should mention pinning: {}",
        floating.stderr
    );
    assert_eq!(source_count(&sb), 0, "nothing registered on refusal");

    // A tag pin satisfies the policy.
    let tagged = sb.mind_env(
        &["meld", &spec, "--pin", "tag=v1.0", "--register-only"],
        &[("MIND_POLICY_FILE", policy.as_str())],
    );
    assert!(
        tagged.success,
        "pinned policy must accept a --pin tag= meld: {}",
        tagged.stderr
    );
    assert_eq!(source_count(&sb), 1, "tagged source should be registered");
}

#[test]
fn learn_skips_disallowed_source_when_locked() {
    // spec: POL-12
    // Meld under no policy, then apply a locked policy that no longer allows the
    // source: learn must skip it with a notice and not error.
    let sb = melded(); // melds + learns nothing extra; source is registered
    // Confirm the source is present and not yet learned beyond `review`.
    let policy = write_policy(
        &sb,
        "[sources]\nlock = true\nallow = [\"local/*/never-match\"]\n",
    );
    let r = sb.mind_env(
        &["learn", "agent:dev"],
        &[("MIND_POLICY_FILE", policy.as_str())],
    );
    assert!(
        r.success,
        "learn must not error when skipping disallowed sources: {} {}",
        r.stdout, r.stderr
    );
    assert!(
        r.stdout.contains("skipping") && r.stdout.contains("not permitted"),
        "learn should report the skipped source: {}",
        r.stdout
    );
    // The item was not installed.
    let recall = sb.mind_env(
        &["recall", "agent:dev"],
        &[("MIND_POLICY_FILE", policy.as_str())],
    );
    assert!(
        !recall.success,
        "the disallowed item must not be installed: {}",
        recall.stdout
    );
}

#[test]
fn sync_skips_disallowed_source_when_locked() {
    // spec: POL-12
    let sb = melded();
    let policy = write_policy(
        &sb,
        "[sources]\nlock = true\nallow = [\"local/*/never-match\"]\n",
    );
    let r = sb.mind_env(&["sync"], &[("MIND_POLICY_FILE", policy.as_str())]);
    assert!(
        r.success,
        "sync must not error on a skipped source: {} {}",
        r.stdout, r.stderr
    );
    assert!(
        r.stdout.contains("skipping") && r.stdout.contains("not permitted"),
        "sync should report the skipped source: {}",
        r.stdout
    );
}

/// A locked policy that allows none of the sandbox's sources.
fn allows_nothing(sb: &Sandbox) -> String {
    write_policy(
        sb,
        "[sources]\nlock = true\nallow = [\"local/*/never-match\"]\n",
    )
}

/// The `skipped` a result document must carry for `sb`'s only source.
fn skipped_source(sb: &Sandbox) -> serde_json::Value {
    serde_json::json!([{
        "source": format!("local/{}/agents", sb.base_name()),
        "reason": "source-not-allowed",
    }])
}

#[test]
fn learn_json_lists_a_source_the_policy_does_not_allow() {
    // spec: POL-76 POL-12 CLI-153 CLI-217
    let sb = melded();
    let policy = allows_nothing(&sb);
    let envs = [("MIND_POLICY_FILE", policy.as_str())];
    for (args, outcome) in [
        (&["learn", "*", "--yes", "--json"][..], "no-op"),
        (&["learn", "*", "--dry-run", "--json"][..], "dry-run"),
    ] {
        let r = sb.mind_env(args, &envs);
        assert!(r.success, "{args:?}: {} {}", r.stdout, r.stderr);
        let doc = parse_json(&r.stdout);
        assert_eq!(doc["outcome"], outcome, "{args:?}: {doc:#}");
        assert_eq!(doc["skipped"], skipped_source(&sb), "{args:?}: {doc:#}");
        assert!(
            r.stderr.contains("skipping agent:dev") && r.stderr.contains("not permitted"),
            "{args:?}: {}",
            r.stderr
        );
    }
    assert!(
        !sb.mind_home.join("manifest.json").exists(),
        "nothing may be installed"
    );
}

#[test]
fn learn_of_a_blocked_item_neither_lists_nor_counts_its_dependencies() {
    // spec: POL-76 -- the closure of an item that will not install added its
    // dependency to the preview, and `--json` refused the batch for want of a
    // confirmation of it.
    let sb = Sandbox::new();
    sb.write_and_commit(
        "skills/lead/SKILL.md",
        "---\ndescription: Needs dev\nrequires: agent:dev\n---\n# lead\n",
    );
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    let policy = allows_nothing(&sb);
    let envs = [("MIND_POLICY_FILE", policy.as_str())];
    let r = sb.mind_env(&["learn", "lead", "--json"], &envs);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert_eq!(parse_json(&r.stdout)["outcome"], "no-op", "{}", r.stdout);
    let r = sb.mind_env(&["learn", "lead", "--dry-run"], &envs);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert!(!r.stdout.contains("agent:dev"), "{}", r.stdout);
    assert!(r.stdout.contains("skipping skill:lead"), "{}", r.stdout);
}

#[test]
fn sync_json_lists_a_source_the_policy_does_not_allow() {
    // spec: POL-76 POL-12 CLI-217
    let sb = melded();
    let policy = allows_nothing(&sb);
    let before = read_source_commit(&sb);
    sb.edit_source();
    let r = sb.mind_env(
        &["sync", "--upgrade", "--yes", "--json"],
        &[("MIND_POLICY_FILE", policy.as_str())],
    );
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    let doc = parse_json(&r.stdout);
    assert_eq!(doc["skipped"], skipped_source(&sb), "{doc:#}");
    assert!(
        r.stderr.contains("skipping") && r.stderr.contains("not permitted"),
        "{}",
        r.stderr
    );
    assert_eq!(read_source_commit(&sb), before);
}

#[test]
fn upgrade_leaves_a_source_the_policy_does_not_allow_at_its_commit() {
    // spec: POL-76 POL-12 CLI-169 -- `upgrade` fetched it first, which moved its
    // recorded commit.
    let sb = melded();
    let r = sb.mind(&["learn", "skill:review"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    let before = read_source_commit(&sb);
    sb.edit_source();

    let policy = allows_nothing(&sb);
    let envs = [("MIND_POLICY_FILE", policy.as_str())];
    for args in [
        &["upgrade", "--yes", "--json"][..],
        &["upgrade", "--dry-run", "--json"][..],
    ] {
        let r = sb.mind_env(args, &envs);
        assert!(r.success, "{args:?}: {} {}", r.stdout, r.stderr);
        let doc = parse_json(&r.stdout);
        assert_eq!(doc["skipped"], skipped_source(&sb), "{args:?}: {doc:#}");
        assert!(
            r.stderr.contains("skipping skill:review") && r.stderr.contains("not permitted"),
            "{args:?}: {}",
            r.stderr
        );
    }
    assert_eq!(read_source_commit(&sb), before, "nothing may be fetched");

    // Without the policy the same change is fetched and applied.
    let r = sb.mind(&["upgrade", "--yes"]);
    assert!(
        r.stdout.contains("upgraded skill:review"),
        "{} {}",
        r.stdout,
        r.stderr
    );
    assert_ne!(read_source_commit(&sb), before);
}

#[test]
fn sync_provisions_auto_meld_and_is_idempotent() {
    // spec: POL-32 POL-81
    // The policy declares an auto-meld entry (pinned to a tag). `sync` provisions
    // it: the source appears in the registry. A second sync is a no-op (no new
    // source, no error). The key is spelled the way it was before 1.0.
    let (sb, _v1, _v2) = make_pinnable_repo("automeld-src");
    let spec = sb.source_spec();
    // lock/pinned off so the entry validates without an allow/pin match check on
    // the path spec; the entry itself carries a tag pin.
    let body = format!(
        "[[sources.auto_meld]]\nrepo = \"{spec}\"\ntag = \"v1.0\"\n",
        spec = spec.replace('\\', "\\\\")
    );
    let policy = write_policy(&sb, &body);

    assert_eq!(source_count(&sb), 0, "registry starts empty");
    let r = sb.mind_env(&["sync"], &[("MIND_POLICY_FILE", policy.as_str())]);
    assert!(
        r.success,
        "auto-meld sync should succeed: {} {}",
        r.stdout, r.stderr
    );
    assert_eq!(
        source_count(&sb),
        1,
        "auto_meld entry should be provisioned into the registry: {}",
        r.stdout
    );

    // Idempotent: a second sync provisions nothing new and still succeeds.
    let r2 = sb.mind_env(&["sync"], &[("MIND_POLICY_FILE", policy.as_str())]);
    assert!(
        r2.success,
        "second sync should succeed: {} {}",
        r2.stdout, r2.stderr
    );
    assert_eq!(
        source_count(&sb),
        1,
        "auto-meld provisioning must be idempotent: {}",
        r2.stdout
    );
}

#[test]
fn config_lobes_add_refused_when_lobes_locked() {
    // spec: POL-40
    let sb = Sandbox::named("agents");
    let policy = write_policy(&sb, "[lobes]\nlock = true\ntargets = [\"~/.claude\"]\n");

    // The candidate lobe lives INSIDE the sandbox, not at a shared `/tmp` path.
    // HARN-15 made `config lobes add` create the lobe directory; today the
    // POL-40 refusal returns before that `mkdir_p`, but relying on that ordering
    // would leave a real directory outside the sandbox the moment the order
    // changes. The assertion below also proves the refusal happened before the
    // create, which the shared path could not distinguish from "someone else
    // made it".
    let candidate = sb.base.join("refused-lobe");
    let candidate_str = candidate.to_string_lossy().into_owned();

    // Snapshot the lobe list before the refused add.
    let before = sb.mind_env(
        &["config", "lobes", "list"],
        &[("MIND_POLICY_FILE", policy.as_str())],
    );
    assert!(before.success, "list before: {}", before.stderr);

    let r = sb.mind_env(
        &["config", "lobes", "add", &candidate_str],
        &[("MIND_POLICY_FILE", policy.as_str())],
    );
    assert!(!r.success, "locked lobes add must be refused: {}", r.stdout);
    assert!(
        r.stderr.contains("refused") || r.stderr.contains("pinned"),
        "refusal should be explained: {}",
        r.stderr
    );
    assert!(
        !candidate.exists(),
        "a refused lobe must not have its directory created (HARN-15 runs only \
         after the POL-40 check): {candidate:?}"
    );

    // The lobe list is unchanged: the path was not added.
    let after = sb.mind_env(
        &["config", "lobes", "list"],
        &[("MIND_POLICY_FILE", policy.as_str())],
    );
    assert!(
        !after.stdout.contains(&candidate_str),
        "the refused lobe must not appear: {}",
        after.stdout
    );
}

#[test]
fn upgrade_skips_disallowed_source_when_locked() {
    // spec: POL-12
    // upgrade operates only on sources whose identity matches allow. Meld + learn
    // under no policy, drift the source upstream so an upgrade is pending, then
    // run upgrade under a locked policy that no longer allows the source: the
    // pending upgrade is reported as skipped (not applied) and upgrade exits zero.
    let sb = melded();
    let learn = sb.mind(&["learn", "skill:review"]);
    assert!(
        learn.success,
        "learn failed: {} {}",
        learn.stdout, learn.stderr
    );
    let before = sb.mind(&["recall", "skill:review"]).stdout;

    // Drift the source and refresh the clone (unmanaged sync), so the catalog now
    // differs from the installed hash and upgrade would otherwise apply it.
    sb.edit_source();
    let synced = sb.mind(&["sync"]);
    assert!(
        synced.success,
        "sync failed: {} {}",
        synced.stdout, synced.stderr
    );

    // Now a locked policy that does not allow the source. upgrade must skip it.
    let policy = write_policy(
        &sb,
        "[sources]\nlock = true\nallow = [\"local/*/never-match\"]\n",
    );
    let r = sb.mind_env(
        &["upgrade", "--yes"],
        &[("MIND_POLICY_FILE", policy.as_str())],
    );
    assert!(
        r.success,
        "upgrade must not error when skipping disallowed sources: {} {}",
        r.stdout, r.stderr
    );
    assert!(
        r.stdout.contains("skipping") && r.stdout.contains("not permitted"),
        "upgrade should report the skipped source: {}",
        r.stdout
    );
    assert!(
        !r.stdout.contains("upgraded"),
        "the disallowed item must not be upgraded: {}",
        r.stdout
    );

    // The installed item is unchanged: its recorded commit/hash did not advance.
    // Extract the commit line from each output and compare only that, because the
    // "out of date" status line legitimately differs (the source has drifted but
    // the upgrade was blocked; the displayed outdated marker is expected).
    let after = sb
        .mind_env(
            &["recall", "skill:review"],
            &[("MIND_POLICY_FILE", policy.as_str())],
        )
        .stdout;
    let commit_before = before.lines().find(|l| l.contains("commit")).unwrap_or("");
    let commit_after = after.lines().find(|l| l.contains("commit")).unwrap_or("");
    assert_eq!(
        commit_before, commit_after,
        "the skipped item's recorded commit must not advance: before={before} after={after}"
    );
    let hash_before = before.lines().find(|l| l.contains("hash")).unwrap_or("");
    let hash_after = after.lines().find(|l| l.contains("hash")).unwrap_or("");
    assert_eq!(
        hash_before, hash_after,
        "the skipped item's recorded hash must not advance: before={before} after={after}"
    );
}

#[test]
fn upgrade_applies_allowed_source_while_skipping_disallowed() {
    // spec: POL-12
    // The "rest proceed" half of POL-12: a locked allowlist that matches the
    // source lets upgrade apply the pending upgrade (the same drift that is skipped
    // in the test above is applied here because the source matches allow).
    let sb = melded();
    let learn = sb.mind(&["learn", "skill:review"]);
    assert!(
        learn.success,
        "learn failed: {} {}",
        learn.stdout, learn.stderr
    );

    sb.edit_source();
    let synced = sb.mind(&["sync"]);
    assert!(
        synced.success,
        "sync failed: {} {}",
        synced.stdout, synced.stderr
    );

    // The allow pattern matches this sandbox's local identity, so the lock does
    // not exclude it; the pending upgrade applies.
    let policy = write_policy(
        &sb,
        "[sources]\nlock = true\nallow = [\"local/*/agents\"]\n",
    );
    let r = sb.mind_env(
        &["upgrade", "--yes"],
        &[("MIND_POLICY_FILE", policy.as_str())],
    );
    assert!(r.success, "upgrade failed: {} {}", r.stdout, r.stderr);
    assert!(
        r.stdout.contains("upgraded skill:review"),
        "an allowed source must be upgraded: {}",
        r.stdout
    );
    assert!(
        !r.stdout.contains("skipping"),
        "an allowed source must not be skipped: {}",
        r.stdout
    );
}
