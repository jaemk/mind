use super::*;

/// A `meta.name` that differs from the item's effective name is reported at
/// `learn` and by `review`, and stays visible in the `recall <item>` detail.
#[test]
fn a_diverging_meta_name_is_reported_at_learn_review_and_recall() {
    // spec: WF-24
    let sb = Sandbox::new();
    // The file stem is `review-changes`; the harness will answer to `deploy`.
    sb.write_and_commit(
        "workflows/review-changes.js",
        "export const meta = {\n  name: 'deploy',\n  description: 'Review changed files',\n}\n",
    );

    let r = sb.mind(&["review", &sb.source_spec()]);
    assert!(r.success, "review: {}\n{}", r.stdout, r.stderr);
    assert!(
        r.stdout.contains("[workflow-name]")
            && r.stdout.contains("resolves it as 'deploy'")
            && r.stdout.contains("not 'review-changes'"),
        "review must report the divergence: {}",
        r.stdout
    );

    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    let r = sb.mind(&["learn", "workflow:review-changes"]);
    assert!(r.success, "learn: {}\n{}", r.stdout, r.stderr);
    assert!(
        r.stderr.contains("resolves it as 'deploy'"),
        "learn must warn about the divergence: {}",
        r.stderr
    );

    let r = sb.mind(&["recall", "workflow:review-changes"]);
    assert!(r.success, "recall: {}\n{}", r.stdout, r.stderr);
    assert!(
        r.stdout.contains("resolves it as 'deploy'"),
        "the detail view must keep reporting it: {}",
        r.stdout
    );

    // spec: WF-24 -- absent from the listing and from introspect, where it would
    // be unactionable noise.
    let r = sb.mind(&["recall"]);
    assert!(r.success, "recall: {}\n{}", r.stdout, r.stderr);
    assert!(
        !r.stdout.contains("resolves it as"),
        "the listing must stay quiet: {}",
        r.stdout
    );
    let r = sb.mind(&["introspect"]);
    assert!(
        !r.stdout.contains("resolves it as") && !r.stderr.contains("resolves it as"),
        "introspect must stay quiet: {}\n{}",
        r.stdout,
        r.stderr
    );
}

/// A prefixed source whose `meta.name` is tokenized does NOT diverge: the token
/// expands to the effective name, which is the whole point of WF-23.
#[test]
fn a_tokenized_meta_name_draws_no_divergence_warning() {
    // spec: WF-23 WF-24
    let sb = Sandbox::new();
    sb.write_and_commit(
        "workflows/review-changes.js",
        "export const meta = {\n  name: '{{ns:review-changes}}',\n  description: 'Review changed files',\n}\n",
    );
    let r = sb.mind(&["review", &sb.source_spec(), "--namespace", "jk"]);
    assert!(r.success, "review: {}\n{}", r.stdout, r.stderr);
    assert!(
        !r.stdout.contains("[workflow-name]"),
        "a tokenized meta.name matches the prefixed effective name: {}",
        r.stdout
    );

    assert!(
        sb.mind(&[
            "meld",
            &sb.source_spec(),
            "--namespace",
            "jk",
            "--register-only"
        ])
        .success
    );
    let r = sb.mind(&["learn", "workflow:jk:review-changes"]);
    assert!(r.success, "learn: {}\n{}", r.stdout, r.stderr);
    assert!(
        !r.stderr.contains("resolves it as"),
        "learn must stay quiet: {}",
        r.stderr
    );
}

