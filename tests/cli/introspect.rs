//! `introspect` (spec/cli.md).

use super::*;

#[test]
fn introspect_is_clean_after_learn() {
    // spec: CLI-90
    let sb = melded();
    let learn = sb.mind(&["learn", "review"]);
    assert!(learn.success, "learn failed: {}", learn.stderr);
    assert!(
        sb.claude_home.join("skills/review/SKILL.md").is_file(),
        "learn must install the skill before introspect runs"
    );
    let r = sb.mind(&["introspect"]);
    assert!(r.success, "introspect failed: {}", r.stderr);
    assert!(
        r.stdout
            .contains("all good: 1 source(s), 1 item(s) installed"),
        "{}",
        r.stdout
    );
}

#[test]
fn introspect_recognizes_a_linked_git_worktree() {
    // spec: CLI-90 CLI-92
    let sb = Sandbox::new();
    let worktree = sb.base.join("linked-worktree");
    let path = worktree.to_str().unwrap();
    git(&sb.source, &["worktree", "add", "--detach", path]);
    assert!(worktree.join(".git").is_file());
    let meld = sb.mind(&["meld", path, "--yes"]);
    assert!(meld.success, "{} {}", meld.stdout, meld.stderr);

    let clean = sb.mind(&["introspect", "--json"]);
    assert!(clean.success, "{}", clean.stderr);
    let report: serde_json::Value = serde_json::from_str(&clean.stdout).unwrap();
    assert_eq!(report["issues"], serde_json::json!([]), "{}", clean.stdout);

    write(&worktree.join(".git"), "gitdir: missing\n");
    let broken = sb.mind(&["introspect", "--json"]);
    assert!(broken.success, "{}", broken.stderr);
    let report: serde_json::Value = serde_json::from_str(&broken.stdout).unwrap();
    assert!(
        report["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|issue| issue["kind"] == "no-clone"),
        "{}",
        broken.stdout
    );
}

#[test]
fn introspect_fix_relinks_missing_symlink() {
    // spec: CLI-91
    let sb = melded();
    assert!(sb.mind(&["learn", "review"]).success);
    let link = sb.claude_home.join("skills/review");
    std::fs::remove_file(&link).unwrap();

    let r = sb.mind(&["introspect", "--fix"]);
    assert!(r.success, "{}", r.stderr);
    assert!(r.stdout.contains("relinked"), "{}", r.stdout);

    // The link is back and introspect is now clean.
    assert!(std::fs::symlink_metadata(&link).is_ok());
    assert!(sb.mind(&["introspect"]).stdout.contains("all good"));
}

#[test]
fn a_missing_store_copy_is_reported_and_upgrade_restores_it() {
    // spec: CLI-271, CLI-75, CLI-91 -- the link still exists (dangling), so no
    // link check sees it.
    let sb = melded();
    assert!(sb.mind(&["learn", "review"]).success);
    let store = sb.mind_home.join("store/skill/review");
    let link = sb.claude_home.join("skills/review");
    std::fs::remove_dir_all(&store).unwrap();
    assert!(std::fs::symlink_metadata(&link).is_ok());

    for args in [&["introspect"][..], &["introspect", "--fix"]] {
        let r = sb.mind(args);
        assert!(r.stdout.contains("its store copy is gone"), "{}", r.stdout);
        assert!(
            r.stdout.contains("run `mind upgrade 'skill:review'`"),
            "{}",
            r.stdout
        );
    }
    let r = sb.mind(&["introspect", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&r.stdout).unwrap();
    assert_eq!(v["issues"][0]["kind"], "missing-store", "{}", r.stdout);
    assert_eq!(v["issues"][0]["target"], "skill:review", "{}", r.stdout);
    assert_eq!(v["issues"].as_array().unwrap().len(), 1, "{}", r.stdout);

    // The listings mark it, and `learn` names the command that restores it.
    for args in [
        &["recall"][..],
        &["recall", "review"],
        &["probe", "--no-tui"],
        &["meld", &sb.source_spec(), "--register-only"],
    ] {
        let r = sb.mind(args);
        assert!(r.success, "{args:?}: {}", r.stderr);
        assert!(
            r.stdout.contains("outdated") || r.stdout.contains("out of date"),
            "{args:?}: {}",
            r.stdout
        );
    }
    let r = sb.mind(&["learn", "review"]);
    assert!(r.success, "{}", r.stderr);
    assert!(
        r.stderr.contains("run `mind upgrade 'skill:review'`"),
        "{}",
        r.stderr
    );

    let r = sb.mind(&["upgrade", "--no-sync", "--yes"]);
    assert!(r.success, "{}", r.stderr);
    assert!(r.stdout.contains("1 item to restore:"), "{}", r.stdout);
    assert!(link.join("SKILL.md").is_file(), "restored through the link");
    assert!(sb.mind(&["introspect"]).stdout.contains("all good"));
    let r = sb.mind(&["learn", "review"]);
    assert!(!r.stderr.contains("store copy"), "{}", r.stderr);
}

#[test]
fn a_missing_store_copy_of_a_dropped_item_is_left_to_forget() {
    // spec: CLI-271 -- `upgrade` has nothing to reinstall it from.
    let sb = melded();
    assert!(sb.mind(&["learn", "review"]).success);
    std::fs::remove_dir_all(sb.mind_home.join("store/skill/review")).unwrap();
    std::fs::remove_dir_all(sb.source.join("skills/review")).unwrap();

    let r = sb.mind(&["introspect"]);
    assert!(
        r.stdout.contains("run `mind forget 'skill:review'`"),
        "{}",
        r.stdout
    );
    let r = sb.mind(&["forget", "skill:review", "--yes"]);
    assert!(r.success, "{}", r.stderr);
    assert!(std::fs::symlink_metadata(sb.claude_home.join("skills/review")).is_err());
}

#[test]
fn introspect_json_emits_report() {
    // spec: CLI-92, CLI-189
    let sb = melded();
    assert!(sb.mind(&["learn", "review"]).success);

    // Clean: schema=1, empty issues array, integer counts for sources and items.
    let clean = sb.mind(&["introspect", "--json"]).stdout;
    assert!(clean.trim_start().starts_with('{'), "{clean}");
    let v: serde_json::Value = serde_json::from_str(&clean).expect("valid JSON");
    assert_eq!(v["schema"], 1, "schema field must be 1: {clean}");
    assert!(v["issues"].is_array(), "issues must be an array: {clean}");
    assert!(
        v["sources"].is_number(),
        "sources must be an integer count: {clean}"
    );
    assert!(
        v["items"].is_number(),
        "items must be an integer count: {clean}"
    );

    // A broken link surfaces as a missing-link issue with its stable kind tag.
    std::fs::remove_file(sb.claude_home.join("skills/review")).unwrap();
    let broken = sb.mind(&["introspect", "--json"]);
    assert_eq!(
        broken.code,
        Some(0),
        "issues are a result: {}",
        broken.stderr
    );
    let broken = broken.stdout;
    let bv: serde_json::Value = serde_json::from_str(&broken).expect("valid JSON");
    assert_eq!(
        bv["schema"], 1,
        "schema present on error report too: {broken}"
    );
    assert!(broken.contains("\"missing-link\""), "{broken}");
}

#[test]
fn introspect_survives_a_source_scan_failure_and_still_reports_the_healthy_source() {
    // spec: CLI-210 -- a source `introspect` cannot scan (here: its clone/
    // working tree vanished) must not abort the whole run: the run completes,
    // reports a `source-scan-failed` issue naming the broken source, AND still
    // computes findings for the healthy source from the partial catalog (a
    // `drifted` finding, CLI-90, which requires the healthy source's items to
    // have actually been scanned).
    let sb = melded();
    assert!(sb.mind(&["learn", "review"]).success);

    // A second local source, melded then broken by deleting its working tree
    // (it is an unpinned local source, so `clone_dir` IS the working tree).
    let broken = Sandbox::bare("broken-src");
    broken.write_and_commit(
        "skills/x/SKILL.md",
        "---\nname: x\ndescription: x skill\n---\n# x\n",
    );
    assert!(
        sb.mind(&["meld", &broken.source_spec(), "--register-only"])
            .success
    );
    std::fs::remove_dir_all(&broken.source).unwrap();

    // Drift the healthy source so a `drifted` finding is expected too.
    sb.edit_source();

    let r = sb.mind(&["introspect", "--json"]);
    let v: serde_json::Value =
        serde_json::from_str(&r.stdout).expect("introspect must still emit valid JSON");
    let issues = v["issues"].as_array().expect("issues must be an array");

    let scan_failed = issues
        .iter()
        .find(|i| i["kind"] == "source-scan-failed")
        .unwrap_or_else(|| panic!("must report source-scan-failed: {}", r.stdout));
    assert!(
        scan_failed["target"]
            .as_str()
            .unwrap()
            .contains("broken-src"),
        "source-scan-failed must name the broken source: {}",
        r.stdout
    );

    assert!(
        issues
            .iter()
            .any(|i| i["kind"] == "drifted" && i["target"] == "skill:review"),
        "the healthy source's drift must still be reported: {}",
        r.stdout
    );
}

/// The finding for an installed item that no melded source offers says which
/// case it is, and names the command that clears it.
#[test]
fn an_item_without_an_upstream_is_told_apart_by_cause() {
    // spec: CLI-277
    let kinds = |sb: &Sandbox| -> Vec<(String, String)> {
        let r = sb.mind(&["introspect", "--json"]);
        parse_json(&r.stdout)["issues"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| {
                (
                    i["kind"].as_str().unwrap().to_string(),
                    i["message"].as_str().unwrap().to_string(),
                )
            })
            .collect()
    };

    // Its source dropped it.
    let sb = melded();
    assert!(sb.mind(&["learn", "review"]).success);
    let skill = sb.source.join("skills/review");
    let aside = sb.base.join("review-aside");
    std::fs::rename(&skill, &aside).unwrap();
    let found = kinds(&sb);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].0, "removed-upstream");
    assert!(found[0].1.contains("run `mind prune`"), "{found:?}");
    std::fs::rename(&aside, &skill).unwrap();

    // Its source cannot be scanned: nothing says the item was dropped.
    let moved = sb.base.join("source-aside");
    std::fs::rename(&sb.source, &moved).unwrap();
    let found = kinds(&sb);
    assert!(
        found.iter().any(|(k, _)| k == "source-scan-failed"),
        "{found:?}"
    );
    assert!(
        !found.iter().any(|(k, _)| k == "removed-upstream"),
        "{found:?}"
    );
    std::fs::rename(&moved, &sb.source).unwrap();

    // Its source is not melded.
    assert!(
        sb.mind(&["unmeld", "agents", "--keep-items", "--yes"])
            .success
    );
    let found = kinds(&sb);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].0, "source-not-melded");
    assert!(
        found[0].1.contains("is not melded") && found[0].1.contains("run `mind prune`"),
        "{found:?}"
    );
    assert!(sb.mind(&["prune", "--yes"]).success);
    assert!(kinds(&sb).is_empty());
}

