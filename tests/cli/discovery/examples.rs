use super::*;

#[test]
fn example_starter_convention_discovery() {
    // spec: DSC-10, DSC-11, DSC-12, DSC-20, CLI-85, WF-1
    // The starter example ships no mind.toml: items are found by convention and
    // their descriptions come from each item's frontmatter (a workflow's from
    // its `meta` object instead, WF-4).
    let sb = Sandbox::from_example("starter");
    let meld = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(meld.success, "{}", meld.stderr);

    // probe falls back to the listing on a non-TTY (piped) stdout; the
    // convention items appear with their kinds.
    let probe = sb.mind(&["probe"]);
    assert!(probe.success, "{}", probe.stderr);
    assert!(probe.stdout.contains("skill:greet"), "{}", probe.stdout);
    assert!(probe.stdout.contains("agent:scribe"), "{}", probe.stdout);
    assert!(probe.stdout.contains("rule:tone"), "{}", probe.stdout);
    assert!(probe.stdout.contains("workflow:hello"), "{}", probe.stdout);

    // A query that matches only a description (CLI-85): "plain" is in tone's
    // frontmatter description, not its name.
    let by_desc = sb.mind(&["probe", "plain"]);
    assert!(by_desc.success, "{}", by_desc.stderr);
    assert!(by_desc.stdout.contains("rule:tone"), "{}", by_desc.stdout);
    assert!(
        !by_desc.stdout.contains("agent:scribe"),
        "a description-only match should not list unrelated items: {}",
        by_desc.stdout
    );

    // Installing a convention item links it from the store.
    assert!(sb.mind(&["learn", "greet"]).success);
    assert!(
        sb.mind_home.join("store/skill/greet/SKILL.md").exists(),
        "greet should be copied into the store"
    );

    // spec: WF-1, WF-10 -- a workflow discovered by convention (workflows/hello.js)
    // installs to the store and links into the agent home like any other kind.
    let learn_wf = sb.mind(&["learn", "hello"]);
    assert!(learn_wf.success, "{}\n{}", learn_wf.stdout, learn_wf.stderr);
    assert!(
        sb.mind_home.join("store/workflow/hello").exists(),
        "hello workflow should be copied into the store"
    );
    let wf_link = sb.claude_home.join("workflows/hello.js");
    assert!(
        std::fs::symlink_metadata(&wf_link)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false),
        "hello workflow must be linked at workflows/hello.js: {:?}",
        wf_link
    );
}

#[test]
fn root_mindfile_exposes_hello() {
    // spec: DSC-1, DSC-50
    // The repo-root mind.toml sets roots = ["examples/hello"], so melding the
    // mind repo itself discovers the hello-mind skill by convention under that
    // root, and `mind learn hello-mind` links it into the agent home. Guards
    // the landing-page command `mind meld jaemk/mind`.
    // spec: DSC-35, DSC-54, DSC-58
    // The root mind.toml curates two skill libraries via [discover].sources
    // (substituted with local stand-ins by the fixture to stay offline). Melding
    // registers the whole chain register-only (install = false) while the repo's
    // own hello-mind item is still discovered by convention and installable.
    let sb = Sandbox::from_root_mindfile();
    let meld = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(meld.success, "{}", meld.stderr);

    let probe = sb.mind(&["probe"]);
    assert!(probe.success, "{}", probe.stderr);
    assert!(
        probe.stdout.contains("skill:hello-mind"),
        "{}",
        probe.stdout
    );

    // DSC-54/DSC-58: the curated nested sources are registered (browsable) but
    // their items are NOT installed by default (install = false).
    let sources = sb.mind(&["recall", "--sources"]);
    assert!(sources.success, "{}", sources.stderr);
    assert!(
        sources.stdout.contains("anthropics-skills")
            && sources.stdout.contains("awesome-claude-skills"),
        "both curated sources must be registered: {}",
        sources.stdout
    );
    assert!(
        probe.stdout.contains("skill:astand"),
        "the curated stand-in's item must be available to browse: {}",
        probe.stdout
    );
    assert!(
        !sb.claude_home.join("skills/astand").exists(),
        "a register-only curated item must NOT be installed on meld"
    );

    let learn = sb.mind(&["learn", "hello-mind"]);
    assert!(learn.success, "{}", learn.stderr);
    assert!(
        sb.mind_home
            .join("store/skill/hello-mind/SKILL.md")
            .exists(),
        "hello-mind should be copied into the store"
    );
    assert!(
        sb.claude_home.join("skills/hello-mind").exists(),
        "hello-mind should be linked into the agent home"
    );
}

