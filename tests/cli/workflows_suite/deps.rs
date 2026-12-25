use super::*;

/// The gate that grants a workflow's `.js` token expansion (WF-25) is the same
/// one that grants an NS-57 `expand:`-listed file, and the dependency scan reads
/// it: a `{{ns:}}` in an expand-listed script is an edge install really will
/// expand, so the closure has to bring its referent in.
///
/// This lives beside the workflow tests because it pins the SHARED gate: the two
/// ways into token expansion have to be one question with one answer, or a
/// caller that asks the narrower one silently drops real edges (the dependency
/// scan did exactly that).
// spec: NS-57 WF-25 DEP-1
#[test]
fn a_token_in_an_expand_listed_file_is_a_dependency_edge() {
    let sb = Sandbox::new();
    sb.write_and_commit(
        "skills/deployer/SKILL.md",
        "---\nname: deployer\ndescription: Deploy things\nexpand: run.sh\n---\n# deployer\n",
    );
    // The only reference to `review` is in the expand-listed script, where
    // install DOES expand it, so it is a real edge and not dead text.
    sb.write_and_commit("skills/deployer/run.sh", "#!/bin/sh\n# see {{ns:review}}\n");
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );

    let r = sb.mind(&["learn", "skill:deployer", "--yes"]);
    assert!(r.success, "learn: {}\n{}", r.stdout, r.stderr);
    assert!(
        sb.claude_home.join("skills/review").exists(),
        "the token's referent must come with the closure: {}\n{}",
        r.stdout,
        r.stderr
    );
    // And the token really was expanded in the installed copy, which is what
    // makes the edge real rather than a guess.
    let installed = std::fs::read_to_string(sb.claude_home.join("skills/deployer/run.sh")).unwrap();
    assert!(
        installed.contains("# see review") && !installed.contains("{{ns:"),
        "the expand-listed file must have been expanded: {installed}"
    );
}

/// The unguarded-reference scan covers a workflow file, as it covers every text
/// file of an item.
#[test]
fn the_unguarded_reference_scan_covers_a_workflow_file() {
    // spec: WF-28
    let sb = Sandbox::new();
    sb.write_and_commit(
        "workflows/review-changes.js",
        "export const meta = {\n  name: '{{ns:review-changes}}',\n  description: 'Review changed files',\n}\n\
         agent('follow the review skill')\n",
    );

    let r = sb.mind(&["review", &sb.source_spec(), "--namespace", "jk"]);
    assert!(r.success, "review: {}\n{}", r.stdout, r.stderr);
    assert!(
        r.stdout.contains("[unguarded-reference]")
            && r.stdout.contains("workflow:jk:review-changes"),
        "a bare sibling name in a workflow's prompt must be reported: {}",
        r.stdout
    );
}

/// A `{{ns:}}` token in a workflow's body is a dependency edge: learning the
/// workflow brings the skill it names.
// spec: DEP-1 WF-25
#[test]
fn a_token_in_a_workflow_body_is_a_dependency_edge() {
    let sb = Sandbox::new();
    sb.write_and_commit(
        "workflows/review-changes.js",
        "export const meta = {\n  name: 'review-changes',\n  description: 'Review changed files',\n}\n\
         agent(`run {{ns:review}} on the diff`)\n",
    );
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    let r = sb.mind(&["learn", "workflow:review-changes", "--yes"]);
    assert!(r.success, "learn: {}\n{}", r.stdout, r.stderr);
    assert!(
        sb.claude_home.join("skills/review").exists(),
        "the token's referent must come with the closure: {}\n{}",
        r.stdout,
        r.stderr
    );
}

/// The same edge from a workflow past a lowered metadata cap: the dependency
/// scan reads the whole file, like install does (DSC-90), so mind's own cap on
/// the `meta` read (WF-55) must not drop the edge.
// spec: DEP-1 WF-55
#[test]
fn an_over_cap_workflows_token_is_still_a_dependency_edge() {
    let sb = Sandbox::new();
    let body = format!(
        "{}agent(`run {{{{ns:review}}}} on the diff`)\n",
        padded_js("review-changes")
    );
    sb.write_and_commit("workflows/review-changes.js", &body);
    let spec = sb.source_spec();
    let r = sb.mind_bounded(&[
        "meld",
        &spec,
        "--register-only",
        "--max-metadata-size",
        "2KiB",
    ]);
    assert!(r.success, "meld: {}\n{}", r.stdout, r.stderr);
    let r = sb.mind_bounded(&[
        "learn",
        "workflow:review-changes",
        "--yes",
        "--max-metadata-size",
        "2KiB",
    ]);
    assert!(r.success, "learn: {}\n{}", r.stdout, r.stderr);
    assert!(
        r.stderr.contains("over mind's own 2 KiB metadata read cap"),
        "the fixture must really be over the cap: {}",
        r.stderr
    );
    assert!(
        sb.claude_home.join("skills/review").exists(),
        "an over-cap workflow's token must still pull its referent: {}\n{}",
        r.stdout,
        r.stderr
    );
}

/// An UNMANAGED lobe workflow claims its harness name like any other: `learn`
/// warns once about the shared name, naming the unmanaged file as one of the
/// others (never as the subject), and `recall <item>` (text and `--json`)
/// reports it too. The item still installs.
// spec: WF-61 WF-29
#[test]
fn an_unmanaged_workflow_is_a_collision_claimant() {
    let sb = Sandbox::new();
    write(
        &sb.claude_home.join("workflows/hand.js"),
        "export const meta = { name: 'deploy', description: 'Hand-written deploy' }\n",
    );
    sb.write_and_commit(
        "workflows/deploy.js",
        "export const meta = { name: 'deploy', description: 'Deploy it' }\n",
    );
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    let r = sb.mind(&["learn", "workflow:deploy", "--yes"]);
    assert!(r.success, "learn: {}\n{}", r.stdout, r.stderr);
    assert!(
        sb.link("deploy.js").symlink_metadata().is_ok(),
        "the item still installs"
    );
    let warnings: Vec<&str> = r
        .stderr
        .lines()
        .filter(|l| l.contains("workflow:hand (unmanaged)"))
        .collect();
    assert_eq!(
        warnings.len(),
        1,
        "exactly one collision warning names the unmanaged claimant: {}",
        r.stderr
    );
    assert!(
        warnings[0].starts_with("warning: workflow:deploy:")
            && warnings[0].contains("harness name 'deploy'"),
        "the installed item is the subject: {}",
        r.stderr
    );
    assert!(
        !r.stderr.contains("warning: workflow:hand"),
        "an unmanaged claimant is never the subject: {}",
        r.stderr
    );

    let text = sb.mind(&["recall", "workflow:deploy"]);
    assert!(text.success, "recall: {}\n{}", text.stdout, text.stderr);
    assert!(
        text.stdout.contains("workflow:hand (unmanaged)"),
        "recall <item> must report the unmanaged claimant: {}",
        text.stdout
    );
    let json = sb.mind(&["recall", "workflow:deploy", "--json"]);
    assert!(
        json.success,
        "recall --json: {}\n{}",
        json.stdout, json.stderr
    );
    let doc: serde_json::Value = serde_json::from_str(json.stdout.trim()).expect("one document");
    let findings = doc["workflow_findings"].as_array().expect("findings array");
    assert!(
        findings.iter().any(|f| f
            .as_str()
            .is_some_and(|s| s.contains("workflow:hand (unmanaged)"))),
        "the --json findings carry it too: {doc}"
    );
}
