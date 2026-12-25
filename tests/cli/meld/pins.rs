use super::*;

#[test]
fn meld_follow_branch_clones_named_branch_and_persists_pin() {
    // spec: CLI-17, CLI-18, STO-18
    let (sb, sha_v1, _sha_v2) = make_pinnable_repo("pintest-follow");
    let spec = sb.source_spec();

    let r = sb.mind(&["meld", &spec, "--pin", "branch=stable", "--register-only"]);
    assert!(r.success, "meld --pin branch=: {}", r.stderr);

    // The recorded commit is at stable (sha_v1), not main tip (sha_v2).
    let commit = read_source_commit(&sb);
    assert_eq!(commit, sha_v1, "follow-branch=stable should record sha_v1");

    // The persisted pin has kind=follow-branch and value=stable.
    let pin_json = read_source_pin_json(&sb);
    assert!(
        pin_json.contains("follow-branch"),
        "pin kind should be follow-branch: {pin_json}"
    );
    assert!(
        pin_json.contains("stable"),
        "pin value should be stable: {pin_json}"
    );
}

#[test]
fn meld_pin_tag_clones_at_tag_and_persists_pin() {
    // spec: CLI-17, CLI-18, STO-18
    let (sb, sha_v1, _sha_v2) = make_pinnable_repo("pintest-tag");
    let spec = sb.source_spec();

    let r = sb.mind(&["meld", &spec, "--pin", "tag=v1.0", "--register-only"]);
    assert!(r.success, "meld --pin tag=: {}", r.stderr);

    // Should be at the tagged commit.
    let commit = read_source_commit(&sb);
    assert_eq!(commit, sha_v1, "pin-tag=v1.0 should record sha_v1");

    let pin_json = read_source_pin_json(&sb);
    assert!(
        pin_json.contains("\"tag\""),
        "pin kind should be tag: {pin_json}"
    );
    assert!(
        pin_json.contains("v1.0"),
        "pin value should be v1.0: {pin_json}"
    );
}

#[test]
fn meld_pin_ref_clones_at_specific_commit_and_persists_pin() {
    // spec: CLI-17, CLI-18, STO-18
    let (sb, sha_v1, _sha_v2) = make_pinnable_repo("pintest-ref");
    let spec = sb.source_spec();

    let r = sb.mind(&["meld", &spec, "--pin", &sha_v1, "--register-only"]);
    assert!(r.success, "meld --pin <sha>: {}", r.stderr);

    let commit = read_source_commit(&sb);
    assert_eq!(commit, sha_v1, "pin-ref should record sha_v1");

    let pin_json = read_source_pin_json(&sb);
    assert!(
        pin_json.contains("\"ref\""),
        "pin kind should be ref: {pin_json}"
    );
    assert!(
        pin_json.contains(&sha_v1),
        "pin value should be the sha: {pin_json}"
    );
}

#[test]
fn meld_default_branch_pin_is_at_main_tip() {
    // spec: CLI-17 (no flag -> default branch), STO-18 (DefaultBranch persisted)
    let (sb, _sha_v1, sha_v2) = make_pinnable_repo("pintest-default");
    let spec = sb.source_spec();

    let r = sb.mind(&["meld", &spec, "--register-only"]);
    assert!(r.success, "meld default: {}", r.stderr);

    // Default branch (main) tip is sha_v2.
    let commit = read_source_commit(&sb);
    assert_eq!(commit, sha_v2, "default branch should be at main tip");

    let pin_json = read_source_pin_json(&sb);
    assert!(
        pin_json.contains("default-branch"),
        "pin kind should be default-branch: {pin_json}"
    );
}

