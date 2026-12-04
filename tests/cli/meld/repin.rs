use super::*;

#[test]
fn remeld_pin_repins_to_a_tag_and_changes_recorded_commit() {
    // spec: CLI-209 - a re-meld's `--pin` resolves the new pin, re-checks-out
    // the clone (here the resolved commit differs from the recorded one --
    // this is also the "first pin on a still-linked local source" transition,
    // since `make_pinnable_repo`'s first meld below carries no --pin), and
    // records the new pin and commit, reporting the change.
    let (sb, sha_v1, sha_v2) = make_pinnable_repo("pintest-remeld-tag");
    let spec = sb.source_spec();

    let first = sb.mind(&["meld", &spec, "--register-only"]);
    assert!(first.success, "first meld failed: {}", first.stderr);
    assert_eq!(
        read_source_commit(&sb),
        sha_v2,
        "an unpinned meld records the default branch tip"
    );

    let r = sb.mind(&["meld", &spec, "--register-only", "--pin", "v1.0"]);
    assert!(
        r.success,
        "re-meld --pin v1.0 failed: {} {}",
        r.stdout, r.stderr
    );
    assert!(
        r.stdout.contains("re-pinned"),
        "the source must report the re-pin: {}",
        r.stdout
    );
    // `--pin` must not ALSO be named on the CLI-206 ignored-flags note: it is
    // honored now (CLI-209), not dropped.
    assert!(
        !r.stdout.contains("--pin"),
        "--pin must not appear in an ignored-flags note now that it is honored: {}",
        r.stdout
    );
    assert_eq!(
        read_source_commit(&sb),
        sha_v1,
        "the re-pin must record the tag's commit, not the prior default-branch tip"
    );
    let pin_json = read_source_pin_json(&sb);
    assert!(
        pin_json.contains("\"ref\"") && pin_json.contains(&sha_v1),
        "a --pin <ref> freeze must persist a ref pin at the resolved commit: {pin_json}"
    );
}

#[test]
fn remeld_pin_to_the_same_value_is_a_noop() {
    // spec: CLI-209 - re-pinning to the value already recorded (no upstream
    // movement) is a no-op: the recorded pin/commit are unchanged and the
    // source reports that it is already pinned there rather than "re-pinned".
    let (sb, sha_v1, _sha_v2) = make_pinnable_repo("pintest-remeld-noop");
    let spec = sb.source_spec();

    let first = sb.mind(&["meld", &spec, "--register-only", "--pin", "v1.0"]);
    assert!(first.success, "first meld failed: {}", first.stderr);
    assert_eq!(read_source_commit(&sb), sha_v1);

    let r = sb.mind(&["meld", &spec, "--register-only", "--pin", "v1.0"]);
    assert!(
        r.success,
        "re-pin to the same tag failed: {} {}",
        r.stdout, r.stderr
    );
    assert!(
        r.stdout.contains("already pinned"),
        "re-pinning to the already-recorded value must say so: {}",
        r.stdout
    );
    assert!(
        !r.stdout.contains("re-pinned"),
        "re-pinning to the already-recorded value must not report a change: {}",
        r.stdout
    );
    assert_eq!(
        read_source_commit(&sb),
        sha_v1,
        "a no-op re-pin must not change the recorded commit"
    );
}

