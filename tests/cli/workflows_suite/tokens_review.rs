use super::*;

/// A path token in a workflow renders in the `~` home form, not the absolute
/// form an NS-57 `expand:`-listed script gets: a workflow never executes a path,
/// its strings are prompts read by an agent.
#[test]
fn a_path_token_in_a_workflow_renders_in_the_home_form() {
    // spec: WF-25 WF-26
    let sb = Sandbox::new();
    sb.write_and_commit(
        "workflows/review-changes.js",
        "export const meta = {\n  name: 'review-changes',\n  \
         description: 'Review changed files',\n}\n\
         agent(`read {{path:skill:review}}/SKILL.md`)\n",
    );
    assert!(
        sb.mind_under_home(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    // The `{{path:skill:review}}` token makes the skill a dependency (DEP-8),
    // so confirm the closure.
    let r = sb.mind_under_home(&["learn", "workflow:review-changes", "--yes"]);
    assert!(r.success, "learn: {}\n{}", r.stdout, r.stderr);

    let installed = std::fs::read_to_string(sb.link("review-changes.js")).unwrap();
    assert!(
        installed.contains("~/mind/store/skill/review/SKILL.md"),
        "the path token must render in the `~` home form, not an absolute path \
         (the NS-57 expand-listed form): {installed}"
    );
    assert!(
        !installed.contains("{{path:"),
        "no token may survive into the installed file: {installed}"
    );
}

/// `{{resources:}}` expands in a workflow like the other token families, and
/// installs the resource it names.
#[test]
fn a_resources_token_in_a_workflow_expands_and_installs_the_resource() {
    // spec: WF-25 DEP-8 RES-10
    let sb = Sandbox::new();
    sb.write_and_commit("resources/checklist.md", "# checklist\n");
    sb.write_and_commit(
        "workflows/review-changes.js",
        "export const meta = {\n  name: 'review-changes',\n  \
         description: 'Review changed files',\n}\n\
         agent(`follow {{resources:checklist.md}}`)\n",
    );
    assert!(
        sb.mind_under_home(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    let r = sb.mind_under_home(&["learn", "workflow:review-changes", "--yes"]);
    assert!(r.success, "learn: {}\n{}", r.stdout, r.stderr);

    let installed = std::fs::read_to_string(sb.link("review-changes.js")).unwrap();
    assert!(
        installed.contains("follow ~/mind/store/resource/checklist.md`"),
        "the resources token must render the store path: {installed}"
    );
    assert!(
        sb.mind_home.join("store/resource/checklist.md").exists(),
        "the named resource must be installed with the workflow: {}\n{}",
        r.stdout,
        r.stderr
    );
}

/// `review` does not report a workflow's tokens as inert: they expand (WF-25),
/// so the finding would be false. It still reports one that does not resolve,
/// as a hard failure rather than the advisory dead text gets.
#[test]
fn review_does_not_call_a_workflows_tokens_inert() {
    // spec: WF-27
    let sb = Sandbox::new();
    sb.write_and_commit(
        "workflows/review-changes.js",
        "export const meta = {\n  name: '{{ns:review-changes}}',\n  \
         description: 'Review changed files',\n}\n\
         agent(`read {{path:skill:review}}/SKILL.md`)\n",
    );

    let r = sb.mind(&["review", &sb.source_spec()]);
    // The run has to have SUCCEEDED and reached the token checks, or the
    // absence of `inert-token` below means only that review printed nothing.
    assert!(
        r.success,
        "review must succeed on a source whose tokens all resolve: {}\n{}",
        r.stdout, r.stderr
    );
    assert!(
        r.stdout.contains("[workflow-content]") && r.stdout.contains("workflow:review-changes"),
        "review must have reached the workflow checks at all: {}\n{}",
        r.stdout,
        r.stderr
    );
    assert!(
        !r.stdout.contains("inert-token") && !r.stderr.contains("inert-token"),
        "a workflow's resolving tokens are not inert: {}\n{}",
        r.stdout,
        r.stderr
    );

    // The same file with a token that names no sibling is a hard bad-reference,
    // the treatment a markdown file's would get, not a downgraded advisory.
    sb.write_and_commit(
        "workflows/review-changes.js",
        "export const meta = {\n  name: 'review-changes',\n  \
         description: 'Review changed files',\n}\n\
         agent(`hand off to {{ns:nonesuch}}`)\n",
    );
    let r = sb.mind(&["review", &sb.source_spec()]);
    let all = format!("{}{}", r.stdout, r.stderr);
    // A hard finding fails the run and prints as `error [kind]:` on stderr;
    // an advisory would leave the run green and print `advisory [kind]:`.
    assert!(
        !r.success,
        "a hard bad-reference must fail the review: {}\n{}",
        r.stdout, r.stderr
    );
    assert!(
        r.stderr
            .lines()
            .any(|l| l.starts_with("error [bad-reference]:") && l.contains("nonesuch")),
        "an unresolvable token in a workflow is a hard defect: {all}"
    );
    assert!(
        !all.contains("dead text"),
        "it must not be downgraded to the dead-text advisory: {all}"
    );
}

/// Only a workflow may `link` into `workflows/`: the directory carries DSC-97's
/// extra condition, since a file there is something the harness runs.
#[test]
fn only_a_workflow_may_link_into_the_workflows_directory() {
    // spec: WF-8
    let sb = Sandbox::new();
    sb.write_and_commit(
        "mind.toml",
        "[[items]]\nkind = \"rule\"\nname = \"style\"\npath = \"rules/style.md\"\n\
         link = \"workflows/deploy.js\"\n",
    );
    sb.write_and_commit("rules/style.md", "---\ndescription: style\n---\n# style\n");

    let r = sb.mind(&["meld", &sb.source_spec(), "--json", "--register-only"]);
    assert!(
        !r.success,
        "a rule linking into workflows/ must be refused: {}\n{}",
        r.stdout, r.stderr
    );
    // Refused for the RIGHT reason: a meld can fail for a dozen unrelated
    // causes, and this test is about the confined-link-target rule.
    let doc: serde_json::Value = serde_json::from_str(r.stdout.trim())
        .unwrap_or_else(|e| panic!("stdout must be one JSON document: {e}\n{}", r.stdout));
    assert_eq!(
        doc["error"]["kind"].as_str(),
        Some("mind-toml"),
        "the refusal must come from validating the declared link, not from some \
         unrelated failure: {}",
        r.stdout
    );
    let message = format!("{}{}", doc["error"]["message"], r.stderr);
    assert!(
        message.contains("workflows/deploy.js") && message.contains("link"),
        "and must name the offending link target: {message}"
    );
    assert!(
        !sb.link("deploy.js").symlink_metadata().is_ok(),
        "nothing may be linked into workflows/ by a non-workflow item"
    );
}

/// `review` reports every workflow the harness would skip -- an unreadable
/// `meta`, a missing or empty `name`/`description`, and a file over the size cap
/// -- as advisory findings that do not fail the run.
#[test]
fn review_reports_a_workflow_the_harness_will_not_load() {
    // spec: WF-7 WF-30 WF-32
    let sb = Sandbox::new();
    sb.write_and_commit("workflows/no-meta.js", "phase('Review')\nagent('go')\n");
    sb.write_and_commit(
        "workflows/blank-name.js",
        "export const meta = {\n  name: '   ',\n  description: 'Review the diff',\n}\n",
    );
    sb.write_and_commit(
        "workflows/no-description.js",
        "export const meta = {\n  name: 'no-description',\n}\n",
    );
    // 524288 bytes is the cap and is NOT an overage; the fixture is exactly one
    // byte past it, so a `>=` comparison in place of the `>` would fail the
    // `at the cap` half of this test rather than pass it silently.
    let sized = |name: &str, bytes: usize| -> String {
        let header =
            format!("export const meta = {{\n  name: '{name}',\n  description: 'Big',\n}}\n// ");
        let mut s = String::with_capacity(bytes);
        s.push_str(&header);
        s.push_str(&"x".repeat(bytes - header.len()));
        assert_eq!(s.len(), bytes, "the fixture size must be exact");
        s
    };
    sb.write_and_commit("workflows/at-cap.js", &sized("at-cap", 524_288));
    sb.write_and_commit("workflows/huge.js", &sized("huge", 524_289));

    let r = sb.mind(&["review", &sb.source_spec()]);
    assert!(
        r.success,
        "an unloadable workflow is advisory, never a failure: {}\n{}",
        r.stdout, r.stderr
    );
    let findings: Vec<&str> = r
        .stdout
        .lines()
        .filter(|l| l.contains("[workflow-unloadable]"))
        .collect();
    let joined = findings.join("\n");
    assert!(
        joined.contains("workflow:no-meta")
            && joined.contains("mind read no `name`, `description`, or `whenToUse`"),
        "an unreadable meta must be reported, in terms of what mind read: {joined}"
    );
    assert!(
        joined.contains("workflow:blank-name") && joined.contains("`meta.name` is empty"),
        "an empty name must be reported: {joined}"
    );
    assert!(
        joined.contains("workflow:no-description")
            && joined.contains("`meta.description` is missing"),
        "a missing description must be reported: {joined}"
    );
    assert!(
        joined.contains("workflow:huge") && joined.contains("524288-byte cap"),
        "a file over the cap must be reported: {joined}"
    );
    // spec: WF-7 -- the cap itself is not an overage: the file exactly AT it
    // draws no finding, which is what pins the comparison as `>`.
    assert!(
        !joined.contains("workflow:at-cap"),
        "a file exactly at the cap is not over it: {joined}"
    );
    assert!(
        !joined.contains("workflow:review-changes"),
        "a complete workflow must not be reported: {joined}"
    );

    // spec: WF-32 -- reported, not enforced: the over-cap file still installs.
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    let r = sb.mind(&["learn", "workflow:huge"]);
    assert!(r.success, "learn: {}\n{}", r.stdout, r.stderr);
    assert!(
        sb.link("huge.js").symlink_metadata().is_ok(),
        "the over-cap workflow is installed anyway"
    );
}

/// `learn` warns about a workflow the harness would skip and installs it: mind's
/// reader disagreeing with the harness's must not decide an install.
#[test]
fn learn_warns_about_an_unloadable_workflow_and_installs_it() {
    // spec: WF-30 WF-31
    let sb = Sandbox::new();
    sb.write_and_commit("workflows/no-meta.js", "phase('Review')\nagent('go')\n");
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );

    let r = sb.mind(&["learn", "workflow:no-meta"]);
    assert!(
        r.success,
        "the install must succeed: {}\n{}",
        r.stdout, r.stderr
    );
    assert!(
        r.stderr.contains("the harness will not load this workflow")
            && r.stderr.contains("installed anyway"),
        "learn must warn and say it installed anyway: {}",
        r.stderr
    );
    assert!(
        sb.link("no-meta.js").symlink_metadata().is_ok(),
        "the workflow is installed despite the warning"
    );

    // A complete workflow in the same source draws no warning.
    let r = sb.mind(&["learn", "workflow:review-changes"]);
    assert!(r.success, "learn: {}\n{}", r.stdout, r.stderr);
    assert!(
        !r.stderr.contains("will not load"),
        "a loadable workflow must be silent: {}",
        r.stderr
    );
}