#[test]
fn meld_two_pin_flags_is_a_usage_error() {
    // spec: CLI-17
    let sb = Sandbox::new();
    let spec = sb.source_spec();

    let r = sb.mind(&[
        "meld",
        &spec,
        "--pin",
        "branch=main",
        "--pin",
        "tag=v1",
        "--register-only",
    ]);
    assert!(
        !r.success,
        "two pin flags must be rejected: stdout={} stderr={}",
        r.stdout, r.stderr
    );
    assert!(
        r.stderr.contains("cannot be used multiple times"),
        "stderr={}",
        r.stderr
    );
    let sources = sb.mind(&["recall", "--sources"]);
    assert!(
        sources.stdout.contains("no sources melded"),
        "nothing should be registered after a conflict error: {}",
        sources.stdout
    );
}

// ---- reworked pin CLI: single `--pin` verb (CLI-200, CLI-201) ----------------

#[test]
fn meld_pin_head_freezes_default_tip() {
    // spec: CLI-200, CLI-18 - `--pin HEAD` freezes the resolved floating tip
    // (the default branch here) to its current commit as an immutable ref.
    let (sb, _sha_v1, sha_v2) = make_pinnable_repo("pintest-pin-head");
    let spec = sb.source_spec();

    let r = sb.mind(&["meld", &spec, "--pin", "HEAD", "--register-only"]);
    assert!(r.success, "meld --pin HEAD: {}", r.stderr);

    let commit = read_source_commit(&sb);
    assert_eq!(commit, sha_v2, "--pin HEAD should freeze the main tip");

    let pin_json = read_source_pin_json(&sb);
    assert!(
        pin_json.contains("\"ref\""),
        "--pin HEAD should persist a ref pin: {pin_json}"
    );
    assert!(
        pin_json.contains(&sha_v2),
        "the frozen ref should be the tip sha: {pin_json}"
    );
}

#[test]
fn meld_pin_requires_a_value() {
    // spec: CLI-200 - `--pin` takes a required value; a valueless `--pin` is a
    // clap usage error. Requiring a value is what removes the optional-value
    // positional-swallow footgun (there is no bare form to consume the next arg).
    let (sb, _sha_v1, _sha_v2) = make_pinnable_repo("pintest-pin-noval");
    let spec = sb.source_spec();

    let r = sb.mind(&["meld", &spec, "--pin", "--register-only"]);
    assert!(!r.success, "valueless --pin must be a usage error");
    let sources = sb.mind(&["recall", "--sources"]);
    assert!(
        sources.stdout.contains("no sources melded"),
        "nothing registered after a valueless --pin: {}",
        sources.stdout
    );
}

#[test]
fn meld_pin_empty_branch_name_is_invalid_ref() {
    // spec: CLI-201 - `--pin branch=` (empty name) reaches validate_ref_value and
    // is rejected, not silently taken as a follow-branch of "".
    let (sb, _sha_v1, _sha_v2) = make_pinnable_repo("pintest-pin-emptybranch");
    let spec = sb.source_spec();

    let r = sb.mind(&["meld", &spec, "--pin", "branch=", "--register-only"]);
    assert!(!r.success, "an empty branch name must fail");
    assert_eq!(
        source_count(&sb),
        0,
        "nothing registered after an empty branch name"
    );
}

#[test]
fn meld_pin_abbreviated_sha_freezes_that_commit() {
    // spec: CLI-200 - a bare ref that is an abbreviated sha resolves and freezes
    // to the full commit, same as a 40-hex sha.
    let (sb, sha_v1, _sha_v2) = make_pinnable_repo("pintest-pin-shortsha");
    let spec = sb.source_spec();

    let short = &sha_v1[..8];
    let r = sb.mind(&["meld", &spec, "--pin", short, "--register-only"]);
    assert!(r.success, "meld --pin <short-sha>: {}", r.stderr);

    let commit = read_source_commit(&sb);
    assert_eq!(
        commit, sha_v1,
        "short sha should resolve to the full commit"
    );
    let pin_json = read_source_pin_json(&sb);
    assert!(
        pin_json.contains("\"ref\"") && pin_json.contains(&sha_v1),
        "a short-sha freeze should persist the full-sha ref: {pin_json}"
    );
}

