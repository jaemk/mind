use super::*;

#[test]
fn learn_url_installs_the_single_linked_skill() {
    // spec: LNK-6 LNK-7
    // `learn <url>` one-shots: registers the link instance and installs its
    // skill. Only the linked skill is offered/installed; the repo's other
    // skill is untouched.
    let sb = Sandbox::new();
    let r = sb.mind(&["learn", &sb.link("tree/main/skills/review")]);
    assert!(r.success, "learn <url> failed: {} {}", r.stdout, r.stderr);
    assert!(
        sb.claude_home.join("skills/review").exists(),
        "the linked skill must be installed"
    );
    assert!(
        !sb.claude_home.join("skills/extra").exists(),
        "the repo's other skill must NOT be installed"
    );
    assert_eq!(
        source_count(&sb),
        1,
        "exactly one source instance registered"
    );

    // The instance's catalog is exactly the linked skill (LNK-7).
    let probe = sb.mind(&["probe"]);
    assert!(
        probe.stdout.contains("skill:review") && !probe.stdout.contains("skill:extra"),
        "only the linked skill is offered: {}",
        probe.stdout
    );
}

#[test]
fn learn_url_again_is_an_up_to_date_noop() {
    // spec: LNK-6 LNK-4
    // Re-supplying an already-registered link re-enters the standard flow
    // (CLI-12/CLI-157): nothing re-clones, nothing errors.
    let sb = Sandbox::new();
    let url = sb.link("tree/main/skills/review");
    assert!(sb.mind(&["learn", &url]).success);
    let r = sb.mind(&["learn", &url]);
    assert!(r.success, "second learn <url> failed: {}", r.stderr);
    assert!(
        r.stdout.contains("already installed"),
        "second learn must be the up-to-date no-op: {}",
        r.stdout
    );
    assert_eq!(source_count(&sb), 1, "no duplicate instance registered");
}

#[test]
fn meld_url_registers_without_installing() {
    // spec: LNK-6
    // `meld <url> --register-only` follows the standard meld flow: the
    // instance registers and its skill is offered, not installed.
    let sb = Sandbox::new();
    let r = sb.mind(&[
        "meld",
        &sb.link("tree/main/skills/review"),
        "--register-only",
    ]);
    assert!(r.success, "meld <url> failed: {} {}", r.stdout, r.stderr);
    assert!(
        !sb.claude_home.join("skills/review").exists(),
        "--register-only must not install"
    );
    let probe = sb.mind(&["probe"]);
    assert!(
        probe.stdout.contains("skill:review"),
        "the linked skill must be offered: {}",
        probe.stdout
    );
}

#[test]
fn blob_link_to_skill_md_installs() {
    // spec: LNK-1
    // The blob form names the SKILL.md itself; the skill directory is its
    // parent.
    let sb = Sandbox::new();
    let r = sb.mind(&["learn", &sb.link("blob/main/skills/review/SKILL.md")]);
    assert!(r.success, "blob learn failed: {} {}", r.stdout, r.stderr);
    assert!(sb.claude_home.join("skills/review").exists());
}

#[test]
fn link_reaches_a_skill_the_marketplace_manifest_does_not_list() {
    // spec: LNK-7
    // The repo ships a marketplace.json that lists one plugin; the linked
    // skill is outside it. The link bypasses the manifest's authority.
    let sb = Sandbox::bare("mkt");
    sb.write_and_commit(
        ".claude-plugin/marketplace.json",
        r#"{"name":"Cat","plugins":[{"name":"kit","source":"./plugins/kit"}]}"#,
    );
    sb.write_and_commit(
        "plugins/kit/skills/foo/SKILL.md",
        "---\ndescription: listed\n---\n# foo\n",
    );
    sb.write_and_commit(
        "community/hidden/SKILL.md",
        "---\ndescription: unlisted\n---\n# hidden\n",
    );
    let r = sb.mind(&["learn", &sb.link("tree/main/community/hidden")]);
    assert!(r.success, "learn failed: {} {}", r.stdout, r.stderr);
    assert!(
        sb.claude_home.join("skills/hidden").exists(),
        "the unlisted skill must install via its link"
    );
    // The manifest's plugin was not melded as a side effect (LNK-8).
    assert_eq!(source_count(&sb), 1, "only the link instance registers");
}