#[test]
fn remeld_pin_bad_value_fails_without_corrupting_source() {
    // spec: CLI-209 - a re-pin resolution/checkout failure (a nonexistent ref)
    // must leave the source's recorded pin/commit exactly as they were: every
    // git operation runs before any registry field is mutated or the registry
    // is saved.
    let (sb, _sha_v1, sha_v2) = make_pinnable_repo("pintest-remeld-bad-pin");
    let spec = sb.source_spec();

    let first = sb.mind(&["meld", &spec, "--register-only"]);
    assert!(first.success, "first meld failed: {}", first.stderr);
    assert_eq!(read_source_commit(&sb), sha_v2);
    let pin_before = read_source_pin_json(&sb);

    let r = sb.mind(&[
        "meld",
        &spec,
        "--register-only",
        "--pin",
        "does-not-exist-anywhere",
    ]);
    assert!(
        !r.success,
        "a re-pin to a nonexistent ref must fail: {} {}",
        r.stdout, r.stderr
    );
    assert_eq!(
        read_source_commit(&sb),
        sha_v2,
        "a failed re-pin must not change the recorded commit"
    );
    assert_eq!(
        read_source_pin_json(&sb),
        pin_before,
        "a failed re-pin must not change the recorded pin"
    );
    assert_eq!(source_count(&sb), 1, "the source must remain registered");
}

#[test]
fn remeld_pin_marks_installed_items_out_of_date_when_commit_moves() {
    // spec: CLI-209 - a re-meld's `--pin` re-checks-out the source's clone at
    // the resolved commit; `recall`/`upgrade` already detect drift by
    // comparing an installed item's recorded hash against the source's
    // current content (CLI-75/LIFE-11), so once the pin moves the commit
    // forward, an item whose content changed there is reported out of date
    // exactly as any other upstream change is -- no separate mechanism is
    // needed.
    let sb = Sandbox::new();
    let spec = sb.source_spec();
    let r = sb.mind(&["meld", &spec, "--yes"]);
    assert!(r.success, "meld failed: {} {}", r.stdout, r.stderr);

    // Fresh install: not out of date yet.
    let fresh = sb.mind(&["recall", "skill:review"]);
    assert!(
        !fresh.stdout.contains("out of date"),
        "a fresh install must not be out of date: {}",
        fresh.stdout
    );

    // Advance the source with a real commit (the item installed from the
    // prior commit is now behind).
    sb.edit_source();

    // Re-meld with `--pin HEAD`: freezes the (now-advanced) default branch
    // tip.
    let r = sb.mind(&["meld", &spec, "--pin", "HEAD"]);
    assert!(
        r.success,
        "re-meld --pin HEAD failed: {} {}",
        r.stdout, r.stderr
    );
    assert!(
        r.stdout.contains("re-pinned"),
        "the source must report a re-pin (the commit moved): {}",
        r.stdout
    );

    let after = sb.mind(&["recall", "skill:review"]);
    assert!(
        after.success,
        "recall failed: {} {}",
        after.stdout, after.stderr
    );
    assert!(
        after.stdout.contains("out of date"),
        "the installed item must be reported out of date after the pin moved \
         the source's recorded commit: {}",
        after.stdout
    );
}

#[test]
fn meld_deprecated_aliases_map_and_conflict() {
    // spec: CLI-202 - the deprecated `--pin-ref` alias still freezes a commit,
    // and mixing a deprecated alias with `--pin` is still ConflictingPin.
    let (sb, sha_v1, _sha_v2) = make_pinnable_repo("pintest-deprecated-alias");
    let spec = sb.source_spec();

    let r = sb.mind(&["meld", &spec, "--pin-ref", &sha_v1]);
    assert!(r.success, "deprecated --pin-ref: {}", r.stderr);
    let pin_json = read_source_pin_json(&sb);
    assert!(
        pin_json.contains("\"ref\"") && pin_json.contains(&sha_v1),
        "--pin-ref should still persist a ref: {pin_json}"
    );

    // A deprecated alias plus `--pin` counts toward the at-most-one rule.
    let (sb2, _s1, _s2) = make_pinnable_repo("pintest-deprecated-conflict");
    let spec2 = sb2.source_spec();
    let r2 = sb2.mind(&["meld", &spec2, "--pin", "HEAD", "--follow-branch", "main"]);
    assert!(!r2.success, "--pin with a deprecated alias must conflict");
    assert!(
        r2.stderr.contains("conflicting pin flags"),
        "expected ConflictingPin, got: {}",
        r2.stderr
    );
}
