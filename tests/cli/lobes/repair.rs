use super::*;

// HARN-18: dropping the repaired finding must drop ONLY that finding. The
// implementation's own test asserts an empty issue list on an otherwise-clean
// run, which a blanket `issues.clear()` regression would also satisfy. Here a
// second, genuinely unrepaired issue is present: it must survive, and the
// vanished-lobe finding must not.
#[test]
fn harn18_repaired_finding_is_dropped_without_hiding_the_rest() {
    // spec: HARN-18
    let sb = Sandbox::new();
    let proj = sb.base.join("harn18-mixed");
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

    // Issue 1 (repairable in this run): the project directory vanishes.
    std::fs::remove_dir_all(&proj).unwrap();
    // Issue 2, raised BEFORE the HARN-18 filter runs (a broken mind.toml makes
    // the source unscannable): this is the finding a blanket "clear everything"
    // regression would swallow, since the filter sits between it and the rest.
    std::fs::write(sb.source.join("mind.toml"), "this is not = = valid toml\n").unwrap();
    // Issue 3, raised AFTER the filter (the installed item drifts from its
    // source), which `introspect --fix` reports but never silently upgrades.
    std::fs::write(
        sb.source.join("skills/review/SKILL.md"),
        "---\nname: review\ndescription: Review the diff for bugs\n---\n# review skill (edited)\n",
    )
    .unwrap();

    let r = sb.mind(&["introspect", "--fix", "--json"]);
    assert!(r.success, "introspect --fix failed: {}", r.stderr);
    let v = parse_json(&r.stdout);
    let issues = v["issues"].as_array().expect("issues array");

    assert!(
        !issues
            .iter()
            .any(|i| i["kind"].as_str() == Some("vanished-lobe")
                && i["target"].as_str() == Some(ws_path.as_str())),
        "HARN-18: the lobe pruned in this run must not also be reported: {}",
        r.stdout
    );
    assert!(
        issues
            .iter()
            .any(|i| i["kind"].as_str() == Some("source-scan-failed")),
        "HARN-18 drops only the REPAIRED finding; a finding raised BEFORE the \
         filter must survive it: {}",
        r.stdout
    );

    // The human summary counts exactly the surviving issues, and still reports
    // the repair.
    let sb2 = Sandbox::new();
    let proj2 = sb2.base.join("harn18-mixed-text");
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
    std::fs::write(sb2.source.join("mind.toml"), "this is not = = valid toml\n").unwrap();

    let text = sb2.mind(&["introspect", "--fix"]);
    assert!(text.success, "{}", text.stderr);
    assert!(
        text.stdout.contains("pruned vanished lobe(s) from config"),
        "the repair must still be reported: {}",
        text.stdout
    );
    assert!(
        text.stdout.contains("issue(s) found"),
        "a run with a surviving issue must still report a count: {}",
        text.stdout
    );
    assert!(
        !text.stdout.contains("parent dir is gone"),
        "the repaired vanished-lobe line must not be printed as outstanding: {}",
        text.stdout
    );
}

// HARN-18 boundary: without `--fix` nothing is repaired, so nothing may be
// dropped. The vanished-lobe finding must still be reported AND counted. This
// pins that the HARN-18 filter is gated on the repair actually happening; a
// regression that filtered unconditionally would silently hide a real problem.
#[test]
fn harn18_without_fix_the_vanished_lobe_is_still_counted() {
    // spec: HARN-18
    let sb = Sandbox::new();
    let proj = sb.base.join("harn18-nofix");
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
    std::fs::remove_dir_all(&proj).unwrap();

    let r = sb.mind(&["introspect"]);
    assert!(r.success, "introspect failed: {}", r.stderr);
    assert!(
        r.stdout.contains("parent dir is gone"),
        "without --fix the vanished lobe must be reported: {}",
        r.stdout
    );
    assert!(
        r.stdout.contains("issue(s) found"),
        "without --fix the vanished lobe must be COUNTED: {}",
        r.stdout
    );
}

// HARN-16 under `--json`: the one-time unreachable-lobe note runs on the
// ordinary install path, ahead of `learn`'s JSON result. `learn --json` must
// still emit a single JSON document on stdout, or every machine consumer breaks
// the moment a configured lobe becomes unreachable. `note_unreachable_lobe_once`
// routes through `render::note`, which sends it to stderr under `--json`
// (CLI-217).
#[test]
fn harn16_unreachable_note_keeps_json_stdout_parseable() {
    // spec: HARN-16 CLI-217
    let sb = Sandbox::new();
    let gone = sb.base.join("gone-json").join(".devin");
    sb.write_config(&format!(
        "lobes = [\"{}\", \"{}\"]\n",
        sb.claude_home.display(),
        gone.display()
    ));

    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    let learn = sb.mind(&["learn", "review", "--json"]);
    assert!(learn.success, "learn --json failed: {}", learn.stderr);
    assert!(
        serde_json::from_str::<serde_json::Value>(learn.stdout.trim()).is_ok(),
        "stdout under --json must be a single JSON document; the HARN-16 note \
         must be suppressed or routed to stderr: {}",
        learn.stdout
    );
    // CLI-217 routes the note, it does not delete it: it is still reported, on
    // stderr. Deleting it would satisfy the assertion above and lose HARN-16.
    assert!(
        learn.stderr.contains("is unreachable"),
        "the HARN-16 note must still be emitted, on stderr: {}",
        learn.stderr
    );
}

