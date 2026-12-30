use super::*;

// HARN-16: when a configured lobe is unreachable (its parent directory does
// not exist) at install time, the per-item fan-out skips it and prints a
// ONE-TIME note naming both remedies -- once per process, not once per
// installed item.
#[test]
fn harn16_unreachable_lobe_prints_note_once_per_process() {
    // spec: HARN-16
    let sb = Sandbox::new();
    let vanished_project = sb.base.join("vanished-project");
    // Deliberately do NOT create vanished_project: its `.devin` lobe is
    // unreachable from the moment it is configured.
    let unreachable_lobe = vanished_project.join(".devin");
    sb.write_config(&format!(
        "lobes = [\"{}\", \"{}\"]\n",
        sb.claude_home.display(),
        unreachable_lobe.display()
    ));

    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    // Install both items in one invocation (a glob) so a multi-item install
    // exercises the per-PROCESS dedup, not merely a per-item skip.
    let learn = sb.mind(&["learn", "*"]);
    assert!(learn.success, "learn failed: {}", learn.stderr);

    let occurrences = learn.stdout.matches("is unreachable").count();
    assert_eq!(
        occurrences, 1,
        "HARN-16: the unreachable-lobe note must print exactly once per \
         process, not once per skipped item: {}",
        learn.stdout
    );
    assert!(
        learn.stdout.contains("config lobes remove"),
        "the note must name the config-remove remedy: {}",
        learn.stdout
    );
}

// HARN-16: `config lobes remove` drops no lobe that the environment or the
// managed policy names, so the note does not suggest it.
#[test]
fn harn16_unreachable_lobe_the_config_does_not_decide_has_one_remedy() {
    // spec: HARN-16 POL-40 POL-41
    for (lock, in_config) in [
        (None, false),
        (None, true),
        (Some(true), false),
        (Some(true), true),
        (Some(false), true),
    ] {
        let sb = Sandbox::new();
        let gone = sb.base.join("gone").join(".devin").display().to_string();
        if in_config {
            sb.write_config(&format!("lobes = [\"{gone}\"]\n"));
        }
        let policy = sb.base.join("policy.toml");
        let policy = policy.display().to_string();
        let env = if let Some(lock) = lock {
            std::fs::write(
                &policy,
                format!("[lobes]\nlock = {lock}\ntargets = [\"{gone}\"]\n"),
            )
            .unwrap();
            ("MIND_POLICY_FILE", policy.as_str())
        } else {
            ("MIND_AGENT_HOMES", gone.as_str())
        };
        let r = sb.mind_env(&["meld", &sb.source_spec(), "--yes"], &[env]);
        assert!(r.success, "{} {}", r.stdout, r.stderr);
        assert!(
            r.stdout.contains(&format!("lobe '{gone}' is unreachable"))
                && r.stdout.contains("create the missing directory\n")
                && !r.stdout.contains("config lobes remove"),
            "{env:?}: {}",
            r.stdout
        );
    }
}

// HARN-16 / CLI-225: the unreachable-lobe note's `mind config lobes remove
// <path>` remedy embeds a path taken straight from user config
// (`~/.mind/config.toml`), not restricted against shell metacharacters, so it
// must be shell-quoted before printing.
#[test]
fn harn16_unreachable_lobe_note_shell_quotes_a_metachar_path() {
    // spec: HARN-16, CLI-225
    let sb = Sandbox::new();
    // A directory name carrying a `'`/`;`/`$(...)` -- all valid on a Linux
    // filesystem in a single path component -- whose parent is never created,
    // so the lobe is unreachable from the moment it is configured.
    let vanished_project = sb.base.join("it's a $(vanished); project");
    let unreachable_lobe = vanished_project.join(".devin");
    sb.write_config(&format!(
        "lobes = [\"{}\", \"{}\"]\n",
        sb.claude_home.display(),
        unreachable_lobe.display()
    ));

    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    let learn = sb.mind(&["learn", "*"]);
    assert!(learn.success, "learn failed: {}", learn.stderr);

    let path_str = unreachable_lobe.to_string_lossy().into_owned();
    let quoted = shell_quote(&path_str);
    assert!(
        learn
            .stdout
            .contains(&format!("mind config lobes remove {quoted}")),
        "the remedy must shell-quote the unreachable lobe's path: {}",
        learn.stdout
    );
    assert!(
        !learn
            .stdout
            .contains(&format!("mind config lobes remove {path_str}")),
        "the raw path must never be spliced in unquoted: {}",
        learn.stdout
    );
}