/// The divergence warning's remedy is FOLLOWABLE: writing the exact
/// `{{ns:<name>}}` token it prints into `meta.name` clears the warning and the
/// install succeeds.
///
/// The remedy has to name the BARE name. Under a prefix, `{{ns:}}` resolves
/// only against bare sibling names (NS-11), so a `{{ns:jk:review-changes}}`
/// token names no sibling and install aborts with a hard `bad-reference`
/// (NS-12) -- mind's own advice would have traded an advisory warning for a
/// failed install. This test takes the token straight out of the message rather
/// than restating it, so it cannot pass against a message that suggests
/// something else.
// spec: WF-24 WF-23 NS-11
#[test]
fn the_divergence_remedy_token_is_one_that_actually_installs() {
    let sb = Sandbox::new();
    // A literal `meta.name` under a prefix: the item installs as
    // `jk:review-changes` and the harness answers to `review-changes`.
    sb.write_and_commit(
        "workflows/review-changes.js",
        "export const meta = {\n  name: 'review-changes',\n  description: 'Review changed files',\n}\n",
    );

    let r = sb.mind(&["review", &sb.source_spec(), "--namespace", "jk"]);
    assert!(r.success, "review: {}\n{}", r.stdout, r.stderr);
    let finding = r
        .stdout
        .lines()
        .find(|l| l.contains("[workflow-name]"))
        .unwrap_or_else(|| panic!("review must report the divergence: {}", r.stdout))
        .to_string();
    assert!(
        finding.contains("resolves it as 'review-changes'")
            && finding.contains("not 'jk:review-changes'"),
        "the divergence names both spellings: {finding}"
    );

    // Pull the suggested token out of the message and write exactly that.
    let start = finding
        .find("{{ns:")
        .unwrap_or_else(|| panic!("the finding must suggest a token: {finding}"));
    let end = finding[start..]
        .find("}}")
        .map(|i| start + i + 2)
        .unwrap_or_else(|| panic!("the suggested token must be terminated: {finding}"));
    let token = &finding[start..end];
    assert_eq!(
        token, "{{ns:review-changes}}",
        "the remedy must name the BARE name, the only spelling `{{{{ns:}}}}` resolves: {finding}"
    );
    sb.write_and_commit(
        "workflows/review-changes.js",
        &format!(
            "export const meta = {{\n  name: '{token}',\n  description: 'Review changed files',\n}}\n"
        ),
    );

    // The advice taken: review is quiet and the install succeeds.
    let r = sb.mind(&["review", &sb.source_spec(), "--namespace", "jk"]);
    assert!(
        r.success,
        "review after the fix: {}\n{}",
        r.stdout, r.stderr
    );
    assert!(
        !r.stdout.contains("[workflow-name]"),
        "following the advice must clear the divergence: {}",
        r.stdout
    );
    assert!(
        !r.stdout.contains("bad-reference") && !r.stderr.contains("bad-reference"),
        "the suggested token must resolve: {}\n{}",
        r.stdout,
        r.stderr
    );

    assert!(
        sb.mind(&[
            "meld",
            &sb.source_spec(),
            "--namespace",
            "jk",
            "--register-only"
        ])
        .success
    );
    let r = sb.mind(&["learn", "workflow:jk:review-changes"]);
    assert!(
        r.success,
        "the install must succeed with the suggested token: {}\n{}",
        r.stdout, r.stderr
    );
    assert!(
        !r.stderr.contains("resolves it as"),
        "and draw no divergence warning: {}",
        r.stderr
    );
    let installed = std::fs::read_to_string(sb.link("jk:review-changes.js")).unwrap();
    assert!(
        installed.contains("name: 'jk:review-changes'"),
        "the token expanded to the effective name: {installed}"
    );
}