#[test]
fn link_instances_and_a_plain_meld_coexist() {
    // spec: LNK-4 LNK-12
    // Two links into the same repo, plus the repo itself (namespaced to avoid
    // an item collision), are three distinct registered sources.
    let sb = Sandbox::new();
    assert!(
        sb.mind(&["learn", &sb.link("tree/main/skills/review")])
            .success
    );
    assert!(
        sb.mind(&["learn", &sb.link("tree/main/skills/extra")])
            .success
    );
    let spec = sb.source.to_string_lossy().into_owned();
    let r = sb.mind(&["meld", &spec, "--namespace", "full", "--register-only"]);
    assert!(r.success, "plain meld failed: {} {}", r.stdout, r.stderr);
    assert_eq!(source_count(&sb), 3, "instances and the repo are distinct");

    // recall --sources shows each instance under its #-suffixed identity.
    let sources = sb.mind(&["recall", "--sources"]);
    assert!(
        sources.stdout.contains("#skills/review") && sources.stdout.contains("#skills/extra"),
        "link identities must be visible: {}",
        sources.stdout
    );
}

#[test]
fn item_link_composes_with_a_consumer_alias() {
    // spec: STO-58 LNK-4 -- `--namespace` composes with an item link: the
    // instance identity is `host/owner/repo#<path>@<alias>` and its skill installs
    // under the prefix, coexisting with an unaliased link into the same path.
    let sb = Sandbox::new();
    assert!(
        sb.mind(&["learn", &sb.link("tree/main/skills/review")])
            .success,
        "bare link install"
    );
    assert!(
        sb.claude_home.join("skills/review").exists(),
        "unprefixed link skill installs"
    );

    let r = sb.mind(&[
        "meld",
        &sb.link("tree/main/skills/review"),
        "--namespace",
        "jk",
        "--yes",
    ]);
    assert!(r.success, "aliased link meld: {} {}", r.stdout, r.stderr);
    assert!(
        sb.claude_home.join("skills/jk:review").exists(),
        "aliased link installs its skill under the prefix"
    );
    assert!(
        sb.claude_home.join("skills/review").exists(),
        "the bare link's skill survives"
    );
    let sources = sb.mind(&["recall", "--sources"]).stdout;
    assert!(
        sources.contains("#skills/review@jk"),
        "the aliased link identity must be visible: {sources}"
    );
    assert_eq!(
        source_count(&sb),
        2,
        "the bare and aliased link instances coexist"
    );
}

#[test]
fn link_without_skill_md_is_an_error_and_registers_nothing() {
    // spec: LNK-7
    let sb = Sandbox::new();
    let r = sb.mind(&["learn", &sb.link("tree/main/skills/nope")]);
    assert!(!r.success, "a linkless path must fail: {}", r.stdout);
    assert!(
        r.stderr.contains("not a skill directory"),
        "the error must say the path is not a skill: {}",
        r.stderr
    );
    assert_eq!(source_count(&sb), 0, "nothing registered on failure");
}

#[test]
fn link_to_a_workflow_names_it_as_unsupported() {
    // spec: WF-6 LNK-20
    // A workflow's `.js` cannot be item-linked (the blob/tree form is
    // `.md`-only). The path is understood -- it names a real workflow file --
    // so the error must say so by name and point at the remedy, rather than
    // falling into the generic "not a skill directory" / "not under an
    // agents/, rules/, or commands/ directory" wording a merely-wrong path
    // gets.
    let sb = Sandbox::new();
    sb.write_and_commit(
        "workflows/deploy.js",
        "export const meta = { name: 'deploy', description: 'Deploy it' };\n",
    );
    let r = sb.mind(&["learn", &sb.link("tree/main/workflows/deploy.js")]);
    assert!(
        !r.success,
        "an item link to a workflow must fail: {}",
        r.stdout
    );
    assert!(
        r.stderr.contains("workflow"),
        "the error must name workflows as the unsupported kind: {}",
        r.stderr
    );
    assert!(
        r.stderr.contains("mind probe <name>"),
        "the error must say how to find the workflow's ref after melding: {}",
        r.stderr
    );
    assert!(
        r.stderr.contains("--add-root"),
        "the error must name --add-root for a workflow the inventory leaves out: {}",
        r.stderr
    );
    assert!(
        !r.stderr.contains("not a skill directory"),
        "must not fall into the skill-directory wording: {}",
        r.stderr
    );
    assert!(
        !r.stderr
            .contains("not under an agents/, rules/, or commands/ directory"),
        "must not fall into the LNK-21 unresolved-kind wording: {}",
        r.stderr
    );
    assert_eq!(source_count(&sb), 0, "nothing registered on failure");
}