// HARN-16: a control byte in the unreachable lobe's path is shown as a visible
// escape in the note, never written to the terminal raw.
#[test]
fn harn16_unreachable_lobe_note_escapes_control_bytes() {
    // spec: HARN-16
    let sb = Sandbox::new();
    let unreachable_lobe = sb.base.join("gone\u{1b}[2Jproject").join(".devin");
    sb.write_config(&format!(
        "lobes = [\"{}\", \"{}\"]\n",
        sb.claude_home.display(),
        unreachable_lobe
            .display()
            .to_string()
            .replace('\u{1b}', "\\u001b")
    ));

    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    let learn = sb.mind(&["learn", "*"]);
    assert!(learn.success, "learn failed: {}", learn.stderr);
    assert!(learn.stdout.contains("is unreachable"), "{}", learn.stdout);
    assert!(!learn.stdout.contains('\u{1b}'), "{:?}", learn.stdout);
    assert!(
        learn.stdout.contains("gone\\u{1b}[2Jproject"),
        "{}",
        learn.stdout
    );
}

// HARN-17: `link-project` in a fresh project backfills already-installed items
// immediately (no introspect --fix note), matching `config lobes add`.
#[test]
fn harn17_link_project_backfills_existing_items_immediately() {
    // spec: HARN-17
    let sb = Sandbox::new();
    sb.write_config(&format!("lobes = [\"{}\"]\n", sb.claude_home.display()));
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    assert!(sb.mind(&["learn", "review"]).success, "learn skill");

    let proj = sb.base.join("freshproj");
    std::fs::create_dir_all(&proj).unwrap();
    let proj_str = proj.to_string_lossy().into_owned();

    let r = sb.mind(&["link-project", &proj_str]);
    assert!(r.success, "link-project failed: {}", r.stderr);

    assert!(
        !r.stdout.contains("mind introspect --fix"),
        "HARN-17: link-project's backfill is unconditional; no introspect \
         note must be printed: {}",
        r.stdout
    );
    assert!(
        std::fs::symlink_metadata(proj.join(".devin/skills/review")).is_ok(),
        "HARN-17: the already-installed skill must be linked immediately by \
         link-project: {}",
        r.stdout
    );
}

// HARN-17: a pre-existing foreign file at a backfill target is reported (the
// `LinkOccupied` failure, naming the `--force` remedy) rather than clobbered.
#[test]
fn harn17_backfill_reports_foreign_target_without_clobbering() {
    // spec: HARN-17
    let sb = Sandbox::new();
    sb.write_config(&format!("lobes = [\"{}\"]\n", sb.claude_home.display()));
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    assert!(sb.mind(&["learn", "review"]).success, "learn skill");

    let new_lobe = sb.base.join("foreign-lobe");
    let skills_dir = new_lobe.join("skills");
    std::fs::create_dir_all(&skills_dir).unwrap();
    let foreign_target = skills_dir.join("review");
    let foreign_content = b"not managed by mind";
    std::fs::write(&foreign_target, foreign_content).unwrap();

    let new_lobe_str = new_lobe.to_string_lossy().into_owned();
    let added = sb.mind(&["config", "lobes", "add", &new_lobe_str]);
    assert!(added.success, "lobe add failed: {}", added.stderr);

    // The foreign file must be reported, naming --force, and NOT clobbered.
    assert!(
        added.stdout.contains("--force"),
        "a blocked backfill target must name the --force remedy: {}",
        added.stdout
    );
    let meta = std::fs::symlink_metadata(&foreign_target).unwrap();
    assert!(
        !meta.file_type().is_symlink(),
        "the foreign file must NOT be clobbered into a symlink"
    );
    assert_eq!(
        std::fs::read(&foreign_target).unwrap(),
        foreign_content,
        "the foreign file's content must be untouched"
    );
}