#[test]
fn fix_carries_on_past_a_link_it_cannot_make() {
    // spec: CLI-300 -- `agents` in the lobe is a file, so the agent's link cannot
    // be made there; the skill's is.
    let sb = melded();
    assert!(sb.mind(&["learn", "review"]).success);
    assert!(sb.mind(&["learn", "dev"]).success);
    std::fs::remove_dir_all(sb.claude_home.join("agents")).unwrap();
    write(&sb.claude_home.join("agents"), "mine\n");
    let skill = sb.claude_home.join("skills/review");
    std::fs::remove_file(&skill).unwrap();

    let r = sb.mind(&["introspect", "--fix", "--json"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    let doc = parse_json(&r.stdout);
    assert_eq!(
        doc["repaired"],
        serde_json::json!(["skill:review: relinked 1 missing symlink(s)"]),
        "{doc}"
    );
    let issues = doc["issues"].as_array().unwrap();
    assert_eq!(issues.len(), 1, "{doc}");
    assert_eq!(issues[0]["kind"], "missing-link", "{doc}");
    assert_eq!(issues[0]["target"], "agent:dev", "{doc}");
    let message = issues[0]["message"].as_str().unwrap();
    assert!(message.contains(" ("), "the reason is given: {message}");
    assert!(std::fs::symlink_metadata(&skill).is_ok());
    assert_eq!(
        std::fs::read_to_string(sb.claude_home.join("agents")).unwrap(),
        "mine\n"
    );

    // Nothing repaired: no `repaired` key.
    let doc = parse_json(&sb.mind(&["introspect", "--json"]).stdout);
    assert!(doc.get("repaired").is_none(), "{doc}");
}

#[cfg(unix)]
#[test]
fn an_item_whose_source_files_cannot_be_read_is_an_issue() {
    // spec: CLI-301
    use std::os::unix::fs::PermissionsExt;
    let sb = melded();
    let extra = sb.source.join("skills/review/extra.md");
    write(&extra, "extra\n");
    assert!(sb.mind(&["learn", "review"]).success);
    std::fs::set_permissions(&extra, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::read(&extra).is_ok() {
        return; // root reads it anyway
    }

    let doc = parse_json(&sb.mind(&["introspect", "--json"]).stdout);
    std::fs::set_permissions(&extra, std::fs::Permissions::from_mode(0o644)).unwrap();
    let issues = doc["issues"].as_array().unwrap();
    assert_eq!(issues.len(), 1, "{doc}");
    assert_eq!(issues[0]["kind"], "unreadable-upstream", "{doc}");
    assert_eq!(issues[0]["target"], "skill:review", "{doc}");
    assert!(
        issues[0]["message"].as_str().unwrap().contains("extra.md"),
        "{doc}"
    );
}
