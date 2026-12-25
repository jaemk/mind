use super::*;

// HARN-22/HARN-23: a configured agent home whose own directory is a dangling
// symlink otherwise fails deep inside install with a bare `File exists` (the
// link itself exists, so `create_dir_all` refuses) that names neither the
// link nor its missing target. This is the exact user-facing path HARN-22
// exists for; unlike the unit-level `mkdir_p` coverage in `src/paths.rs`, this
// drives the real `learn` command end-to-end so a future change to where the
// lobe directory gets created (which would silently move the failure back to
// a bare `File exists`) is caught here even if the unit test stays green.
#[cfg(unix)]
#[test]
fn learn_into_a_lobe_whose_directory_is_a_dangling_symlink_names_the_broken_link() {
    // spec: HARN-22
    // spec: HARN-23
    let sb = Sandbox::new();
    let broken_lobe = sb.base.join("brokenlobe");
    let missing_target = sb.base.join("gone");
    std::os::unix::fs::symlink(&missing_target, &broken_lobe).unwrap();

    // Configure ONLY the broken lobe, so `learn` cannot succeed by fanning
    // into some other, healthy lobe.
    sb.write_config(&format!("lobes = [\"{}\"]\n", broken_lobe.display()));

    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );

    let learned = sb.mind(&["learn", "review"]);
    assert!(
        !learned.success,
        "learn into a lobe whose directory is a dangling symlink must fail: \
         stdout={} stderr={}",
        learned.stdout, learned.stderr
    );
    assert!(
        learned.stderr.contains("brokenlobe"),
        "the error must name the broken link: {}",
        learned.stderr
    );
    assert!(
        learned.stderr.contains("gone"),
        "the error must name the link's (missing) target: {}",
        learned.stderr
    );
    assert!(
        !learned.stderr.contains("os error 17") && !learned.stderr.contains("File exists"),
        "must not surface the OS's bare File-exists errno as the reported cause: {}",
        learned.stderr
    );

    // Confirm via `--json` that the structured error kind is exactly
    // `broken-symlink-path`, not a generic `io`.
    let learned_json = sb.mind(&["learn", "review", "--json"]);
    assert!(!learned_json.success);
    let v = parse_json(&learned_json.stdout);
    assert_eq!(
        v["error"]["kind"], "broken-symlink-path",
        "expected the broken-symlink-path error kind: {v}"
    );
}

// WF-13: a project lobe carrying no `kinds` filter needs no special handling
// for a workflow -- the harness reads project workflows from
// `<project>/.claude/workflows/`, exactly where such a lobe already links one
// by WF-10. The failure mode this closes is a project lobe that DOES carry a
// kinds filter: `--subdir` and every harness preset (devin included, per
// the preset table in paths.rs) admit skills only, and
// `a_skills_only_lobe_admits_no_workflows` (tests/cli/workflows_suite.rs) proves
// that filter is live. `link-project`'s own
// default (the devin preset) and its `--subdir` form are both skill-only,
// so neither exercises the no-filter path; the bare `config lobes add <path>`
// form is the one with no kinds restriction (`Lobe::all_kinds`, paths.rs),
// which is what registers the project lobe here.
#[test]
fn wf13_project_lobe_with_no_kinds_filter_admits_a_workflow() {
    // spec: WF-13
    let sb = Sandbox::new();
    write(
        &sb.source.join("workflows/deploy.js"),
        "export const meta = {\n  name: 'deploy',\n  description: 'Deploy it',\n}\n",
    );
    git(&sb.source, &["add", "-A"]);
    git(&sb.source, &["commit", "-qm", "add workflow"]);

    let proj = sb.base.join("proj");
    std::fs::create_dir_all(&proj).unwrap();
    let lobe = proj.join(".claude");
    let lobe_str = lobe.to_string_lossy().into_owned();

    let added = sb.mind(&["config", "lobes", "add", &lobe_str]);
    assert!(added.success, "config lobes add failed: {}", added.stderr);

    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    let learned = sb.mind(&["learn", "workflow:deploy"]);
    assert!(
        learned.success,
        "learn workflow: {}\n{}",
        learned.stdout, learned.stderr
    );

    assert!(
        std::fs::symlink_metadata(proj.join(".claude/workflows/deploy.js")).is_ok(),
        "a project lobe with no kinds filter must link the workflow (WF-13): {}",
        learned.stdout
    );
}