// HARN-8: when a foreign file at the expected link's parent directory blocks link
// creation during `introspect --fix`, the fix emits a `missing-lobe-link` finding
// but still exits 0 and does not abort processing of other items or lobes.
#[test]
fn harn8_introspect_fix_clobber_reports_finding_and_continues() {
    // spec: HARN-8
    let sb = Sandbox::new();
    sb.write_config(&format!("lobes = [\"{}\"]\n", sb.claude_home.display()));
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    assert!(sb.mind(&["learn", "review"]).success, "learn skill");

    // Register a second lobe by editing config directly rather than through
    // `config lobes add`: since HARN-17 that command backfills immediately, it
    // would create `new_lobe/skills/` as a real directory before this test gets
    // a chance to plant the blocking FILE at that same path.
    let new_lobe = sb.base.join("blocked-lobe");
    sb.write_config(&format!(
        "lobes = [\"{}\", \"{}\"]\n",
        sb.claude_home.display(),
        new_lobe.display()
    ));

    // Plant a regular FILE at `new_lobe/skills` so that mkdir_p inside
    // ensure_link fails with ENOTDIR when it tries to create the skills/ dir.
    std::fs::create_dir_all(&new_lobe).unwrap();
    std::fs::write(new_lobe.join("skills"), "blocking file").unwrap();

    // introspect --fix must report the clobber but still exit 0.
    let run = sb.mind(&["introspect", "--fix", "--json"]);
    assert!(
        run.success,
        "introspect --fix must not abort on a clobber conflict: {}",
        run.stderr
    );

    let v = parse_json(&run.stdout);
    let issues = v["issues"].as_array().expect("issues array");
    assert!(
        issues.iter().any(|i| i["kind"] == "missing-lobe-link"),
        "a blocked link must produce a missing-lobe-link finding: {}",
        run.stdout
    );

    // The skill is still NOT linked (creation failed).
    assert!(
        std::fs::symlink_metadata(new_lobe.join("skills/review")).is_err(),
        "the blocked link must remain absent after --fix"
    );

    // The original skill symlink in claude_home must survive the clobber error
    // and remain intact -- only the new blocked lobe is affected. spec: HARN-8
    assert!(
        std::fs::symlink_metadata(sb.claude_home.join("skills/review")).is_ok(),
        "the original claude_home skill symlink must be intact after a blocked lobe error (HARN-8)"
    );
}

// HARN-8: `introspect --fix` must report exactly ONE `missing-lobe-link` finding per
// blocked link -- the error propagated from `link_into_new_lobes`, and no additional
// redundant finding from a second `symlink_metadata` check.
//
#[test]
fn harn8_introspect_fix_reports_exactly_one_finding_per_blocked_link() {
    // spec: HARN-8
    let sb = Sandbox::new();
    sb.write_config(&format!("lobes = [\"{}\"]\n", sb.claude_home.display()));
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    assert!(sb.mind(&["learn", "review"]).success, "learn skill");

    // Register a second lobe directly in config (see the comment in
    // harn8_introspect_fix_clobber_reports_finding_and_continues: `config lobes
    // add` now backfills immediately per HARN-17, which would pre-create the
    // `skills/` directory this test needs to plant a blocking file at).
    let new_lobe = sb.base.join("blocked-lobe-count");
    sb.write_config(&format!(
        "lobes = [\"{}\", \"{}\"]\n",
        sb.claude_home.display(),
        new_lobe.display()
    ));

    // Plant a regular FILE at `new_lobe/skills` so mkdir_p fails with ENOTDIR.
    std::fs::create_dir_all(&new_lobe).unwrap();
    std::fs::write(new_lobe.join("skills"), "blocking file").unwrap();

    let run = sb.mind(&["introspect", "--fix", "--json"]);
    assert!(
        run.success,
        "introspect --fix must not abort: {}",
        run.stderr
    );

    let v = parse_json(&run.stdout);
    let issues = v["issues"].as_array().expect("issues array");
    let count = issues
        .iter()
        .filter(|i| i["kind"] == "missing-lobe-link")
        .count();
    assert_eq!(
        count, 1,
        "exactly one missing-lobe-link finding per blocked link, got {count}: {}",
        run.stdout
    );
}

