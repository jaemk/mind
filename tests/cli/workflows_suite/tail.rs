use super::*;

/// `--json` carries a workflow's `description` unchanged and its `whenToUse`
/// as a separate `when_to_use` key, in `probe --json` and `recall --json`
/// (list and item). Other kinds never carry the key. The joined form stays
/// human output (`probe --no-tui`).
// spec: WF-62 WF-51
#[test]
fn json_carries_when_to_use_separately_from_the_description() {
    let sb = Sandbox::new();
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );

    let r = sb.mind(&["probe", "--no-tui", "--json"]);
    assert!(r.success, "probe --json: {}\n{}", r.stdout, r.stderr);
    let doc: serde_json::Value = serde_json::from_str(r.stdout.trim()).expect("one document");
    let rows = doc["items"].as_array().expect("items array");
    let wf = rows
        .iter()
        .find(|row| row["kind"] == "workflow" && row["name"] == "review-changes")
        .unwrap_or_else(|| panic!("a workflow row: {doc}"));
    assert_eq!(wf["description"], "Review changed files", "{wf}");
    assert_eq!(wf["when_to_use"], "before opening a PR", "{wf}");
    let skill = rows
        .iter()
        .find(|row| row["kind"] == "skill" && row["name"] == "review")
        .unwrap_or_else(|| panic!("a skill row: {doc}"));
    assert!(
        skill.get("when_to_use").is_none(),
        "a skill has no key: {skill}"
    );

    let human = sb.mind(&["probe", "--no-tui"]);
    assert!(
        human
            .stdout
            .contains("Review changed files - before opening a PR"),
        "human output keeps the join: {}",
        human.stdout
    );

    assert!(
        sb.mind(&["learn", "workflow:review-changes", "--yes"])
            .success
    );
    assert!(sb.mind(&["learn", "skill:review", "--yes"]).success);

    let r = sb.mind(&["recall", "workflow:review-changes", "--json"]);
    assert!(r.success, "recall item --json: {}\n{}", r.stdout, r.stderr);
    let doc: serde_json::Value = serde_json::from_str(r.stdout.trim()).expect("one document");
    assert_eq!(doc["description"], "Review changed files", "{doc}");
    assert_eq!(doc["when_to_use"], "before opening a PR", "{doc}");
    let r = sb.mind(&["recall", "skill:review", "--json"]);
    let doc: serde_json::Value = serde_json::from_str(r.stdout.trim()).expect("one document");
    assert!(
        doc.get("when_to_use").is_none(),
        "a skill has no key: {doc}"
    );

    let r = sb.mind(&["recall", "--json"]);
    assert!(r.success, "recall --json: {}\n{}", r.stdout, r.stderr);
    let doc: serde_json::Value = serde_json::from_str(r.stdout.trim()).expect("one document");
    let rows: Vec<&serde_json::Value> = doc["items"]
        .as_array()
        .expect("sources array")
        .iter()
        .flat_map(|s| s["items"].as_array().expect("item rows").iter())
        .collect();
    let wf = rows
        .iter()
        .find(|row| row["key"] == "workflow:review-changes")
        .unwrap_or_else(|| panic!("a workflow row: {doc}"));
    assert_eq!(wf["when_to_use"], "before opening a PR", "{wf}");
    let skill = rows
        .iter()
        .find(|row| row["key"] == "skill:review")
        .unwrap_or_else(|| panic!("a skill row: {doc}"));
    assert!(
        skill.get("when_to_use").is_none(),
        "a skill has no key: {skill}"
    );
}

/// `recall <item>` reports why the harness would not load an installed
/// workflow, the same WF-30 reasons `learn` warns with, in the text view and
/// the `--json` findings: a `meta` missing its description, and an empty store
/// copy (which mind reads fine and finds no `meta` in). A store copy mind
/// cannot read at all stays finding-free (see
/// `recall_of_a_workflow_whose_store_copy_is_unreadable_reports_no_harness_name`).
// spec: WF-30 WF-60
#[test]
fn recall_reports_why_the_harness_will_not_load_an_installed_workflow() {
    let sb = Sandbox::new();
    sb.write_and_commit(
        "workflows/bare.js",
        "export const meta = { name: 'bare' }\n",
    );
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    assert!(sb.mind(&["learn", "workflow:bare", "--yes"]).success);

    let text = sb.mind(&["recall", "workflow:bare"]);
    assert!(text.success, "recall: {}\n{}", text.stdout, text.stderr);
    assert!(
        text.stdout.lines().any(|l| l.contains("harness")
            && l.contains("the harness will not load this workflow")
            && l.contains("`meta.description` is missing")),
        "the text view must print the unloadable reason: {}",
        text.stdout
    );
    let json = sb.mind(&["recall", "workflow:bare", "--json"]);
    let doc: serde_json::Value = serde_json::from_str(json.stdout.trim()).expect("one document");
    let findings: Vec<&str> = doc["workflow_findings"]
        .as_array()
        .expect("findings array")
        .iter()
        .filter_map(|f| f.as_str())
        .collect();
    assert!(
        findings
            .iter()
            .any(|f| f.contains("`meta.description` is missing")),
        "the --json findings carry it: {doc}"
    );

    // An empty store copy is readable and declares nothing.
    assert!(
        sb.mind(&["learn", "workflow:review-changes", "--yes"])
            .success
    );
    std::fs::write(sb.mind_home.join("store/workflow/review-changes"), "").unwrap();
    let json = sb.mind(&["recall", "workflow:review-changes", "--json"]);
    assert!(
        json.success,
        "recall --json: {}\n{}",
        json.stdout, json.stderr
    );
    let doc: serde_json::Value = serde_json::from_str(json.stdout.trim()).expect("one document");
    assert!(doc["harness_name"].is_null(), "{doc}");
    assert!(
        doc["workflow_findings"]
            .as_array()
            .expect("findings array")
            .iter()
            .any(|f| f
                .as_str()
                .is_some_and(|s| s.contains("mind read no `name`"))),
        "an empty store copy is a WF-30 finding: {doc}"
    );
}
