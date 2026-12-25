use super::*;

// HARN-12: `--snapshot` on `link-project` writes frozen real-file copies to
// `<proj>/.devin/...`, registers NO config entry, and a subsequent `forget`
// leaves the frozen copy intact.
#[test]
fn snapshot_writes_real_files_no_lobe_registered() {
    // spec: HARN-12
    let sb = Sandbox::new();
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    assert!(sb.mind(&["learn", "review"]).success, "learn skill");

    let proj = sb.base.join("snapproj");
    std::fs::create_dir_all(&proj).unwrap();
    let proj_str = proj.to_string_lossy().into_owned();

    // Snapshot: write real files, no managed lobe entry.
    let r = sb.mind(&["link-project", &proj_str, "--snapshot"]);
    assert!(r.success, "link-project --snapshot failed: {}", r.stderr);
    assert!(
        r.stdout.contains("frozen"),
        "snapshot must report frozen files: {}",
        r.stdout
    );

    // The skill dir must exist as a REAL directory (not a symlink).
    let skill_dir = proj.join(".devin/skills/review");
    let md = std::fs::metadata(&skill_dir);
    assert!(
        md.is_ok(),
        "skill dir must exist after snapshot: {}",
        r.stdout
    );
    // On Linux, `metadata` follows symlinks; a symlink to a dir has `is_dir()` too.
    // Use `symlink_metadata` to distinguish real dirs from symlinks.
    let sym_md = std::fs::symlink_metadata(&skill_dir).unwrap();
    assert!(
        !sym_md.file_type().is_symlink(),
        "snapshot must write a real dir, not a symlink"
    );

    // Config must NOT have a devin lobe entry (no managed registration).
    let listed = sb.mind(&["config", "lobes", "list", "--json"]);
    let v = parse_json(&listed.stdout);
    let ws_path = proj.join(".devin").to_string_lossy().into_owned();
    assert!(
        !v["lobes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["path"].as_str() == Some(ws_path.as_str())),
        "snapshot must NOT register a managed lobe: {}",
        listed.stdout
    );

    // `forget review` must succeed and the frozen copy must REMAIN (unmanaged).
    let forget = sb.mind(&["forget", "review", "--yes"]);
    assert!(forget.success, "forget failed: {}", forget.stderr);
    assert!(
        skill_dir.exists(),
        "snapshot copy must survive forget (it is not a managed link)"
    );
}

// HARN-12: `config lobes remove <path> --snapshot` converts managed symlinks in
// the lobe to frozen real-file copies and drops the config entry.
#[test]
fn lobe_remove_snapshot_converts_symlinks_to_real_files() {
    // spec: HARN-12
    let sb = Sandbox::new();
    let proj = sb.base.join("rmsnap");
    std::fs::create_dir_all(&proj).unwrap();
    let proj_str = proj.to_string_lossy().into_owned();

    // Register the lobe, meld+learn so there are symlinks inside it.
    assert!(sb.mind(&["link-project", &proj_str]).success);
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    // learn with --yes so backfill fires for the new lobe.
    assert!(
        sb.mind(&["learn", "review", "--yes"]).success,
        "learn skill"
    );

    let ws_path = proj.join(".devin").to_string_lossy().into_owned();
    let skill_link = proj.join(".devin/skills/review");

    // Symlink must be present before removal.
    assert!(
        std::fs::symlink_metadata(&skill_link).is_ok(),
        "skill symlink must exist in the devin lobe before remove"
    );
    let pre_sym_md = std::fs::symlink_metadata(&skill_link).unwrap();
    assert!(
        pre_sym_md.file_type().is_symlink(),
        "pre-remove: the skill entry must be a symlink"
    );

    // Remove with --snapshot: converts and drops.
    let r = sb.mind(&["config", "lobes", "remove", &ws_path, "--snapshot"]);
    assert!(r.success, "lobe remove --snapshot failed: {}", r.stderr);
    assert!(
        r.stdout.contains("frozen"),
        "remove --snapshot must report frozen links: {}",
        r.stdout
    );

    // The entry is gone from config.
    let listed = sb.mind(&["config", "lobes", "list", "--json"]);
    let v = parse_json(&listed.stdout);
    assert!(
        !v["lobes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["path"].as_str() == Some(ws_path.as_str())),
        "devin lobe must be gone from config after remove --snapshot: {}",
        listed.stdout
    );

    // The skill dir is now a real directory, not a symlink.
    assert!(
        skill_link.exists(),
        "skill dir must still exist after remove --snapshot"
    );
    let post_sym_md = std::fs::symlink_metadata(&skill_link).unwrap();
    assert!(
        !post_sym_md.file_type().is_symlink(),
        "remove --snapshot must convert the symlink to a real file/dir"
    );
}

// HARN-34: a snapshot into a lobe `mind` already links into is refused, forced
// or not, with the command that replaces the links. That command also works on
// a lobe that is no longer configured.
#[test]
fn a_snapshot_into_a_linked_lobe_names_the_command_that_replaces_the_links() {
    // spec: HARN-34
    let sb = Sandbox::new();
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    assert!(sb.mind(&["learn", "review"]).success, "learn skill");
    let proj = sb.base.join("linked proj");
    std::fs::create_dir_all(&proj).unwrap();
    let proj_str = proj.to_string_lossy().into_owned();
    assert!(sb.mind(&["link-project", &proj_str]).success);
    let lobe = proj.join(".devin").to_string_lossy().into_owned();
    let link = proj.join(".devin/skills/review");
    let is_link = |p: &Path| p.symlink_metadata().unwrap().file_type().is_symlink();

    for configured in [true, false] {
        if !configured {
            assert!(sb.mind(&["config", "lobes", "remove", &lobe]).success);
        }
        for args in [
            &["link-project", &proj_str, "--snapshot"][..],
            &["link-project", &proj_str, "--snapshot", "--force"],
            &["config", "lobes", "add", &lobe, "--snapshot"],
        ] {
            let r = sb.mind(args);
            assert!(!r.success, "{args:?}: {}", r.stdout);
            assert!(
                r.stderr
                    .contains(&format!("`mind config lobes remove '{lobe}' --snapshot`")),
                "{args:?}: {}",
                r.stderr
            );
            assert!(is_link(&link), "{args:?} must change nothing");
        }
    }

    let r = sb.mind(&["config", "lobes", "remove", &lobe, "--snapshot"]);
    assert!(r.success, "{}", r.stderr);
    assert!(!is_link(&link) && link.join("SKILL.md").is_file());
    let r = sb.mind(&["config", "lobes", "remove", &lobe, "--snapshot"]);
    assert!(!r.success, "no links left there: {}", r.stdout);
}

// HARN-13: `introspect` reports a `vanished-lobe` finding when a configured lobe's
// parent dir no longer exists, but does NOT auto-fix it.
#[test]
fn introspect_reports_vanished_lobe() {
    // spec: HARN-13
    let sb = Sandbox::new();
    let proj = sb.base.join("vanished-proj");
    std::fs::create_dir_all(&proj).unwrap();
    let proj_str = proj.to_string_lossy().into_owned();

    // Register a lobe and install items so there are manifest links inside it.
    assert!(sb.mind(&["link-project", &proj_str]).success);
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    assert!(
        sb.mind(&["learn", "review", "--yes"]).success,
        "learn skill"
    );

    let ws_path = proj.join(".devin").to_string_lossy().into_owned();
    let skill_link = proj.join(".devin/skills/review");
    assert!(
        std::fs::symlink_metadata(&skill_link).is_ok(),
        "skill link must exist before vanishing the dir"
    );

    // Vanish the project directory.
    std::fs::remove_dir_all(&proj).unwrap();

    // `introspect` (no --fix) must report the vanished-lobe finding without error.
    let r = sb.mind(&["introspect", "--json"]);
    assert!(
        r.success,
        "introspect must succeed even with a vanished lobe: {}",
        r.stderr
    );
    let v = parse_json(&r.stdout);
    let issues = v["issues"].as_array().expect("issues array");
    assert!(
        issues
            .iter()
            .any(|i| i["kind"].as_str() == Some("vanished-lobe")),
        "introspect must report vanished-lobe finding: {}",
        r.stdout
    );
    // The links went with it: they are not findings of their own.
    assert_eq!(issues.len(), 1, "{}", r.stdout);
    let vanished = issues
        .iter()
        .find(|i| i["kind"].as_str() == Some("vanished-lobe"))
        .unwrap();
    assert_eq!(
        vanished["target"].as_str(),
        Some(ws_path.as_str()),
        "vanished-lobe target must be the devin lobe path"
    );

    // Config must still have the vanished lobe (no --fix, no pruning).
    let listed = sb.mind(&["config", "lobes", "list", "--json"]);
    let lv = parse_json(&listed.stdout);
    assert!(
        lv["lobes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["path"].as_str() == Some(ws_path.as_str())),
        "config must retain the vanished lobe entry until --fix: {}",
        listed.stdout
    );
}

// HARN-13: `introspect --fix` prunes a vanished lobe from config and strips its
// links from the manifest.
#[test]
fn introspect_fix_prunes_vanished_lobe() {
    // spec: HARN-13
    let sb = Sandbox::new();
    let proj = sb.base.join("vanished-fix");
    std::fs::create_dir_all(&proj).unwrap();
    let proj_str = proj.to_string_lossy().into_owned();

    assert!(sb.mind(&["link-project", &proj_str]).success);
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    assert!(
        sb.mind(&["learn", "review", "--yes"]).success,
        "learn skill"
    );

    let ws_path = proj.join(".devin").to_string_lossy().into_owned();

    // Confirm the manifest has a link under the devin lobe before vanishing.
    let manifest: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(sb.mind_home.join("manifest.json")).unwrap())
            .unwrap();
    assert!(
        manifest["items"]["skill:review"]["links"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l.as_str().map(|s| s.starts_with(&ws_path)).unwrap_or(false)),
        "manifest must record a link inside the devin lobe before fix"
    );

    // Vanish the project directory.
    std::fs::remove_dir_all(&proj).unwrap();

    // `introspect --fix` must prune the config entry and strip the manifest links.
    let r = sb.mind(&["introspect", "--fix", "--json"]);
    assert!(r.success, "introspect --fix must succeed: {}", r.stderr);

    // Config must no longer contain the vanished lobe.
    let listed = sb.mind(&["config", "lobes", "list", "--json"]);
    let lv = parse_json(&listed.stdout);
    assert!(
        !lv["lobes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["path"].as_str() == Some(ws_path.as_str())),
        "config must NOT contain the vanished lobe after --fix: {}",
        listed.stdout
    );

    // Manifest must no longer have links under the vanished lobe path.
    let manifest_after: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(sb.mind_home.join("manifest.json")).unwrap())
            .unwrap();
    let links_after = manifest_after["items"]["skill:review"]["links"]
        .as_array()
        .unwrap();
    assert!(
        !links_after
            .iter()
            .any(|l| l.as_str().map(|s| s.starts_with(&ws_path)).unwrap_or(false)),
        "manifest must not retain links under the vanished lobe after --fix: {manifest_after:#?}"
    );
}

// HARN-18: a single `introspect --fix` run that prunes a vanished lobe must not
// ALSO report that same lobe as an outstanding issue: the exit summary counts
// only what remains after the fix pass.
#[test]
fn harn18_fixed_vanished_lobe_is_not_also_an_outstanding_issue() {
    // spec: HARN-18
    let sb = Sandbox::new();
    let proj = sb.base.join("vanished-harn18");
    std::fs::create_dir_all(&proj).unwrap();
    let proj_str = proj.to_string_lossy().into_owned();

    assert!(sb.mind(&["link-project", &proj_str]).success);
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    assert!(
        sb.mind(&["learn", "review", "--yes"]).success,
        "learn skill"
    );

    // Vanish the project directory so its `.devin` lobe becomes unreachable.
    std::fs::remove_dir_all(&proj).unwrap();

    // The JSON `issues` array from THIS SAME run must be empty: the pruned
    // vanished-lobe finding must not survive into the reported issue list.
    let json_run = sb.mind(&["introspect", "--fix", "--json"]);
    assert!(
        json_run.success,
        "introspect --fix failed: {}",
        json_run.stderr
    );
    let v = parse_json(&json_run.stdout);
    let issues = v["issues"].as_array().expect("issues array");
    assert!(
        issues.is_empty(),
        "HARN-18: a vanished lobe pruned in this run must not remain as an \
         outstanding issue: {}",
        json_run.stdout
    );

    // Re-verify with a fresh, equivalent scenario in PLAIN-TEXT mode: the human
    // summary must say "all good" (repaired, not outstanding), never
    // "issue(s) found" for the lobe this same run just pruned.
    let sb2 = Sandbox::new();
    let proj2 = sb2.base.join("vanished-harn18-text");
    std::fs::create_dir_all(&proj2).unwrap();
    let proj2_str = proj2.to_string_lossy().into_owned();
    assert!(sb2.mind(&["link-project", &proj2_str]).success);
    assert!(
        sb2.mind(&["meld", &sb2.source_spec(), "--register-only"])
            .success
    );
    assert!(
        sb2.mind(&["learn", "review", "--yes"]).success,
        "learn skill"
    );
    std::fs::remove_dir_all(&proj2).unwrap();

    let text_run = sb2.mind(&["introspect", "--fix"]);
    assert!(text_run.success, "{}", text_run.stderr);
    assert!(
        text_run
            .stdout
            .contains("pruned vanished lobe(s) from config"),
        "the repair must still be reported: {}",
        text_run.stdout
    );
    assert!(
        !text_run.stdout.contains("issue(s) found"),
        "HARN-18: a fully-repaired run must not report an outstanding issue \
         count: {}",
        text_run.stdout
    );
}