#[test]
fn meld_pin_branch_value_freezes_that_branch_tip() {
    // spec: CLI-200 - `--pin <branch>` resolves the branch to its current commit
    // and freezes it (a snapshot, not a follow).
    let (sb, sha_v1, _sha_v2) = make_pinnable_repo("pintest-pin-branch");
    let spec = sb.source_spec();

    let r = sb.mind(&["meld", &spec, "--pin", "stable", "--register-only"]);
    assert!(r.success, "meld --pin stable: {}", r.stderr);

    let commit = read_source_commit(&sb);
    assert_eq!(commit, sha_v1, "--pin stable should freeze stable's tip");

    let pin_json = read_source_pin_json(&sb);
    assert!(
        pin_json.contains("\"ref\""),
        "--pin <branch> should persist a ref, not follow-branch: {pin_json}"
    );
    assert!(
        pin_json.contains(&sha_v1),
        "the frozen ref should be stable's sha: {pin_json}"
    );
}

#[test]
fn meld_pin_tag_value_freezes_tag_commit() {
    // spec: CLI-200 - `--pin <tag>` resolves the tag to its current commit and
    // persists it as a ref (the resolved sha, NOT the literal tag name, so a later
    // upstream re-point of the tag does not move this source).
    let (sb, sha_v1, _sha_v2) = make_pinnable_repo("pintest-pin-tagval");
    let spec = sb.source_spec();

    let r = sb.mind(&["meld", &spec, "--pin", "v1.0", "--register-only"]);
    assert!(r.success, "meld --pin v1.0: {}", r.stderr);

    let commit = read_source_commit(&sb);
    assert_eq!(commit, sha_v1, "--pin v1.0 should freeze the tag's commit");

    let pin_json = read_source_pin_json(&sb);
    assert!(
        pin_json.contains("\"ref\""),
        "--pin <tag> should persist a ref, not a tag pin: {pin_json}"
    );
    assert!(
        pin_json.contains(&sha_v1) && !pin_json.contains("v1.0"),
        "the ref value must be the resolved sha, not the literal tag: {pin_json}"
    );
}

#[test]
fn meld_pin_sha_value_is_exact_ref() {
    // spec: CLI-200 - `--pin <sha>` freezes that exact commit.
    let (sb, sha_v1, _sha_v2) = make_pinnable_repo("pintest-pin-sha");
    let spec = sb.source_spec();

    let r = sb.mind(&["meld", &spec, "--pin", &sha_v1, "--register-only"]);
    assert!(r.success, "meld --pin <sha>: {}", r.stderr);

    let commit = read_source_commit(&sb);
    assert_eq!(commit, sha_v1, "--pin <sha> should record that sha");

    let pin_json = read_source_pin_json(&sb);
    assert!(
        pin_json.contains("\"ref\"") && pin_json.contains(&sha_v1),
        "--pin <sha> should persist a ref at that sha: {pin_json}"
    );
}

#[test]
fn meld_pin_head_freezes_the_directive_selected_branch() {
    // spec: CLI-200 - `--pin HEAD` freezes the point the lower-precedence layers
    // chose (here a `[source]` follow-branch directive), not the default branch:
    // it changes float->freeze, it does not change the branch selection.
    let (sb, sha_v1, _sha_v2) = make_pinnable_repo("pintest-pin-directive");
    sb.write_and_commit("mind.toml", "[source]\nfollow-branch = \"stable\"\n");
    let spec = sb.source_spec();

    let r = sb.mind(&["meld", &spec, "--pin", "HEAD", "--register-only"]);
    assert!(r.success, "meld --pin HEAD over directive: {}", r.stderr);

    let commit = read_source_commit(&sb);
    assert_eq!(
        commit, sha_v1,
        "--pin HEAD should freeze stable's tip (the directive's branch)"
    );
    let pin_json = read_source_pin_json(&sb);
    assert!(
        pin_json.contains("\"ref\""),
        "the frozen directive branch should persist as a ref: {pin_json}"
    );
}