#[test]
fn a_blob_link_to_a_workflow_fails_at_parse_not_at_scan() {
    // spec: LNK-3 LNK-20 WF-6
    // The `blob/` form of the same path never reaches the WF-6 message: a blob
    // URL must name a `.md` file, which `parse_link_tail` enforces before any
    // clone. The two errors are easy to conflate, and the distinction is
    // load-bearing -- the blob refusal costs no network and registers nothing,
    // while the tree refusal is a judgement about a path mind did fetch.
    let sb = Sandbox::new();
    sb.write_and_commit(
        "workflows/deploy.js",
        "export const meta = { name: 'deploy', description: 'Deploy it' };\n",
    );
    let r = sb.mind(&["learn", &sb.link("blob/main/workflows/deploy.js")]);
    assert!(!r.success, "a blob link to a `.js` must fail: {}", r.stdout);
    assert!(
        r.stderr.contains("a blob link must name a `.md` file"),
        "the blob form must fail the LNK-3 parse rule: {}",
        r.stderr
    );
    assert!(
        !r.stderr.contains("does not install a workflow"),
        "the blob form must NOT borrow the WF-6 wording -- it never gets far \
         enough to classify the path: {}",
        r.stderr
    );
    assert_eq!(source_count(&sb), 0, "nothing registered on failure");
}

#[test]
fn an_explicit_kind_on_a_workflow_shaped_link_is_a_mismatch() {
    // spec: LNK-21 WF-6
    // `--kind agent` cannot rescue a workflow-shaped link. The path is not
    // `.md`, so it takes the directory reading, where any explicit kind other
    // than `skill` is a mismatch -- the explicit kind is answered before the
    // WF-6 refusal, and both are refusals, so nothing installs either way.
    let sb = Sandbox::new();
    sb.write_and_commit(
        "workflows/deploy.js",
        "export const meta = { name: 'deploy', description: 'Deploy it' };\n",
    );
    let r = sb.mind(&[
        "--json",
        "learn",
        &sb.link("tree/main/workflows/deploy.js"),
        "--kind",
        "agent",
    ]);
    assert!(
        !r.success,
        "`--kind agent` on a workflow path must fail: {}",
        r.stdout
    );
    let v: serde_json::Value = serde_json::from_str(r.stdout.trim())
        .unwrap_or_else(|e| panic!("stdout must be one JSON document: {e}\n{}", r.stdout));
    assert_eq!(
        v["error"]["kind"], "link-kind-mismatch",
        "the explicit kind is answered first, as a mismatch: {v}"
    );
    assert!(
        v["error"]["message"]
            .as_str()
            .is_some_and(|m| m.contains("agent")),
        "the error must name the kind that was asked for: {v}"
    );
    assert_eq!(source_count(&sb), 0, "nothing registered on failure");
    // And `--kind workflow` is not a way in either: `LinkKindArg` (the item-link
    // `--kind` flag's value set) is deliberately narrower than `KindArg` and
    // has no `Workflow` variant at all, so clap itself rejects the value
    // before mind ever classifies the path.
    let wf = sb.mind(&[
        "learn",
        &sb.link("tree/main/workflows/deploy.js"),
        "--kind",
        "workflow",
    ]);
    assert!(
        !wf.success,
        "`--kind workflow` must not open a path WF-6 closes: {}",
        wf.stdout
    );
    assert!(
        wf.stderr.contains("invalid value 'workflow'"),
        "clap must reject `workflow` as an invalid --kind value: {}",
        wf.stderr
    );
    assert!(
        wf.stderr.contains("agent") && wf.stderr.contains("rule") && wf.stderr.contains("command"),
        "clap's usage error must list the item-link kind's actual value set \
         (agent, rule, command -- no workflow): {}",
        wf.stderr
    );
    assert_eq!(source_count(&sb), 0, "nothing registered on failure");
}

#[test]
fn a_workflow_shaped_link_is_refused_by_shape_not_by_what_is_on_disk() {
    // spec: LNK-20 WF-6
    // The refusal is a judgement about the PATH (`workflows/` parent, or a
    // `.js` extension), so it holds for a file the repo does not have -- the
    // user gets the kind-specific remedy rather than a bare "not a skill
    // directory" that would send them looking for a typo.
    let sb = Sandbox::new();
    let absent = sb.mind(&["learn", &sb.link("tree/main/workflows/absent.js")]);
    assert!(!absent.success, "{}", absent.stdout);
    assert!(
        absent.stderr.contains("does not install a workflow"),
        "a workflow-shaped path that is not in the repo still gets the WF-6 \
         message: {}",
        absent.stderr
    );

    // A `.js` OUTSIDE `workflows/` is refused too, but as what it is: nothing
    // about `lib/util.js` says workflow, so the message must not call it one
    // (its remedy, `learn workflow:<name>`, would name no item at all).
    sb.write_and_commit("lib/util.js", "export const x = 1;\n");
    let stray = sb.mind(&["learn", &sb.link("tree/main/lib/util.js")]);
    assert!(!stray.success, "{}", stray.stdout);
    assert!(
        !stray.stderr.contains("workflow"),
        "a `.js` outside workflows/ must not be claimed to be a workflow: {}",
        stray.stderr
    );
    assert!(
        stray.stderr.contains("meld the repo instead"),
        "the remedy is to meld the repo: {}",
        stray.stderr
    );
    assert!(
        stray
            .stderr
            .contains("is a JavaScript file, and mind does not install one by item link"),
        "it is refused as a JavaScript file the link form does not take: {}",
        stray.stderr
    );
    assert_eq!(source_count(&sb), 0, "nothing registered on failure");
}

