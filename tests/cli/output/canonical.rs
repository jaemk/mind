use super::*;

#[test]
fn meld_register_only_is_canonical() {
    // spec: CLI-165 - `--register-only` is the canonical flag; `--link-only` is a
    // hidden deprecated alias that still works.
    let sb = Sandbox::new();
    let spec = sb.source_spec();

    // The new canonical flag registers without installing.
    assert!(
        sb.mind(&["meld", &spec, "--register-only"]).success,
        "--register-only must succeed"
    );
    // Verify nothing was installed - no symlink in the lobe.
    let skill_link = sb.claude_home.join("skills/review");
    assert!(
        !skill_link.exists(),
        "--register-only must not install items: lobe symlink exists at {skill_link:?}"
    );
}

#[test]
fn unmeld_keep_items_is_canonical() {
    // spec: CLI-166 - `--keep-items` is the canonical flag; `--unlink-only` is a
    // hidden deprecated alias that still works.
    let sb = melded();
    assert!(sb.mind(&["learn", "review"]).success);

    let r = sb.mind(&["unmeld", "agents", "--keep-items", "--yes"]);
    assert!(r.success, "--keep-items must succeed: {}", r.stderr);

    // The item's symlink must still exist in the lobe.
    assert!(
        sb.claude_home.join("skills/review").exists()
            || sb.claude_home.join("skills/review/SKILL.md").exists(),
        "--keep-items must preserve the installed item"
    );
}

#[test]
fn mutation_result_schema_field() {
    // spec: CLI-168 - every mutation JSON result carries `"schema": 1`.
    let sb = melded();
    let r = sb.mind(&["learn", "review", "--json"]);
    assert!(r.success, "{}", r.stderr);
    let v: serde_json::Value =
        serde_json::from_str(&r.stdout).expect("learn --json must produce JSON");
    assert_eq!(
        v["schema"], 1,
        "mutation result must carry schema:1: {}",
        r.stdout
    );
    assert!(
        v["action"].is_string(),
        "action must be present: {}",
        r.stdout
    );
}

#[test]
fn upgrade_no_sync_flag_is_accepted() {
    // spec: CLI-169 - `upgrade --no-sync` skips the pre-upgrade source fetch.
    // Verifies the flag is wired; full sync-vs-no-sync diff is covered by the
    // next test.
    let sb = melded();
    assert!(sb.mind(&["learn", "review"]).success);
    let r = sb.mind(&["upgrade", "--no-sync"]);
    // Either exits 0 (nothing to upgrade) or 1 (pending); must not crash with
    // "unexpected argument --no-sync".
    assert!(
        !r.stderr.contains("unexpected argument"),
        "--no-sync must be a recognized flag: {}",
        r.stderr
    );
    assert!(
        !r.stderr.contains("error: unrecognized"),
        "--no-sync must be a recognized flag: {}",
        r.stderr
    );
}

#[test]
fn upgrade_syncs_before_computing_delta() {
    // spec: CLI-169 - `upgrade` syncs each source first by default; `--no-sync`
    // keeps the old checkout and installed content until the default upgrade.
    let sb = Sandbox::new();
    let spec = sb.source_spec();

    // Meld as a clone (--follow-branch main makes it non-linked).
    assert!(
        sb.mind(&["meld", &spec, "--follow-branch", "main", "--register-only"])
            .success,
        "meld --follow-branch failed"
    );
    assert!(sb.mind(&["learn", "review"]).success, "learn review failed");
    let link = sb.claude_home.join("skills/review/SKILL.md");
    let original = std::fs::read_to_string(&link).expect("learned skill");
    let checkout = clone_dir_of(&sb, "agents").join("skills/review/SKILL.md");
    let commit = read_source_commit(&sb);

    let updated = "---\ndescription: updated skill\n---\n# review v2\n";
    sb.write_and_commit("skills/review/SKILL.md", updated);

    let no_sync = sb.mind(&["upgrade", "--no-sync", "--yes"]);
    assert!(no_sync.success, "--no-sync failed: {}", no_sync.stderr);
    assert_eq!(
        read_source_commit(&sb),
        commit,
        "--no-sync keeps the old commit"
    );
    assert_eq!(
        std::fs::read_to_string(&checkout).unwrap(),
        original,
        "--no-sync keeps the old checkout"
    );
    assert_eq!(
        std::fs::read_to_string(&link).unwrap(),
        original,
        "--no-sync keeps the installed content"
    );

    let with_sync = sb.mind(&["upgrade", "--yes"]);
    assert!(
        with_sync.success,
        "default upgrade failed: {}",
        with_sync.stderr
    );
    assert_eq!(
        std::fs::read_to_string(&link).unwrap(),
        updated,
        "the default upgrade must install the new content"
    );
    assert_ne!(
        read_source_commit(&sb),
        commit,
        "default upgrade records the new commit"
    );
}
