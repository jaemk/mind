use super::*;

#[test]
fn every_reachable_verb_emits_valid_json_under_json_flag() {
    // spec: CLI-153
    // Cross-check: each mutating verb the hermetic fixture can drive produces a
    // single, parseable JSON object under --json (no torn or doubled output).
    let sb = Sandbox::new();
    let spec = sb.source_spec();

    let meld = sb.mind(&["meld", &spec, "--json", "--register-only"]);
    assert!(meld.success, "{}", meld.stderr);
    assert!(parse_json(&meld.stdout).is_object(), "{}", meld.stdout);

    let learn = sb.mind(&["learn", "skill:review", "--json"]);
    assert!(learn.success, "{}", learn.stderr);
    assert!(parse_json(&learn.stdout).is_object(), "{}", learn.stdout);

    let sync = sb.mind(&["sync", "--json"]);
    assert!(sync.success, "{}", sync.stderr);
    assert!(parse_json(&sync.stdout).is_object(), "{}", sync.stdout);

    let upgrade = sb.mind(&["upgrade", "--json"]);
    assert!(upgrade.success, "{}", upgrade.stderr);
    assert!(
        parse_json(&upgrade.stdout).is_object(),
        "{}",
        upgrade.stdout
    );

    let forget = sb.mind(&["forget", "skill:review", "--json"]);
    assert!(forget.success, "{}", forget.stderr);
    assert!(parse_json(&forget.stdout).is_object(), "{}", forget.stdout);

    let unmeld = sb.mind(&["unmeld", "agents", "--json", "--yes"]);
    assert!(unmeld.success, "{}", unmeld.stderr);
    assert!(parse_json(&unmeld.stdout).is_object(), "{}", unmeld.stdout);
}

#[test]
fn json_sync_upgrade_emits_one_document_for_the_invoked_verb() {
    // spec: CLI-153 CLI-217
    // `sync --upgrade --json` performs two logical actions (sync, then the
    // upgrade pass) and USED TO emit one JSON object per action -- a stream that
    // this test previously pinned, asserting that a single-value parse must
    // FAIL. CLI-217 says the opposite and is the newer, stronger statement: two
    // concatenated objects break every ordinary consumer, and no spec statement
    // ever required the second one (CLI-53 describes the pass, not its output).
    //
    // A seventh instance of the same class as this round's fixes, and one no
    // previous pass looked at, because it was hiding behind a passing test that
    // asserted the defect. The upgrade pass no longer prints: `upgrade_pass`
    // returns its result, the real `upgrade` verb prints it, and `sync` folds
    // what the pass applied into its own `installed`.
    let sb = melded();
    assert!(sb.mind(&["learn", "skill:review"]).success);
    // Move the source ahead so the pass has something real to apply; otherwise
    // it is up-to-date and the fold is vacuous.
    sb.write_and_commit(
        "skills/review/SKILL.md",
        "---\nname: review\ndescription: Review code (v2)\n---\n# review v2\n",
    );
    // spec: LIFE-15 -- B1: `--json` is non-interactive, so applying the
    // `--upgrade` pass without `--yes` must refuse (mirroring `mind upgrade
    // --json`) rather than silently apply; `--yes` is required here.
    let r = sb.mind(&["sync", "--upgrade", "--json", "--yes"]);
    assert!(
        r.success,
        "sync --upgrade --json --yes failed: {}",
        r.stderr
    );

    let doc: serde_json::Value = serde_json::from_str(r.stdout.trim()).unwrap_or_else(|e| {
        panic!(
            "sync --upgrade --json must leave stdout as exactly one JSON \
             document ({e}): {:?}",
            r.stdout
        )
    });
    assert_eq!(
        doc["action"], "sync",
        "the one document answers the invoked verb: {doc:#}"
    );
    // The pass's outcome is not dropped: what it applied appears in sync's
    // `installed`, so a caller can still see that (and what) was upgraded.
    assert!(
        doc["installed"]
            .as_array()
            .is_some_and(|a| a.iter().any(|k| k == "skill:review")),
        "the --upgrade pass's applied items must be folded into sync's object: {doc:#}"
    );
}

#[test]
fn json_upgrade_verb_still_emits_its_own_object() {
    // The guard on the refactor above: `upgrade_pass` stopped printing, so the
    // real `upgrade` verb must print the result it now returns. Every outcome
    // token comes from the same place, so the up-to-date branch (the one a
    // caller polls) is checked alongside the applied branch.
    // spec: CLI-153
    let sb = melded();
    assert!(sb.mind(&["learn", "skill:review"]).success);

    let clean = sb.mind(&["upgrade", "--json", "--yes"]);
    assert!(clean.success, "upgrade --json: {}", clean.stderr);
    let doc: serde_json::Value = serde_json::from_str(clean.stdout.trim()).unwrap_or_else(|e| {
        panic!(
            "upgrade --json must emit one object ({e}): {:?}",
            clean.stdout
        )
    });
    assert_eq!(doc["action"], "upgrade", "{doc:#}");
    assert_eq!(doc["outcome"], "up-to-date", "{doc:#}");

    sb.write_and_commit(
        "skills/review/SKILL.md",
        "---\nname: review\ndescription: Review code (v2)\n---\n# review v2\n",
    );
    let applied = sb.mind(&["upgrade", "--json", "--yes"]);
    assert!(applied.success, "upgrade --json: {}", applied.stderr);
    let doc: serde_json::Value = serde_json::from_str(applied.stdout.trim()).unwrap_or_else(|e| {
        panic!(
            "upgrade --json must emit one object ({e}): {:?}",
            applied.stdout
        )
    });
    assert_eq!(doc["outcome"], "upgraded", "{doc:#}");
    assert!(
        doc["installed"]
            .as_array()
            .is_some_and(|a| a.iter().any(|k| k == "skill:review")),
        "the upgraded item must be listed: {doc:#}"
    );
}
