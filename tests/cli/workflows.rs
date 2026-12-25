//! The `workflow` item kind (spec/workflows.md).

use super::*;

/// The cost side of WF-25's unconditional grant, which docs/src/source-layout.md
/// now documents: a `{{ns:...}}`-shaped string anywhere in a workflow's `.js` is
/// expanded and VALIDATED like any other reference, so one naming no sibling
/// fails the install hard (`BadReference`, NS-12) instead of being the inert text
/// it would be in an unlisted non-markdown file. A `.js` has no frontmatter, so
/// there is no `expand:` key to omit and no way to opt the file back out.
///
/// The existing coverage for this stops at the `review` surface (which has no
/// installed copy and expands the file itself); this drives the real install, and
/// pins the transactional consequence too: a failed install leaves no store copy
/// and no link, and the source's other items still install afterward.
#[test]
fn a_workflows_unresolvable_token_fails_the_install_and_leaves_nothing() {
    // spec: WF-25 WF-27 NS-12 LIFE-1
    let sb = Sandbox::new();
    // Not a `meta.name` token, and not prose either: a template string in the
    // body, which is the "written with no intention of it being a token" case.
    sb.write_and_commit(
        "workflows/stray.js",
        "export const meta = {\n  name: 'stray',\n  description: 'Stray token',\n}\n\
         agent(`see {{ns:nonesuch}} for the format`)\n",
    );
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );

    let learn = sb.mind(&["learn", "workflow:stray", "--yes"]);
    assert!(
        !learn.success,
        "an unresolvable token in a workflow's .js must fail the install, not \
         install as literal text: {}\n{}",
        learn.stdout, learn.stderr
    );
    let all = format!("{}{}", learn.stdout, learn.stderr);
    assert!(
        all.contains("nonesuch"),
        "the failure must name the bad referent: {all}"
    );
    assert!(
        !sb.mind_home.join("store/workflow/stray").exists(),
        "a failed install must leave no store copy"
    );
    assert!(
        std::fs::symlink_metadata(sb.claude_home.join("workflows/stray.js")).is_err(),
        "and no link"
    );
    // The failure is confined to the offending item: the rest of the source is
    // unaffected, which is what makes the hard failure safe.
    let ok = sb.mind(&["learn", "skill:review", "--yes"]);
    assert!(
        ok.success,
        "a sibling item must still install after the refusal: {}\n{}",
        ok.stdout, ok.stderr
    );
}

#[test]
fn marketplace_plugin_workflow_installs_and_links() {
    // spec: WF-40 WF-42
    // A plugin's workflows/ maps to the workflow kind and rides the normal
    // store+symlink pipeline, linking under the plugin-name prefix (MKT-5). The
    // fixture's `meta.name` is the `{{ns:}}` token, so it expands at install to
    // exactly the `<plugin>:<name>` string the harness names a plugin workflow
    // (WF-42), and `learn` prints no WF-24 divergence warning.
    let sb = Sandbox::from_example("marketplace-plugin");
    let spec = sb.source_spec();
    assert!(sb.mind(&["meld", &spec, "--register-only"]).success);

    let probe = sb.mind(&["probe"]);
    assert!(
        probe.stdout.contains("workflow:acme-tools:deploy"),
        "the plugin workflow must appear in probe: {}",
        probe.stdout
    );

    let r = sb.mind(&["learn", "workflow:acme-tools:deploy"]);
    assert!(
        r.success,
        "learn workflow failed: {} {}",
        r.stdout, r.stderr
    );

    let link = sb.claude_home.join("workflows/acme-tools:deploy.js");
    assert!(
        std::fs::symlink_metadata(&link)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false),
        "the plugin workflow must be linked at workflows/acme-tools:deploy.js"
    );
    let body = std::fs::read_to_string(&link).expect("read the linked workflow");
    assert!(
        body.contains("name: 'acme-tools:deploy'"),
        "the token must expand to the harness's <plugin>:<meta.name> spelling: {body}"
    );
    assert!(
        !r.stderr.contains("the harness resolves it as"),
        "an expanded token agrees with the installed name, so no WF-24 \
         divergence warning: {}",
        r.stderr
    );
}

// spec: WF-41 MKT-26
// The fixture's `workflows` key lists `./workflows` and `./elsewhere/workflows`.
// The key replaces the default directory, so without the first of them `deploy`
// is not offered.
#[test]
fn a_plugin_manifest_lists_its_workflows() {
    let sb = Sandbox::from_example("marketplace-plugin");
    let r = sb.mind(&["meld", &sb.source_spec(), "--yes"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    for name in ["deploy", "release"] {
        let link = sb
            .claude_home
            .join(format!("workflows/acme-tools:{name}.js"));
        let body = std::fs::read_to_string(&link).expect("an installed workflow");
        assert!(
            body.contains(&format!("name: 'acme-tools:{name}'")),
            "{body}"
        );
    }

    sb.write_and_commit(
        ".claude-plugin/plugin.json",
        r#"{"name":"acme-tools","workflows":"./elsewhere/workflows"}"#,
    );
    let r = sb.mind(&["sync"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    let probe = sb.mind(&["probe", "--no-tui"]);
    assert!(
        probe.stdout.contains("workflow:acme-tools:release")
            && !probe.stdout.contains("workflow:acme-tools:deploy"),
        "{}",
        probe.stdout
    );
}