/// A `meta.name` carrying an invisible code point is not a usable harness name:
/// it is reported as its own defect rather than silently accepted, and it draws
/// neither a divergence (which would read "resolves it as 'review', not
/// 'review'") nor a collision against the real `review`.
// spec: WF-58
#[test]
fn an_invisible_character_in_a_meta_name_is_reported_not_accepted() {
    let sb = Sandbox::new();
    // `deploy` is an ordinary workflow claiming `deploy`. `staging` carries a
    // zero-width space in its name, so it PRINTS as `deploy` too: accepted, it
    // would report a collision against a name that looks identical and a
    // divergence reading "resolves it as 'deploy', not 'staging'".
    sb.write_and_commit(
        "workflows/deploy.js",
        "export const meta = {\n  name: 'deploy',\n  description: 'Deploy it',\n}\n",
    );
    sb.write_and_commit(
        "workflows/staging.js",
        "export const meta = {\n  name: 'dep\u{200B}loy',\n  description: 'Deploy to staging',\n}\n",
    );

    let r = sb.mind(&["review", &sb.source_spec()]);
    assert!(r.success, "review: {}\n{}", r.stdout, r.stderr);
    let unloadable: Vec<&str> = r
        .stdout
        .lines()
        .filter(|l| l.contains("[workflow-unloadable]"))
        .collect();
    let joined = unloadable.join("\n");
    assert!(
        joined.contains("workflow:staging") && joined.contains("control or invisible character"),
        "an invisible character in `meta.name` must be reported: {}",
        r.stdout
    );
    assert!(
        !joined.contains("workflow:deploy:"),
        "the ordinary sibling draws nothing: {}",
        r.stdout
    );
    assert!(
        !r.stdout.contains("[workflow-name-collision]"),
        "an unusable name claims nothing, so it collides with nothing: {}",
        r.stdout
    );
    assert!(
        !r.stdout.contains("resolves it as"),
        "and draws no divergence, which would compare a name with itself: {}",
        r.stdout
    );

    // spec: WF-31 -- reported, never enforced: it still installs.
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    let r = sb.mind(&["learn", "workflow:staging"]);
    assert!(r.success, "learn: {}\n{}", r.stdout, r.stderr);
    assert!(
        r.stderr.contains("control or invisible character"),
        "learn warns on the same terms: {}",
        r.stderr
    );
    assert!(
        sb.link("staging.js").symlink_metadata().is_ok(),
        "the workflow installs anyway"
    );
}

/// The other side of WF-58: a `meta.name` written as a template literal
/// spanning lines carries a leading and trailing newline, which is a control
/// character the WF-58 test would flag if it ran before the trim. It must not:
/// the name mind uses is the trimmed one, so the workflow is loadable, agrees
/// with its file name, and draws no finding at all.
// spec: WF-58 WF-24
#[test]
fn a_meta_name_padded_by_a_multiline_template_is_usable_not_a_defect() {
    let sb = Sandbox::new();
    sb.write_and_commit(
        "workflows/release.js",
        "export const meta = {\n  name: `\n    release\n  `,\n  \
         description: 'Cut a release',\n}\n",
    );

    let r = sb.mind(&["review", &sb.source_spec()]);
    assert!(r.success, "review: {}\n{}", r.stdout, r.stderr);
    assert!(
        !r.stdout.contains("control or invisible character"),
        "padding is not a character defect: {}",
        r.stdout
    );
    assert!(
        !r.stdout.contains("[workflow-unloadable]"),
        "a padded name is a name: {}",
        r.stdout
    );
    assert!(
        !r.stdout.contains("resolves it as"),
        "the trimmed name is the item's own name, so nothing diverges: {}",
        r.stdout
    );

    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    let r = sb.mind(&["learn", "workflow:release"]);
    assert!(r.success, "learn: {}\n{}", r.stdout, r.stderr);
    assert!(
        !r.stderr.contains("control or invisible character")
            && !r.stderr.contains("resolves it as"),
        "learn warns about nothing either: {}",
        r.stderr
    );

    // And the name mind reports using is the trimmed one, not the padded text.
    let r = sb.mind(&["recall", "workflow:release", "--json"]);
    assert!(r.success, "recall --json: {}\n{}", r.stdout, r.stderr);
    let doc: serde_json::Value = serde_json::from_str(r.stdout.trim()).expect("one JSON document");
    assert_eq!(
        doc["harness_name"].as_str(),
        Some("release"),
        "the harness name is the trimmed one: {}",
        r.stdout
    );
    assert_eq!(
        doc["workflow_findings"].as_array().map(Vec::len),
        Some(0),
        "and there is nothing to report: {}",
        r.stdout
    );
}