// HARN-17 under `--json`: a blocked backfill target reports a `could not link
// ...` line, and `lobe_add_resolved` runs the backfill BEFORE `print_json`, so
// the same stdout-purity question applies to the foreign-target path. This is
// the exact path HARN-17 added (unconditional backfill under --json), so the
// guard and the reporting arrived together; `render::warn` puts the line on
// stderr under `--json` (CLI-217).
#[test]
fn harn17_blocked_backfill_keeps_json_stdout_parseable() {
    // spec: HARN-17 CLI-217
    let sb = Sandbox::new();
    sb.write_config(&format!("lobes = [\"{}\"]\n", sb.claude_home.display()));
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    assert!(sb.mind(&["learn", "review"]).success, "learn skill");

    let new_lobe = sb.base.join("json-blocked-lobe");
    std::fs::create_dir_all(new_lobe.join("skills")).unwrap();
    std::fs::write(new_lobe.join("skills/review"), b"user content").unwrap();
    let new_lobe_str = new_lobe.to_string_lossy().into_owned();

    let added = sb.mind(&["config", "lobes", "add", "--json", &new_lobe_str]);
    assert!(added.success, "lobe add --json failed: {}", added.stderr);
    assert!(
        serde_json::from_str::<serde_json::Value>(added.stdout.trim()).is_ok(),
        "stdout under --json must be a single JSON document; the blocked-target \
         warning must be suppressed or routed to stderr: {}",
        added.stdout
    );
    // As with HARN-16: routed, not deleted. A blocked target is the one thing
    // this JSON result does not carry, so losing the line loses the signal.
    assert!(
        added.stderr.contains("could not link"),
        "the blocked-target warning must still be emitted, on stderr: {}",
        added.stderr
    );
}

// HARN-17 x CLI-217, the half the `--json` test cannot see: `render::warn` is
// the only warn-marked caller of the new routing, and the routing is
// stdout-in-text-mode. Every existing assertion about this line reads either
// stderr (under --json) or a substring of the underlying error ("--force"), so
// a `render::warn` that always wrote to stderr, or that dropped the `!` marker
// the rest of mind's warnings carry, would pass all of them: this line would
// quietly leave the stream the user is reading, or lose the marker that tells
// them it is a warning and not part of the report.
#[test]
fn harn17_blocked_backfill_warning_is_marked_and_on_stdout_in_text_mode() {
    // spec: HARN-17 CLI-217
    let sb = Sandbox::new();
    sb.write_config(&format!("lobes = [\"{}\"]\n", sb.claude_home.display()));
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    assert!(sb.mind(&["learn", "review"]).success, "learn skill");

    let new_lobe = sb.base.join("text-blocked-lobe");
    std::fs::create_dir_all(new_lobe.join("skills")).unwrap();
    std::fs::write(new_lobe.join("skills/review"), b"user content").unwrap();
    let new_lobe_str = new_lobe.to_string_lossy().into_owned();

    let added = sb.mind(&["config", "lobes", "add", &new_lobe_str]);
    assert!(added.success, "lobe add failed: {}", added.stderr);
    assert!(
        added.stdout.contains("! could not link"),
        "in text mode the blocked-target warning belongs on STDOUT, carrying the \
         warn marker: stdout={} stderr={}",
        added.stdout,
        added.stderr
    );
    assert!(
        !added.stderr.contains("could not link"),
        "text mode must not route the warning to stderr: {}",
        added.stderr
    );
}

// ---- HARN-20/HARN-21: selective (`--local`) lobe mode --------------------

/// A source melded and a config with TWO all-kinds lobes: the sandbox Claude
/// home, and a project lobe living under `<base>/proj`. Returns (project dir,
/// project lobe path). The project dir is created so it can serve as a cwd and
/// so the lobe's parent is reachable (STO-56).
pub(super) fn setup_project_lobe(sb: &Sandbox) -> (PathBuf, PathBuf) {
    let proj = sb.base.join("proj");
    let local_lobe = proj.join("locallobe");
    std::fs::create_dir_all(&proj).unwrap();
    sb.write_config(&format!(
        "lobes = [\"{claude}\", \"{local}\"]\n",
        claude = sb.claude_home.display(),
        local = local_lobe.display(),
    ));
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    (proj, local_lobe)
}
