use super::*;

/// One shared harness name is one warning, and its subject is an item the run
/// touched -- not whichever claimant happens to sort first. `alpha` is installed
/// by an earlier run and sorts before `zeta`; the run that installs `zeta` is the
/// one that has something to say, so the warning is about `zeta`.
// spec: WF-29 WF-59
#[test]
fn a_collision_warning_is_subjected_to_the_item_the_run_touched() {
    let sb = Sandbox::new();
    for name in ["alpha", "zeta"] {
        sb.write_and_commit(
            &format!("workflows/{name}.js"),
            &format!(
                "export const meta = {{\n  name: 'deploy',\n  \
                 description: 'Deploy from {name}',\n}}\n"
            ),
        );
    }
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );

    let first = sb.mind(&["learn", "workflow:alpha"]);
    assert!(
        first.success,
        "learn alpha: {}\n{}",
        first.stdout, first.stderr
    );
    assert!(
        !first.stderr.contains("harness name 'deploy'"),
        "one claimant is no collision: {}",
        first.stderr
    );

    let second = sb.mind(&["learn", "workflow:zeta"]);
    assert!(
        second.success,
        "learn zeta: {}\n{}",
        second.stdout, second.stderr
    );
    let lines: Vec<&str> = second
        .stderr
        .lines()
        .filter(|l| l.contains("harness name 'deploy'"))
        .collect();
    assert_eq!(lines.len(), 1, "one name, one warning: {lines:?}");
    assert!(
        lines[0].contains("warning: workflow:zeta:"),
        "the subject is the item this run installed, not the alphabetically first \
         claimant: {lines:?}"
    );
    assert!(
        lines[0].contains("workflow:alpha also claims"),
        "and the untouched claimant is named as the other: {lines:?}"
    );

    assert!(
        !lines[0].contains("workflow:zeta also"),
        "no claimant is ever reported against itself: {lines:?}"
    );

    // The other ordering: one run that touches BOTH claimants still warns once,
    // subjected to the first of them, and still lists only the other.
    let sb = Sandbox::new();
    for name in ["alpha", "zeta"] {
        sb.write_and_commit(
            &format!("workflows/{name}.js"),
            &format!(
                "export const meta = {{\n  name: 'deploy',\n  \
                 description: 'Deploy from {name}',\n}}\n"
            ),
        );
    }
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    let both = sb.mind(&["learn", "--all", "agents"]);
    assert!(both.success, "learn both: {}\n{}", both.stdout, both.stderr);
    let lines: Vec<&str> = both
        .stderr
        .lines()
        .filter(|l| l.contains("harness name 'deploy'"))
        .collect();
    assert_eq!(
        lines.len(),
        1,
        "one name is one warning however many of its claimants a run touched: {lines:?}"
    );
    assert!(
        lines[0].contains("warning: workflow:alpha:") && lines[0].contains("workflow:zeta also"),
        "the first claimant is the subject when the run touched both: {lines:?}"
    );
    assert!(
        !lines[0].contains("workflow:alpha also"),
        "and it is not listed among the others: {lines:?}"
    );
}

/// `recall <item> --json` carries the harness-facing name and the findings about
/// it, so a scripted consumer sees the divergence and the collision the text
/// view prints.
// spec: WF-60
#[test]
fn recall_json_carries_the_harness_name_and_its_findings() {
    let sb = Sandbox::new();
    // `deploy-staging` answers to `deploy` (a WF-24 divergence) and shares that
    // name with `deploy-prod` (a WF-29 collision).
    sb.write_and_commit(
        "workflows/deploy-staging.js",
        "export const meta = {\n  name: 'deploy',\n  description: 'Deploy to staging',\n}\n",
    );
    sb.write_and_commit(
        "workflows/deploy-prod.js",
        "export const meta = {\n  name: 'deploy',\n  description: 'Deploy to prod',\n}\n",
    );
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    assert!(sb.mind(&["learn", "workflow:deploy-staging"]).success);
    assert!(sb.mind(&["learn", "workflow:deploy-prod"]).success);

    let r = sb.mind(&["recall", "workflow:deploy-staging", "--json"]);
    assert!(r.success, "recall --json: {}\n{}", r.stdout, r.stderr);
    let doc: serde_json::Value = serde_json::from_str(r.stdout.trim())
        .unwrap_or_else(|e| panic!("stdout must be one JSON document: {e}\n{}", r.stdout));
    assert_eq!(
        doc["harness_name"].as_str(),
        Some("deploy"),
        "the document must carry the name the harness answers to: {}",
        r.stdout
    );
    let findings: Vec<&str> = doc["workflow_findings"]
        .as_array()
        .unwrap_or_else(|| panic!("workflow_findings must be an array: {}", r.stdout))
        .iter()
        .map(|f| f.as_str().expect("each finding is a string"))
        .collect();
    assert!(
        findings
            .iter()
            .any(|f| f.contains("resolves it as 'deploy'") && f.contains("not 'deploy-staging'")),
        "the WF-24 divergence must ride the document: {findings:?}"
    );
    assert!(
        findings
            .iter()
            .any(|f| f.contains("harness name 'deploy'") && f.contains("workflow:deploy-prod")),
        "so must the WF-29 collision: {findings:?}"
    );
    // The same strings the text view prints, so the two cannot drift.
    let text = sb.mind(&["recall", "workflow:deploy-staging"]);
    assert!(text.success, "recall: {}\n{}", text.stdout, text.stderr);
    for finding in &findings {
        assert!(
            text.stdout.contains(finding),
            "every JSON finding must be one the text view prints: {finding}\n{}",
            text.stdout
        );
    }

    // A non-workflow item's document is unchanged: the fields are the kind's.
    assert!(sb.mind(&["learn", "skill:review"]).success);
    let r = sb.mind(&["recall", "skill:review", "--json"]);
    assert!(r.success, "recall skill --json: {}\n{}", r.stdout, r.stderr);
    let doc: serde_json::Value = serde_json::from_str(r.stdout.trim()).expect("one JSON document");
    assert!(
        doc.get("harness_name").is_none() && doc.get("workflow_findings").is_none(),
        "only a workflow carries the workflow fields: {}",
        r.stdout
    );
}