#[test]
fn the_two_js_link_refusals_carry_distinct_json_kinds() {
    // spec: LNK-20 WF-6
    // The distinction is only useful if a machine consumer can act on it: one
    // path names a kind mind deliberately does not install by link, the other
    // names a file the link form does not take at all. Same exit, different
    // slug, and neither may collapse into the generic `link-not-a-skill`.
    let sb = Sandbox::new();
    sb.write_and_commit(
        "workflows/deploy.js",
        "export const meta = { name: 'deploy', description: 'Deploy it' };\n",
    );
    sb.write_and_commit("lib/util.js", "export const x = 1;\n");

    let wf = sb.mind(&["--json", "learn", &sb.link("tree/main/workflows/deploy.js")]);
    assert!(!wf.success, "{}", wf.stdout);
    let wf_v: serde_json::Value = serde_json::from_str(wf.stdout.trim())
        .unwrap_or_else(|e| panic!("stdout must be one JSON document: {e}\n{}", wf.stdout));
    assert_eq!(
        wf_v["error"]["kind"], "link-kind-not-supported",
        "a workflow link must carry its own kind slug: {wf_v}"
    );

    let stray = sb.mind(&["--json", "learn", &sb.link("tree/main/lib/util.js")]);
    assert!(!stray.success, "{}", stray.stdout);
    let stray_v: serde_json::Value = serde_json::from_str(stray.stdout.trim())
        .unwrap_or_else(|e| panic!("stdout must be one JSON document: {e}\n{}", stray.stdout));
    assert_eq!(
        stray_v["error"]["kind"], "link-not-linkable-file",
        "a stray `.js` must carry its own kind slug: {stray_v}"
    );
    assert_eq!(source_count(&sb), 0, "nothing registered on failure");
}

/// A dry run of a link that is not melded reads the item from a throwaway
/// clone: nothing is registered, no hook runs, and the clone is gone after.
#[test]
fn a_dry_run_of_an_unmelded_link_registers_nothing() {
    // spec: LNK-25 CLI-32
    let sb = Sandbox::new();
    let marker = sb.base.join("hook-ran");
    sb.write_and_commit(
        "mind.toml",
        &format!(
            "[[hooks]]\nname = \"setup\"\nevent = \"install\"\nrun = \"touch {}\"\n",
            marker.display()
        ),
    );
    let url = sb.link("tree/main/skills/review");
    let r = sb.mind(&["learn", &url, "--dry-run", "--accept-hooks=install"]);
    assert!(r.success, "dry run failed: {} {}", r.stdout, r.stderr);
    assert!(
        r.stdout.contains("would meld")
            && r.stdout.contains("would learn 1 item(s)")
            && r.stdout.contains("skill:review"),
        "{}",
        r.stdout
    );
    let json = sb.mind(&["learn", &url, "--dry-run", "--json"]);
    let doc: serde_json::Value = serde_json::from_str(&json.stdout).expect("json");
    assert_eq!(doc["outcome"], "dry-run", "{doc}");
    assert_eq!(doc["installed"], serde_json::json!(["skill:review"]));
    assert_eq!(
        doc["target"],
        format!("{}#*", sb.link_name("skills/review"))
    );

    assert_eq!(source_count(&sb), 0, "nothing may be registered");
    assert!(!marker.exists(), "no hook may run");
    assert!(!sb.claude_home.join("skills/review").exists());
    let left: Vec<_> = std::fs::read_dir(sb.mind_home.join(".tmp"))
        .map(|d| d.flatten().map(|e| e.file_name()).collect())
        .unwrap_or_default();
    assert!(left.is_empty(), "the throwaway clone is left: {left:?}");

    // What the real run would refuse, the preview refuses.
    let missing = sb.mind(&["learn", &sb.link("tree/main/skills/nope"), "--dry-run"]);
    assert!(!missing.success);
    assert!(missing.stderr.contains("SKILL.md"), "{}", missing.stderr);

    assert!(sb.mind(&["learn", &url]).success);
    assert!(sb.claude_home.join("skills/review").exists());
}