// WF-13 (the negative half): `link-project` can never produce a lobe that
// admits a workflow. Both of its forms carry a `kinds` filter -- the default
// devin preset (the `paths.rs` preset table, `kinds: &[ItemKind::Skill]`)
// and `--subdir` (`paths.rs`, `kinds: Some(vec![ItemKind::Skill])`) -- and
// there is no `claude` preset to opt out with. So a workflow learned while a
// project lobe is registered lands in the default Claude lobe and NOWHERE in
// the project.
//
// The `--subdir .claude` case is the load-bearing one: it points the project
// lobe at exactly the directory the harness reads project workflows from, so
// the workflow's absence there cannot be explained away as a path mismatch.
// The skill assertions are the control -- both lobes are live and receiving
// links at the moment the workflow is refused.
#[test]
fn wf13_link_project_lobe_never_links_a_workflow() {
    // spec: WF-13 WF-12
    let sb = Sandbox::new();
    write(
        &sb.source.join("workflows/deploy.js"),
        "export const meta = {\n  name: 'deploy',\n  description: 'Deploy it',\n}\n",
    );
    git(&sb.source, &["add", "-A"]);
    git(&sb.source, &["commit", "-qm", "add workflow"]);

    // Form 1: the default preset (devin).
    let ws_proj = sb.base.join("ws-proj");
    std::fs::create_dir_all(&ws_proj).unwrap();
    let ws_str = ws_proj.to_string_lossy().into_owned();
    let r1 = sb.mind(&["link-project", &ws_str]);
    assert!(r1.success, "link-project failed: {}", r1.stderr);

    // Form 2: `--subdir .claude` -- the harness's own project workflow dir.
    let sd_proj = sb.base.join("sd-proj");
    std::fs::create_dir_all(&sd_proj).unwrap();
    let sd_str = sd_proj.to_string_lossy().into_owned();
    let r2 = sb.mind(&["link-project", &sd_str, "--subdir", ".claude"]);
    assert!(r2.success, "link-project --subdir failed: {}", r2.stderr);

    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    let learned = sb.mind(&["learn", "workflow:deploy"]);
    assert!(
        learned.success,
        "learn workflow: {}\n{}",
        learned.stdout, learned.stderr
    );
    let learned_skill = sb.mind(&["learn", "review"]);
    assert!(
        learned_skill.success,
        "learn skill: {}\n{}",
        learned_skill.stdout, learned_skill.stderr
    );

    // Control: the skill fans into BOTH project lobes, so they are registered
    // and live.
    assert!(
        std::fs::symlink_metadata(ws_proj.join(".devin/skills/review")).is_ok(),
        "the devin project lobe must receive the skill: {}",
        learned_skill.stdout
    );
    assert!(
        std::fs::symlink_metadata(sd_proj.join(".claude/skills/review")).is_ok(),
        "the --subdir project lobe must receive the skill: {}",
        learned_skill.stdout
    );

    // spec: WF-13 -- and neither receives the workflow.
    assert!(
        std::fs::symlink_metadata(ws_proj.join(".devin/workflows/deploy.js")).is_err(),
        "a link-project (devin preset) lobe must not link a workflow"
    );
    assert!(
        std::fs::symlink_metadata(ws_proj.join(".devin/workflows")).is_err(),
        "a link-project (devin preset) lobe must not even create workflows/"
    );
    assert!(
        std::fs::symlink_metadata(sd_proj.join(".claude/workflows/deploy.js")).is_err(),
        "a link-project --subdir lobe must not link a workflow even when it is \
         rooted at the harness's own project workflow directory"
    );
    assert!(
        std::fs::symlink_metadata(sd_proj.join(".claude/workflows")).is_err(),
        "a link-project --subdir lobe must not even create workflows/"
    );

    // Control: the unfiltered default Claude lobe did receive it, so the
    // absences above are the kinds filter and not a failed install.
    assert!(
        std::fs::symlink_metadata(sb.claude_home.join("workflows/deploy.js")).is_ok(),
        "the default (unfiltered) lobe must link the workflow: {}",
        learned.stdout
    );
}

// WF-13: there is no `claude` preset, so a caller cannot ask `link-project`
// for a lobe that admits a workflow by naming the Claude harness. The verb
// fails rather than quietly resolving to something skill-only.
#[test]
fn wf13_link_project_has_no_claude_preset() {
    // spec: WF-13
    let sb = Sandbox::new();
    let proj = sb.base.join("claude-proj");
    std::fs::create_dir_all(&proj).unwrap();
    let proj_str = proj.to_string_lossy().into_owned();

    let r = sb.mind(&["--json", "link-project", &proj_str, "--preset", "claude"]);
    assert!(
        !r.success,
        "`--preset claude` must fail, not resolve: stdout={} stderr={}",
        r.stdout, r.stderr
    );
    let err = parse_json(&r.stdout);
    assert_eq!(
        err["error"]["kind"], "unknown-preset",
        "`claude` must be an unknown preset, not a silently skill-only one: {err}"
    );
    // Nothing registered, so nothing can later link a workflow here.
    let listed = sb.mind(&["config", "lobes", "list", "--json"]);
    let v = parse_json(&listed.stdout);
    assert!(
        !v["lobes"].as_array().unwrap().iter().any(|l| l["path"]
            .as_str()
            .is_some_and(|p| p.contains("claude-proj"))),
        "a failed preset add must register no lobe: {}",
        listed.stdout
    );
}

// UNM-9: an unmanaged workflow whose filename strips to an unsafe name
// (`...js` -> `..`) is skipped with a warning; the scan and `recall` still
// succeed and a well-formed sibling is still listed.
#[test]
fn unm9_recall_skips_an_unsafe_named_unmanaged_workflow() {
    // spec: UNM-9
    let sb = Sandbox::new();
    let body = "export const meta = {\n  name: 'deploy',\n  description: 'Deploy it',\n}\n";
    write(&sb.claude_home.join("workflows/...js"), body);
    write(&sb.claude_home.join("workflows/deploy.js"), body);

    let r = sb.mind(&["recall"]);
    assert!(
        r.success,
        "recall must succeed despite the unsafe entry: {}\n{}",
        r.stdout, r.stderr
    );
    assert!(
        r.stderr.contains("skipping unmanaged workflow"),
        "the unsafe entry must be reported as skipped: {}",
        r.stderr
    );
    assert!(
        r.stdout.contains("deploy"),
        "the well-formed sibling must still be listed: {}",
        r.stdout
    );
}
