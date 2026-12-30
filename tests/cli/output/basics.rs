use super::*;

#[test]
fn bare_mind_prints_help_on_stdout_and_exits_zero() {
    // spec: CLI-207 - the first command a new user types. A required subcommand
    // with no arguments is otherwise a clap usage error: nothing on stdout, a
    // usage string on stderr, exit 2.
    let sb = Sandbox::new();
    let r = sb.mind(&[]);
    assert!(
        r.success,
        "bare `mind` must exit 0: stdout={} stderr={}",
        r.stdout, r.stderr
    );
    assert!(
        r.stdout.contains("Usage") && r.stdout.contains("meld"),
        "bare `mind` must print help on stdout: {}",
        r.stdout
    );
}

/// `review` is the verb whose entire output is findings, so under CLI-218 it
/// answers with a document rather than the human text it prints in text mode.
/// This is the cross-surface pin: the two modes must genuinely differ, and the
/// JSON one must parse. It was written the other way round while `review` was
/// a CLI-217 exclusion, which made it a test that asserted the gap.
#[test]
fn review_json_answers_with_a_document_not_the_text_output() {
    // spec: CLI-218, CLI-219
    let sb = Sandbox::new();
    let plain = sb.mind_cwd(&["review"], &sb.source);
    let json = sb.mind_cwd(&["--json", "review"], &sb.source);
    assert!(
        plain.success && json.success,
        "{} {}",
        plain.stderr,
        json.stderr
    );
    assert_ne!(
        plain.stdout, json.stdout,
        "`--json` must change review's output; it is no longer an exclusion"
    );
    let doc: serde_json::Value = serde_json::from_str(json.stdout.trim())
        .unwrap_or_else(|e| panic!("review --json must be one document: {e}: {:?}", json.stdout));
    assert_eq!(doc["action"], "review", "{doc}");
}

/// The `init-source` twin of the test above (CLI-217's fourth "no --json
/// output" verb along with `hooks list`, covered in tests/cli/hooks_run.rs).
#[test]
fn init_source_json_flag_is_ignored_and_still_prints_plain_text() {
    // spec: CLI-217
    let sb = Sandbox::bare("init-json");
    let dir = sb.base.join("scaffold-target");
    std::fs::create_dir_all(&dir).unwrap();
    let dir_str = dir.to_str().unwrap();

    let plain = sb.mind(&["init-source", dir_str]);
    // Re-running init-source on the same, now-scaffolded directory still
    // succeeds (CLI-26-style idempotence is not the point here); only the
    // stdout shape under --json matters, so drive a second, distinct target.
    let dir2 = sb.base.join("scaffold-target-json");
    std::fs::create_dir_all(&dir2).unwrap();
    let dir2_str = dir2.to_str().unwrap();
    let json = sb.mind(&["--json", "init-source", dir2_str]);
    assert!(
        plain.success && json.success,
        "{} {}",
        plain.stderr,
        json.stderr
    );
    assert!(
        serde_json::from_str::<serde_json::Value>(json.stdout.trim()).is_err(),
        "init-source --json must not accidentally look like a JSON document: {:?}",
        json.stdout
    );
    assert!(
        json.stdout.contains("mind.toml"),
        "init-source --json must still print its ordinary human report: {:?}",
        json.stdout
    );
}

#[test]
fn probe_no_tui_is_long_only() {
    // spec: CLI-164, TUI-54 - `--no-tui` is long-only; `-n` is no longer accepted
    // (CLI-163 reserves -n for --dry-run).
    let sb = melded();
    // --no-tui still works.
    let long = sb.mind(&["probe", "--no-tui"]);
    assert!(long.success, "{}", long.stderr);
    assert!(long.stdout.contains("skill:review"), "{}", long.stdout);
    assert!(long.stdout.contains("agent:dev"), "{}", long.stdout);
    assert!(long.stdout.contains("rule:style"), "{}", long.stdout);
    // -n must fail (unknown flag).
    let short = sb.mind(&["probe", "-n"]);
    assert!(!short.success, "probe -n should fail: {}", short.stdout);
}

#[test]
fn learn_unknown_item_errors() {
    // spec: CLI-3, CLI-100
    let sb = melded();
    let r = sb.mind(&["learn", "does-not-exist"]);
    assert!(!r.success);
    assert!(r.stderr.contains("no item matches"), "{}", r.stderr);
}

/// `config show --json` answers with exactly one JSON document on stdout
/// (CLI-217, CLI-218): `commands::config_show` has an
/// `if out.json { return print_json(...) }` branch, and `main.rs`'s
/// `json_reserves_stdout` reserves stdout for it like any other verb that
/// answers `--json` with a document. This pins the actual behavior (a single
/// JSON document, config data included) so a future change that adds a line
/// before the branch is caught by the CLI-217 stdout reservation.
#[test]
fn config_show_reports_absorb_to() {
    // spec: CLI-302
    let sb = Sandbox::new();
    let r = sb.mind(&["config", "show"]);
    assert!(r.success, "{}", r.stderr);
    assert!(!r.stdout.contains("absorb-to"), "unset: {}", r.stdout);
    let cfg = sb.mind_home.join("config.toml");
    let text = std::fs::read_to_string(&cfg).unwrap();
    std::fs::write(&cfg, format!("absorb-to = \"~/lib\"\n{text}")).unwrap();
    let r = sb.mind(&["config", "show"]);
    assert!(r.stdout.contains("absorb-to = \"~/lib\""), "{}", r.stdout);
    let r = sb.mind(&["--json", "config", "show"]);
    let doc: serde_json::Value = serde_json::from_str(&r.stdout).expect("json");
    assert_eq!(doc["absorb_to"], "~/lib", "{doc}");
}