#[test]
fn meld_pin_branch_equals_tracks_branch() {
    // spec: CLI-201 - `--pin branch=<name>` tracks that branch (float).
    let (sb, sha_v1, _sha_v2) = make_pinnable_repo("pintest-follow-branch-spec");
    let spec = sb.source_spec();

    let r = sb.mind(&["meld", &spec, "--pin", "branch=stable", "--register-only"]);
    assert!(r.success, "meld --pin branch=stable: {}", r.stderr);

    let commit = read_source_commit(&sb);
    assert_eq!(commit, sha_v1, "--pin branch=stable records stable's tip");
    let pin_json = read_source_pin_json(&sb);
    assert!(
        pin_json.contains("follow-branch") && pin_json.contains("stable"),
        "pin should be follow-branch=stable: {pin_json}"
    );
}

#[test]
fn meld_pin_tag_equals_tracks_moving_tag() {
    // spec: CLI-201 - `--pin tag=<name>` records a tag pin (moving tag).
    let (sb, sha_v1, _sha_v2) = make_pinnable_repo("pintest-follow-tag-spec");
    let spec = sb.source_spec();

    let r = sb.mind(&["meld", &spec, "--pin", "tag=v1.0", "--register-only"]);
    assert!(r.success, "meld --pin tag=v1.0: {}", r.stderr);

    let commit = read_source_commit(&sb);
    assert_eq!(commit, sha_v1, "--pin tag=v1.0 records the tag's commit");
    let pin_json = read_source_pin_json(&sb);
    assert!(
        pin_json.contains("\"tag\"") && pin_json.contains("v1.0"),
        "pin should be tag=v1.0: {pin_json}"
    );
}

#[test]
fn pinning_a_local_directory_that_is_not_a_repo_root_names_the_cause() {
    // spec: CLI-274 VER-81 -- a pin clones the directory, which only works at
    // the root of a repo, so both a plain directory and one inside a repo are
    // refused by name instead of with git's "does not exist".
    let sb = Sandbox::new();
    let plain = sb.base.join("plain");
    write(
        &plain.join("agents/solo.md"),
        "---\nname: solo\n---\n# solo\n",
    );
    let inside = sb.source.join("nested");
    write(
        &inside.join("agents/solo.md"),
        "---\nname: solo\n---\n# solo\n",
    );

    for dir in [&plain, &inside] {
        let spec = dir.to_string_lossy().into_owned();
        for pin in ["HEAD", "v1", "branch=main", "tag=v1", "version=^1"] {
            let r = sb.mind(&["meld", &spec, "--pin", pin, "--yes"]);
            assert!(!r.success, "{spec} {pin}: {}", r.stdout);
            assert!(
                r.stderr.contains("is not the root of a git repository")
                    && !r.stderr.contains("fatal:"),
                "{spec} {pin}: {}",
                r.stderr
            );
        }
        let r = sb.mind(&["meld", &spec, "--pin", "HEAD", "--json", "--register-only"]);
        assert!(
            r.stdout.contains("\"not-a-repo-root\""),
            "{} {}",
            r.stdout,
            r.stderr
        );
        // Without a pin the directory is linked as it is; pinning it later is
        // refused the same way and leaves it linked.
        let r = sb.mind(&["meld", &spec, "--yes"]);
        assert!(r.success, "{}", r.stderr);
        let r = sb.mind(&["meld", &spec, "--pin", "HEAD", "--yes"]);
        assert!(!r.success, "{}", r.stdout);
        assert!(
            r.stderr.contains("is not the root of a git repository"),
            "{}",
            r.stderr
        );
        let name = dir.file_name().unwrap().to_string_lossy();
        assert!(sb.mind(&["unmeld", &name, "--yes"]).success);
    }
}