// HARN-8: a recorded link that is gone from disk is one finding, not one for the
// recorded link and one for the lobe it is missing from.
#[test]
fn harn8_a_deleted_link_is_one_finding() {
    // spec: HARN-8 CLI-90
    let sb = Sandbox::new();
    sb.write_config(&format!("lobes = [\"{}\"]\n", sb.claude_home.display()));
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    assert!(sb.mind(&["learn", "review"]).success, "learn skill");
    let link = sb.claude_home.join("skills/review");
    std::fs::remove_file(&link).unwrap();

    let r = sb.mind(&["introspect", "--json"]);
    let v = parse_json(&r.stdout);
    let issues = v["issues"].as_array().expect("issues array");
    assert_eq!(issues.len(), 1, "{}", r.stdout);
    assert_eq!(issues[0]["kind"], "missing-link", "{}", r.stdout);
    let message = issues[0]["message"].as_str().unwrap();
    assert!(message.contains("run `mind introspect --fix`"), "{message}");

    let fixed = sb.mind(&["introspect", "--fix", "--json"]);
    assert!(fixed.success, "{}", fixed.stderr);
    let v = parse_json(&fixed.stdout);
    assert!(
        v["issues"].as_array().unwrap().is_empty(),
        "{}",
        fixed.stdout
    );
    assert!(std::fs::symlink_metadata(&link).is_ok(), "restored");
}

// HARN-8: `--fix` cannot restore a link whose store copy is gone, so the finding
// does not say to run it.
#[test]
fn harn8_a_deleted_link_without_a_store_copy_does_not_name_fix() {
    // spec: HARN-8 CLI-271
    let sb = Sandbox::new();
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    assert!(sb.mind(&["learn", "review"]).success, "learn skill");
    std::fs::remove_file(sb.claude_home.join("skills/review")).unwrap();
    std::fs::remove_dir_all(sb.mind_home.join("store/skill/review")).unwrap();

    for args in [&["introspect"][..], &["introspect", "--fix"]] {
        let r = sb.mind(args);
        assert!(r.success, "{args:?}: {}", r.stderr);
        assert!(r.stdout.contains("symlink missing at"), "{}", r.stdout);
        assert!(!r.stdout.contains("introspect --fix"), "{}", r.stdout);
        assert!(r.stdout.contains("2 issue(s) found"), "{}", r.stdout);
    }
}

// HARN-8: the real user scenario -- items installed with the implicit default
// (no lobes in config), then lobes added, then `introspect --fix` backfills
// them. The `link_rel` recovery falls back to `default_link_rel` because
// the recorded links are in claude_home, which is NOT in agent_homes() once an
// explicit lobe list is configured.
#[test]
fn introspect_fix_backfills_after_implicit_default_install() {
    // spec: HARN-8
    let sb = Sandbox::new();
    // NOTE: no write_config here -- install goes to the implicit claude_home default.
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    assert!(sb.mind(&["learn", "review"]).success, "learn skill");
    assert!(
        std::fs::symlink_metadata(sb.claude_home.join("skills/review")).is_ok(),
        "skill must be linked into implicit claude_home"
    );

    // Register a new lobe by editing config directly rather than through
    // `config lobes add`: since HARN-17 that command backfills immediately, so
    // this test (which exercises introspect --fix's OWN backfill capability,
    // independent of an add-time backfill) models a lobe added by any means
    // that skips it (e.g. hand-edited config).
    let new_lobe = sb.base.join("newlobe");
    sb.write_config(&format!(
        "lobes = [\"{}\", \"{}\"]\n",
        sb.claude_home.display(),
        new_lobe.display()
    ));

    // introspect --fix must create the missing link in the new lobe.
    let fixed = sb.mind(&["introspect", "--fix"]);
    assert!(fixed.success, "introspect --fix failed: {}", fixed.stderr);
    assert!(
        std::fs::symlink_metadata(new_lobe.join("skills/review")).is_ok(),
        "introspect --fix must create the missing lobe link: {}",
        fixed.stdout
    );

    // A re-run must be clean.
    let intro = sb.mind(&["introspect", "--json"]);
    let iv = parse_json(&intro.stdout);
    let issues = iv["issues"].as_array().expect("issues array");
    assert!(
        !issues.iter().any(|i| i["kind"] == "missing-lobe-link"),
        "after --fix no missing-lobe-link must remain: {}",
        intro.stdout
    );
}