#[test]
fn example_monorepo_roots_discovery() {
    // spec: DSC-50, DSC-53
    // The monorepo example sets [source].roots, so convention discovery scans the
    // per-package subtrees and unions the results.
    let sb = Sandbox::from_example("monorepo");
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    let probe = sb.mind(&["probe"]);
    assert!(probe.success, "{}", probe.stderr);
    assert!(
        probe.stdout.contains("skill:deploy"),
        "found under packages/web: {}",
        probe.stdout
    );
    assert!(
        probe.stdout.contains("agent:release"),
        "found under packages/cli: {}",
        probe.stdout
    );
}

#[test]
fn example_explicit_inventory_offers_only_listed() {
    // spec: DSC-3
    // The explicit example declares a [[items]] inventory, which is authoritative:
    // convention is off and a shipped-but-unlisted file is not offered.
    let sb = Sandbox::from_example("explicit");
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    let probe = sb.mind(&["probe"]);
    assert!(probe.success, "{}", probe.stderr);
    assert!(probe.stdout.contains("rule:style"), "{}", probe.stdout);
    assert!(probe.stdout.contains("skill:scan"), "{}", probe.stdout);
    assert!(
        !probe.stdout.contains("internal"),
        "an unlisted file is not offered: {}",
        probe.stdout
    );
}

#[test]
fn example_discover_kind_globs() {
    // spec: DSC-33, DSC-37
    // The discover example declares an authoritative [discover] with per-kind
    // include/exclude globs. A skill glob ends at SKILL.md (item = parent dir)
    // and an agent glob matches the .md (item = stem) (DSC-33); an exclude glob
    // drops a matched path (DSC-37). Convention scanning is off, so only the two
    // glob-matched items are offered.
    let sb = Sandbox::from_example("discover");
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    let probe = sb.mind(&["probe"]);
    assert!(probe.success, "{}", probe.stderr);
    assert!(
        probe.stdout.contains("skill:alpha"),
        "skill glob matches packages/a/skills/alpha/SKILL.md, item = parent dir (DSC-33): {}",
        probe.stdout
    );
    assert!(
        probe.stdout.contains("agent:beta"),
        "agent glob matches packages/b/agents/beta.md, item = stem (DSC-33): {}",
        probe.stdout
    );
    assert!(
        !probe.stdout.contains("secret"),
        "internal/skills/secret/SKILL.md is dropped by the exclude glob (DSC-37): {}",
        probe.stdout
    );
    // Exactly the two glob-matched items: convention scanning stays off.
    assert_eq!(
        probe.stdout.matches("skill:").count() + probe.stdout.matches("agent:").count(),
        2,
        "only the two glob-matched items are discovered: {}",
        probe.stdout
    );
}

#[test]
fn example_super_source_validates() {
    // spec: DSC-38, DSC-39
    // The super-source example declares a [discover].sources registry. It
    // validates clean structurally (review does not clone the nested chain).
    let sb = Sandbox::new();
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/super-source");
    let r = sb.mind(&["review", dir.to_str().unwrap()]);
    assert!(
        r.success,
        "super-source example must validate clean:\nstdout: {}\nstderr: {}",
        r.stdout, r.stderr
    );
    assert!(
        r.stdout.contains("review: no issues found"),
        "the review must report a clean bill, not merely exit 0: {}",
        r.stdout
    );
}