#[test]
fn meld_pin_bad_key_is_usage_error() {
    // spec: CLI-201 - a value with an unrecognized `key=` form is a BadPinSpec
    // error, so a mistyped key is not silently treated as a ref name.
    let (sb, _sha_v1, _sha_v2) = make_pinnable_repo("pintest-pin-badkey");
    let spec = sb.source_spec();

    let r = sb.mind(&["meld", &spec, "--pin", "brnach=stable", "--register-only"]);
    assert!(!r.success, "an unrecognized --pin key must fail");
    assert!(
        r.stderr.contains("invalid --pin value"),
        "expected the BadPinSpec error, got: {}",
        r.stderr
    );
    let sources = sb.mind(&["recall", "--sources"]);
    assert!(
        sources.stdout.contains("no sources melded"),
        "nothing registered after a bad --pin value: {}",
        sources.stdout
    );
}

#[test]
fn meld_pin_frozen_branch_does_not_advance_on_sync() {
    // spec: CLI-200, CLI-55 - a `--pin <branch>` freeze records a ref, so a later
    // upstream commit on that branch does NOT move the source on sync (the
    // freeze-vs-follow distinction, proven behaviorally at the meld level).
    let (sb, sha_v1, _sha_v2) = make_pinnable_repo("pintest-pin-frozen-sync");
    let spec = sb.source_spec();

    let r = sb.mind(&["meld", &spec, "--pin", "stable", "--register-only"]);
    assert!(r.success, "meld --pin stable: {}", r.stderr);
    assert_eq!(read_source_commit(&sb), sha_v1, "frozen at stable's tip");

    // Advance the stable branch upstream, then sync.
    git(&sb.source, &["checkout", "-q", "stable"]);
    write(
        &sb.source.join("agents/dev.md"),
        "---\nname: dev\ndescription: dev agent v3\n---\n# dev v3\n",
    );
    git(&sb.source, &["commit", "-aqm", "stable moves"]);
    git(&sb.source, &["checkout", "-q", "main"]);

    assert!(sb.mind(&["sync"]).success, "sync should succeed");
    assert_eq!(
        read_source_commit(&sb),
        sha_v1,
        "a frozen ref must not advance when its branch moves"
    );
}

#[test]
fn meld_pin_freeze_satisfies_require_pinned_policy() {
    // spec: CLI-200, POL-20 - a `--pin <branch>` freeze persists a ref, so it is
    // accepted under a `require-pinned` policy even though the point it freezes is
    // an otherwise-floating branch (which a bare follow would be refused for).
    let (sb, sha_v1, _sha_v2) = make_pinnable_repo("pintest-pin-policy");
    let policy = write_policy(
        &sb,
        "[sources]\npinned = true\nlock = true\nallow = [\"local/*/pintest-pin-policy\"]\n",
    );
    let spec = sb.source_spec();

    // A plain follow of a branch is refused under require-pinned...
    let refused = sb.mind_env(
        &["meld", &spec, "--pin", "branch=stable", "--register-only"],
        &[("MIND_POLICY_FILE", policy.as_str())],
    );
    assert!(
        !refused.success,
        "following a branch must be refused under require-pinned: {}",
        refused.stdout
    );
    assert!(
        refused.stderr.contains("must be pinned"),
        "refusal should be the require-pinned one, got: {}",
        refused.stderr
    );
    assert_eq!(source_count(&sb), 0, "nothing registered on refusal");

    // ...but freezing that same branch is accepted (it persists a ref).
    let r = sb.mind_env(
        &["meld", &spec, "--pin", "stable", "--register-only"],
        &[("MIND_POLICY_FILE", policy.as_str())],
    );
    assert!(
        r.success,
        "a --pin freeze must satisfy require-pinned: {}",
        r.stderr
    );
    assert_eq!(read_source_commit(&sb), sha_v1);
    let pin_json = read_source_pin_json(&sb);
    assert!(
        pin_json.contains("\"ref\""),
        "the accepted pin must be a ref: {pin_json}"
    );
}

// --- CLI-209: a re-meld carrying `--pin` re-pins the already-registered
// source, unlike the CLI-206 discovery flags (which stay no-ops). ---------