#[test]
fn config_show_json_emits_one_document() {
    // spec: CLI-217 CLI-110 CLI-318
    let sb = Sandbox::new();
    let home = sb.base.join("jsonLobe").display().to_string();
    assert!(sb.mind(&["config", "lobes", "add", &home]).success);

    let r = sb.mind(&["--json", "config", "show"]);
    assert!(r.success, "config show --json: {} {}", r.stdout, r.stderr);
    let doc: serde_json::Value = serde_json::from_str(r.stdout.trim()).unwrap_or_else(|e| {
        panic!(
            "config show --json stdout must parse as a single JSON document \
             ({e}): {:?}",
            r.stdout
        )
    });
    assert!(
        doc.get("config_file").is_some(),
        "the config-show JSON object must be present, not silently dropped: {doc:#}"
    );
    let lobes = doc["lobes"].as_array().expect("a lobes array");
    let added = serde_json::json!({ "path": home, "kinds": null });
    assert!(lobes.contains(&added), "{doc:#}");
    assert!(
        lobes.iter().all(serde_json::Value::is_object),
        "every lobe has the same shape: {doc:#}"
    );
}

#[test]
fn review_local_path_target_is_left_intact() {
    // CLI-130: a local-path target is the user's working dir, NOT a temp clone,
    // so review must leave it on disk and unmodified. Only the remote-spec path
    // clones to a temp area; a local path is read in place.
    let sb = Sandbox::new();
    let spec = sb.source_spec();

    let skill = sb.source.join("skills/review/SKILL.md");
    let before = std::fs::read_to_string(&skill).unwrap();

    let r = sb.mind(&["review", &spec]);
    assert!(
        r.success,
        "clean local review should exit 0: {} {}",
        r.stdout, r.stderr
    );

    // The source dir and its files still exist and are byte-identical.
    assert!(sb.source.is_dir(), "local source dir must survive review");
    let after = std::fs::read_to_string(&skill).unwrap();
    assert_eq!(before, after, "review must not modify the local source");
    // And nothing was cloned into the scratch area.
    assert_no_review_temp(&sb.mind_home);
}

#[test]
fn review_remote_spec_clone_failure_exits_nonzero_and_leaves_no_temp() {
    // spec: CLI-130 -- a failed remote clone must leave no review scratch dir.
    let sb = Sandbox::new();
    let git_path = prepend_path(&fake_git_bin_dir(&sb.base));
    let remote = "https://example.com/owner/repo";
    let r = sb.mind_env(&["review", remote], &[("PATH", &git_path)]);
    assert!(
        !r.success,
        "a failed clone must exit non-zero: stdout={} stderr={}",
        r.stdout, r.stderr
    );
    assert!(
        r.stderr
            .contains(&format!("fatal: Authentication failed for '{remote}'")),
        "review must report the Git clone failure: {}",
        r.stderr
    );
    // No leftover scratch dir, and no registry mutation.
    assert_no_review_temp(&sb.mind_home);
    assert_eq!(
        source_count(&sb),
        0,
        "failed review must not register anything"
    );
}

#[test]
fn review_report_lists_every_advisory_finding() {
    // CLI-131: the report names per-item results, not just an exit code. With a
    // clean item, a missing-description item, and an unguarded-ref item under a
    // prefix, ALL advisories must be printed (not just the first).
    let sb = Sandbox::new();
    // lead.md: has a description AND an unguarded prose ref to the skill `review`.
    sb.write_and_commit(
        "agents/lead.md",
        "---\ndescription: lead\n---\nStart with review.\n",
    );
    // nodesc.md: a sibling with no description (advisory: missing-description).
    sb.write_and_commit("agents/nodesc.md", "# no frontmatter\nbody\n");
    let spec = sb.source_spec();

    let r = sb.mind(&["review", &spec, "--namespace", "jk"]);
    assert!(
        r.success,
        "advisory-only review exits 0: {} {}",
        r.stdout, r.stderr
    );
    assert!(
        r.stdout.contains("missing-description"),
        "missing-description advisory must be printed: {}",
        r.stdout
    );
    assert!(
        r.stdout.contains("unguarded-reference"),
        "unguarded-reference advisory must be printed: {}",
        r.stdout
    );
    // The clean fixture skill (skill:review has a description) is not flagged
    // for a missing description.
    assert!(
        !r.stdout.contains("skill:review: no description"),
        "clean item must not be flagged missing-description: {}",
        r.stdout
    );
}

#[test]
fn review_multiple_hard_errors_all_reported_and_counted() {
    // CLI-132: two distinct hard problems (two unresolved {{ns:}} tokens in two
    // items) both surface and the summary counts more than one hard error.
    let sb = Sandbox::new();
    sb.write_and_commit(
        "agents/lead.md",
        "---\ndescription: lead\n---\nDelegate to {{ns:nope}}.\n",
    );
    sb.write_and_commit(
        "agents/boss.md",
        "---\ndescription: boss\n---\nDefer to {{ns:alsonope}}.\n",
    );
    let spec = sb.source_spec();

    let r = sb.mind(&["review", &spec]);
    assert!(
        !r.success,
        "multiple hard errors must exit non-zero: {} {}",
        r.stdout, r.stderr
    );
    assert!(
        r.stderr.contains("nope"),
        "first bad ref reported: {}",
        r.stderr
    );
    assert!(
        r.stderr.contains("alsonope"),
        "second bad ref reported: {}",
        r.stderr
    );
    // The summary line reports a hard-error count greater than one.
    assert!(
        r.stdout.contains("2 hard error(s)"),
        "summary must count both hard errors: {}",
        r.stdout
    );
}