/// `recall <item>` of a workflow whose store copy mind cannot read says nothing
/// about the harness rather than erroring: `harness_name` is null, the findings
/// are empty, and the text view prints no `harness` line. The read is the one
/// thing in the detail view that touches the file system, so a store copy
/// deleted by hand, replaced by a directory, or holding bytes that are not UTF-8
/// must not be able to fail the command that is meant to report on it.
///
/// WF-56 is not in play for any of these: mind's own cap is about a file too
/// large to read, not one it could not read at all, so no cap notice may appear.
/// An EMPTY store copy is not in this list: mind reads it fine and it declares
/// no `meta`, which is a WF-30 finding (see
/// `recall_reports_why_the_harness_will_not_load_an_installed_workflow`).
// spec: WF-60 WF-5 WF-56
#[test]
fn recall_of_a_workflow_whose_store_copy_is_unreadable_reports_no_harness_name() {
    for (what, break_it) in [("deleted", 0u8), ("a directory", 1), ("not UTF-8", 2)] {
        let sb = Sandbox::new();
        assert!(
            sb.mind(&["meld", &sb.source_spec(), "--register-only"])
                .success
        );
        assert!(sb.mind(&["learn", "workflow:review-changes"]).success);
        let store = sb.mind_home.join("store/workflow/review-changes");
        assert!(store.is_file(), "the store copy is a file to begin with");
        match break_it {
            0 => std::fs::remove_file(&store).unwrap(),
            1 => {
                std::fs::remove_file(&store).unwrap();
                std::fs::create_dir(&store).unwrap();
            }
            _ => std::fs::write(&store, [0xff, 0xfe, 0x00, 0x80]).unwrap(),
        }

        let r = sb.mind(&["recall", "workflow:review-changes", "--json"]);
        assert!(
            r.success,
            "recall --json with a {what} store copy must still succeed: {}\n{}",
            r.stdout, r.stderr
        );
        let doc: serde_json::Value = serde_json::from_str(r.stdout.trim())
            .unwrap_or_else(|e| panic!("one JSON document ({what}): {e}\n{}", r.stdout));
        assert!(
            doc["harness_name"].is_null(),
            "a {what} store copy yields no harness name: {}",
            r.stdout
        );
        assert_eq!(
            doc["workflow_findings"].as_array().map(Vec::len),
            Some(0),
            "and no findings, since mind knows nothing about the file ({what}): {}",
            r.stdout
        );
        assert!(
            !r.stdout.contains("max-metadata-size"),
            "an unreadable file is not an over-cap one ({what}): {}",
            r.stdout
        );

        let text = sb.mind(&["recall", "workflow:review-changes"]);
        assert!(
            text.success,
            "the text view too ({what}): {}\n{}",
            text.stdout, text.stderr
        );
        assert!(
            !text.stdout.contains("harness "),
            "nothing to say about the harness ({what}): {}",
            text.stdout
        );
    }
}

/// Two workflows whose `meta.name` agree are one workflow to the harness. mind
/// reports it at `learn`, in `review`, and in the `recall <item>` detail, and
/// installs both.
#[test]
fn two_workflows_sharing_a_meta_name_are_reported() {
    // spec: WF-29
    let sb = Sandbox::new();
    sb.write_and_commit(
        "workflows/deploy-staging.js",
        "export const meta = {\n  name: 'deploy',\n  description: 'Deploy to staging',\n}\n",
    );
    sb.write_and_commit(
        "workflows/deploy-prod.js",
        "export const meta = {\n  name: 'deploy',\n  description: 'Deploy to prod',\n}\n",
    );

    let r = sb.mind(&["review", &sb.source_spec()]);
    assert!(
        r.success,
        "a name collision is advisory, never a failure: {}\n{}",
        r.stdout, r.stderr
    );
    let findings: Vec<&str> = r
        .stdout
        .lines()
        .filter(|l| l.contains("[workflow-name-collision]"))
        .collect();
    // spec: WF-59 -- one shared name is ONE finding, naming the claimants.
    assert_eq!(
        findings.len(),
        1,
        "one finding for the one shared name: {:?}",
        findings
    );
    assert!(
        findings[0].contains("harness name 'deploy'"),
        "the finding names the shared harness name: {findings:?}"
    );
    assert!(
        findings[0].contains("workflow:deploy-prod")
            && findings[0].contains("workflow:deploy-staging"),
        "and names both claimants: {findings:?}"
    );

    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    let r = sb.mind(&["learn", "--all", "agents"]);
    assert!(r.success, "learn: {}\n{}", r.stdout, r.stderr);
    assert!(
        r.stderr.contains("harness name 'deploy'"),
        "learn must warn about the shared name: {}",
        r.stderr
    );
    // spec: WF-29 -- both install; nothing is blocked.
    assert!(sb.link("deploy-staging.js").symlink_metadata().is_ok());
    assert!(sb.link("deploy-prod.js").symlink_metadata().is_ok());

    let r = sb.mind(&["recall", "workflow:deploy-prod"]);
    assert!(r.success, "recall: {}\n{}", r.stdout, r.stderr);
    assert!(
        r.stdout.contains("workflow:deploy-staging"),
        "the detail view names the other claimant: {}",
        r.stdout
    );
}
