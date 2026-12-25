#![cfg(test)]

// spec: NS-2, NS-11, NS-12, NS-13, NS-14, NS-20, NS-21, NS-25
use super::*;
use crate::kind::ItemKind;
use std::path::Path;

fn sibs(names: &[&str]) -> HashSet<String> {
    names.iter().map(|s| s.to_string()).collect()
}

/// [`expand`] in a source that offers `skills` and `agents` under `prefix`; the
/// error is the name that failed.
fn expand_in(
    content: &str,
    prefix: Option<&str>,
    skills: &[&str],
    agents: &[&str],
) -> Result<String, String> {
    let of = |kind: ItemKind, names: &[&str]| -> Vec<Sibling> {
        names
            .iter()
            .map(|n| Sibling::fixture(kind, n, prefix))
            .collect()
    };
    let siblings =
        Siblings::new([of(ItemKind::Skill, skills), of(ItemKind::Agent, agents)].concat());
    expand(content, siblings.scope(None)).map_err(|(name, _)| name)
}

#[test]
fn prefixed_names_leaves_out_agents_no_other_kind_shares_a_name_with() {
    // spec: NS-42 NS-23
    let names = |prefix: Option<&str>| {
        let siblings = Siblings::new([
            Sibling::fixture(ItemKind::Agent, "a", prefix),
            Sibling::fixture(ItemKind::Agent, "b", prefix),
            Sibling::fixture(ItemKind::Skill, "b", prefix),
            Sibling::fixture(ItemKind::Rule, "c", prefix),
        ]);
        let scope = siblings.scope(None);
        (scope.names(), scope.prefixed_names())
    };
    assert_eq!(
        names(Some("jk")),
        (sibs(&["a", "b", "c"]), sibs(&["b", "c"]))
    );
    // Without a prefix every name is written as it is.
    assert_eq!(names(None), (sibs(&["a", "b", "c"]), sibs(&[])));
}

#[test]
fn a_store_only_item_is_no_name_to_wrap_and_does_not_prefix_an_agents() {
    // spec: NS-20 NS-42 CLI-138 INIT-5
    let siblings = Siblings::new([
        Sibling::fixture(ItemKind::Tool, "detect", Some("jk")),
        Sibling::fixture(ItemKind::Resource, "data", Some("jk")),
        Sibling::fixture(ItemKind::Tool, "dev", Some("jk")),
        Sibling::fixture(ItemKind::Agent, "dev", Some("jk")),
        Sibling::fixture(ItemKind::Tool, "review", Some("jk")),
        Sibling::fixture(ItemKind::Skill, "review", Some("jk")),
    ]);
    let scope = siblings.scope(None);
    assert_eq!(scope.names(), sibs(&["dev", "review"]));
    assert_eq!(scope.prefixed_names(), sibs(&["review"]));
    assert_eq!(scope.ns_name("dev").as_deref(), Ok("dev"));
    assert_eq!(scope.ns_name("review").as_deref(), Ok("jk:review"));
    // A token an author wrote still expands, and is reported (CLI-192).
    assert_eq!(scope.ns_name("detect").as_deref(), Ok("jk:detect"));
}

/// A sibling skill `name` of `plugin`, which installs under the plugin's name.
fn plugin_skill(name: &str, plugin: Option<&str>) -> Sibling {
    Sibling {
        plugin: plugin.map(str::to_string),
        ..Sibling::fixture(ItemKind::Skill, name, plugin)
    }
}

#[test]
fn a_reference_names_the_item_of_its_own_plugin_first() {
    // spec: MKT-24
    use crate::error::BadRefReason::{AmbiguousPlugin, NoMatch};
    let siblings = Siblings::new([
        plugin_skill("setup", Some("a")),
        plugin_skill("setup", Some("b")),
        plugin_skill("only-a", Some("a")),
        plugin_skill("loose", None),
        plugin_skill("loose", Some("b")),
    ]);
    let ns = |plugin, name| siblings.scope(plugin).ns_name(name);
    // Its own plugin's item, whichever other plugin has the name.
    assert_eq!(ns(Some("a"), "setup").as_deref(), Ok("a:setup"));
    assert_eq!(ns(Some("b"), "setup").as_deref(), Ok("b:setup"));
    // Else the one of the only other plugin that has it, under its namespace.
    assert_eq!(ns(Some("b"), "only-a").as_deref(), Ok("a:only-a"));
    assert_eq!(ns(None, "only-a").as_deref(), Ok("a:only-a"));
    // Else it is ambiguous.
    assert_eq!(ns(Some("c"), "setup"), Err(AmbiguousPlugin));
    assert_eq!(ns(None, "setup"), Err(AmbiguousPlugin));
    // The items no plugin offers form a group of their own.
    assert_eq!(ns(None, "loose").as_deref(), Ok("loose"));
    assert_eq!(ns(Some("b"), "loose").as_deref(), Ok("b:loose"));
    assert_eq!(ns(Some("a"), "loose"), Err(AmbiguousPlugin));
    assert_eq!(ns(Some("a"), "nope"), Err(NoMatch));
    // A name that resolves to nothing is not one to wrap in a token.
    assert_eq!(
        siblings.scope(Some("c")).names(),
        sibs(&["only-a"]),
        "`setup` and `loose` are ambiguous here"
    );
}

#[test]
fn a_kind_qualifier_narrows_before_the_plugin_is_chosen() {
    // spec: MKT-24
    use crate::error::BadRefReason::{AmbiguousKind, NoMatch};
    let mut agent = plugin_skill("x", Some("b"));
    agent.kind = ItemKind::Agent;
    let mut rule = plugin_skill("x", Some("a"));
    rule.kind = ItemKind::Rule;
    let siblings = Siblings::new([plugin_skill("x", Some("a")), rule, agent]);
    let scope = siblings.scope(Some("a"));
    // Two kinds of its own plugin: a kind is needed, the other plugin's is not
    // a candidate.
    assert_eq!(scope.named("x", None).unwrap().len(), 2);
    assert_eq!(scope.one("x", None).unwrap_err(), AmbiguousKind);
    assert_eq!(
        scope.one("x", Some(ItemKind::Rule)).unwrap().kind,
        ItemKind::Rule
    );
    // Its own plugin has no agent `x`, so the qualified reference names b's.
    let one = scope.one("x", Some(ItemKind::Agent)).unwrap();
    assert_eq!(one.plugin.as_deref(), Some("b"));
    assert_eq!(scope.one("x", Some(ItemKind::Tool)).unwrap_err(), NoMatch);
}

#[test]
fn a_path_token_reaches_another_plugins_item_under_its_namespace() {
    // spec: MKT-24 TOOL-13
    let mut tool = plugin_skill("detect", Some("a"));
    tool.kind = ItemKind::Tool;
    tool.bin = Some("run.sh".into());
    let siblings = Siblings::new([
        tool,
        plugin_skill("setup", Some("a")),
        plugin_skill("setup", Some("b")),
    ]);
    let c = PathCtx {
        store_root: Path::new("/m/store"),
        home: None,
        prefix: &Some("b".to_string()),
        self_kind: ItemKind::Skill,
        self_name: "caller",
        scope: siblings.scope(Some("b")),
    };
    assert_eq!(
        expand_paths(
            "{{self}} {{tools:detect}} {{path:tool:detect}} {{path:setup}}",
            &c
        )
        .unwrap(),
        "/m/store/skill/b:caller /m/store/tool/a:detect/run.sh \
         /m/store/tool/a:detect /m/store/skill/b:setup"
    );
}

#[test]
fn apply_prefixes_or_passes_through() {
    // spec: NS-2
    assert_eq!(apply("review", &Some("jk".into())), "jk:review");
    assert_eq!(apply("review", &None), "review");
    // An empty prefix is "no prefix" (the override), not a leading colon.
    assert_eq!(apply("review", &Some(String::new())), "review");
}

#[test]
fn is_markdown_matches_every_recognized_extension_case_insensitively() {
    // spec: NS-53
    for name in [
        "SKILL.md",
        "notes.markdown",
        "notes.MARKDOWN",
        "notes.mdown",
        "notes.mkd",
        "notes.Md",
    ] {
        assert!(
            is_markdown(std::path::Path::new(name)),
            "{name} should be recognized as markdown"
        );
    }
    for name in [
        "run.sh",
        "TOOL",
        "lib.py",
        "notes.txt",
        "notes",
        "notes.mdx",
        // The extension is the LAST component, so one appearing mid-name is
        // not one: a generated script and a backup both stay non-markdown.
        "run.md.sh",
        "notes.md.bak",
        // A leading dot is a stem, not an extension (Rust's own rule), so a
        // dotfile named for a markdown extension is not markdown.
        ".md",
        ".markdown",
        // A path is judged by its file name, not by a directory component
        // that happens to carry the extension.
        "docs.md/run.sh",
    ] {
        assert!(
            !is_markdown(std::path::Path::new(name)),
            "{name} should not be recognized as markdown"
        );
    }
}

#[test]
fn expands_tokens_grants_a_workflow_on_its_kind_not_its_extension() {
    // spec: NS-53 WF-25 -- the gate is a markdown extension OR the
    // `workflow` kind. A workflow item IS one `.js` file, so the kind test
    // names exactly that file.
    let js = std::path::Path::new("review.js");
    assert!(
        expands_tokens(js, ItemKind::Workflow),
        "a workflow's own file expands whatever its extension"
    );
    // The store form carries no extension at all (install stages a
    // single-file item under its bare name), and the kind still grants it.
    assert!(expands_tokens(
        std::path::Path::new("review"),
        ItemKind::Workflow
    ));
    // Granted on the kind, not the extension: a `.js` bundled inside some
    // other item is ordinary code and stays closed.
    for kind in [
        ItemKind::Skill,
        ItemKind::Agent,
        ItemKind::Rule,
        ItemKind::Command,
        ItemKind::Tool,
    ] {
        assert!(
            !expands_tokens(js, kind),
            "{kind:?} must not expand tokens in a .js file"
        );
        assert!(
            expands_tokens(std::path::Path::new("SKILL.md"), kind),
            "{kind:?} still expands markdown"
        );
    }
}

#[test]
fn workflow_is_a_reserved_prefix() {
    // spec: WF-52 NS-29 -- appended to the permanent reserved list when the
    // kind landed, as `command` was.
    assert!(EXTRA_RESERVED.contains(&"workflow"));
    assert!(
        validate_prefix("workflow").is_err(),
        "a source may not take `workflow` as its namespace prefix"
    );
    // The plural directory name is not itself reserved, matching every
    // other kind word (`commands`, `skills`, ... are not on the list).
    assert!(validate_prefix("workflows").is_ok());
}

#[test]
fn parse_install_path_strips_a_workflow_js_extension() {
    // spec: WF-10 -- the link form carries `.js`, the store form is bare;
    // both must read back as the same item name.
    assert_eq!(
        parse_install_path("~/.claude/workflows/review.js"),
        Some((ItemKind::Workflow, "review".to_string(), String::new()))
    );
    assert_eq!(
        parse_install_path("~/.mind/store/workflow/review"),
        Some((ItemKind::Workflow, "review".to_string(), String::new()))
    );
    // A prefixed name keeps its `:` and loses only the extension.
    assert_eq!(
        parse_install_path("~/.claude/workflows/jk:review.js"),
        Some((ItemKind::Workflow, "jk:review".to_string(), String::new()))
    );
}

#[test]
fn flatten_display_renders_ns_tokens_as_their_bare_name() {
    // spec: NS-56
    assert_eq!(
        flatten_display("hand off to {{ns:dev}} when done"),
        "hand off to dev when done"
    );
    // Whitespace inside the token is trimmed, mirroring `expand`.
    assert_eq!(flatten_display("see {{ns: dev }}"), "see dev");
    // No tokens: unchanged.
    assert_eq!(flatten_display("plain text"), "plain text");
    // An unterminated token is left verbatim.
    assert_eq!(flatten_display("see {{ns:dev"), "see {{ns:dev");
    // A non-`ns:` token (e.g. a stray `{{self}}`) is left as written: this
    // helper only flattens the name-reference family.
    assert_eq!(flatten_display("path is {{self}}"), "path is {{self}}");
}

#[test]
fn templatize_wraps_bare_siblings_and_skips_tokens() {
    // spec: INIT-5
    let s = sibs(&["dev", "style"]);
    let (out, n) = templatize("hand off to dev, see {{ns:style}}, not develop", &s);
    assert_eq!(
        out, "hand off to {{ns:dev}}, see {{ns:style}}, not develop",
        "bare `dev` is wrapped; the token and the longer word `develop` are left alone"
    );
    assert_eq!(n, 1, "only the one bare sibling mention is rewritten");

    // Idempotent: a second pass changes nothing (everything is now tokenized).
    let (again, m) = templatize(&out, &s);
    assert_eq!(again, out);
    assert_eq!(m, 0);
}

#[test]
fn prefix_choice_interprets_the_meld_prompt() {
    // spec: CLI-24
    // Empty / yes -> keep the declared prefix (no alias change).
    assert_eq!(prefix_choice(""), None);
    assert_eq!(prefix_choice("y"), None);
    assert_eq!(prefix_choice("YES"), None);
    // no/none -> the explicit "no prefix" override (empty alias).
    assert_eq!(prefix_choice("n"), Some(String::new()));
    assert_eq!(prefix_choice("none"), Some(String::new()));
    // Anything else is a custom prefix, trimmed and verbatim-cased.
    assert_eq!(prefix_choice("  MyPfx "), Some("MyPfx".to_string()));
}

#[test]
fn expand_unprefixed_yields_bare_names() {
    let got = expand_in("hand off to {{ns:test}} now", None, &["test"], &[]).unwrap();
    assert_eq!(got, "hand off to test now");
}

#[test]
fn expand_prefixed_yields_prefixed_names() {
    // spec: NS-11
    let got = expand_in("see {{ns:test}}.", Some("jk"), &["test"], &[]).unwrap();
    assert_eq!(got, "see jk:test.");
}

#[test]
fn expand_rejects_unknown_referent() {
    assert_eq!(
        expand_in("{{ns:nope}}", None, &["test"], &[]),
        Err("nope".to_string())
    );
}

#[test]
fn expand_passes_content_without_tokens() {
    assert_eq!(
        expand_in("no tokens here", None, &["test"], &[]).unwrap(),
        "no tokens here"
    );
}

#[test]
fn expand_trims_token_and_leaves_unterminated_verbatim() {
    // spec: NS-15
    // Whitespace inside the token is trimmed before the sibling lookup.
    assert_eq!(
        expand_in("{{ns:  dev  }}", Some("jk"), &["dev"], &[]).unwrap(),
        "jk:dev"
    );
    // An unterminated token (no closing `}}`) is passed through unchanged.
    assert_eq!(
        expand_in("see {{ns:dev", None, &["dev"], &[]).unwrap(),
        "see {{ns:dev"
    );
}

#[test]
fn expand_agent_referent_expands_bare_under_prefix() {
    // spec: NS-42
    // An agent keeps its bare name under a prefix; a skill does not.
    let expand =
        |token: &str| expand_in(token, Some("jk"), &["review", "shared"], &["dev", "shared"]);
    assert_eq!(expand("delegate to {{ns:dev}}").unwrap(), "delegate to dev");
    assert_eq!(expand("use {{ns:review}}").unwrap(), "use jk:review");
    // A name both an agent and a skill have expands to the skill's.
    assert_eq!(expand("{{ns:shared}}").unwrap(), "jk:shared");
    assert_eq!(expand("{{ns:ghost}}"), Err("ghost".to_string()));
}

#[test]
fn unguarded_finds_bare_prose_refs_only() {
    let s = sibs(&["test", "planner"]);
    // 'test' appears in prose; 'planner' only inside a token (guarded).
    let refs = unguarded_refs("run the test, then {{ns:planner}}", &s);
    assert_eq!(refs, vec!["test".to_string()]);
}

#[test]
fn unguarded_respects_word_boundaries() {
    let s = sibs(&["do"]);
    // "doing" must not match the sibling "do".
    assert!(unguarded_refs("doing work", &s).is_empty());
    assert_eq!(unguarded_refs("just do it", &s), vec!["do".to_string()]);
}

#[test]
fn unguarded_does_not_flag_names_already_inside_any_token() {
    // spec: NS-20
    // A sibling name that appears only inside a token of any kind must not
    // be reported as an unguarded prose reference.  Previously, strip_tokens
    // only removed {{ns:...}} spans, so {{tools:detect}} or
    // {{path:skill:other}} would still expose the bare sibling name to the
    // whole-word scan and produce a false-positive advisory.
    let s = sibs(&["detect", "other", "planner"]);

    // Guarded by {{tools:NAME}}: not flagged.
    assert!(
        unguarded_refs("run {{tools:detect}} to start", &s).is_empty(),
        "{{tools:detect}} must not produce an unguarded-reference advisory"
    );

    // Guarded by {{path:kind:NAME}}: not flagged.
    assert!(
        unguarded_refs("see {{path:skill:other}} for details", &s).is_empty(),
        "{{path:skill:other}} must not produce an unguarded-reference advisory"
    );

    // Guarded by {{ns:NAME}}: not flagged (pre-existing behavior preserved).
    assert!(
        unguarded_refs("hand off to {{ns:planner}}", &s).is_empty(),
        "{{ns:planner}} must not produce an unguarded-reference advisory"
    );

    // Bare prose mention is still flagged (true-positive preserved).
    let bare = unguarded_refs("run detect and see other", &s);
    assert_eq!(
        bare,
        vec!["detect".to_string(), "other".to_string()],
        "bare prose sibling names must still be flagged"
    );

    // Mixed: guarded and bare in the same content.
    let mixed = unguarded_refs("use {{tools:detect}} then call other directly", &s);
    assert_eq!(
        mixed,
        vec!["other".to_string()],
        "only the bare mention should be flagged when the same name also appears in a token"
    );
}

#[test]
fn referenced_names_extracts_tokens_in_order_deduped() {
    // spec: DEP-1
    // Bare names from each token, first-seen order, de-duplicated.
    let got = referenced_names("see {{ns:test}} then {{ns:do}} then {{ns:test}}");
    assert_eq!(got, vec!["test".to_string(), "do".to_string()]);
}

#[test]
fn referenced_names_trims_whitespace_inside_token() {
    // spec: DEP-1
    // Whitespace inside a token is trimmed, mirroring `expand`.
    let got = referenced_names("{{ns:  dev  }}");
    assert_eq!(got, vec!["dev".to_string()]);
}

#[test]
fn referenced_names_no_tokens_is_empty() {
    // spec: DEP-1
    assert!(referenced_names("plain prose, no tokens").is_empty());
    // Control: the same scan does see a token.
    assert_eq!(referenced_names("use {{ns:dev}} here").len(), 1);
}

#[test]
fn referenced_names_unterminated_token_is_not_a_reference() {
    // spec: NS-15
    // An unterminated token (no closing `}}`) stops the scan, exactly like
    // `expand` leaves the remainder verbatim. A terminated token before it is
    // still captured; the dangling one is not.
    assert!(referenced_names("see {{ns:dev").is_empty());
    assert_eq!(
        referenced_names("{{ns:test}} then {{ns:dev"),
        vec!["test".to_string()]
    );
}

#[test]
fn referenced_names_empty_token_is_skipped() {
    // spec: NS-15
    // A token with an empty name (`{{ns:}}`) or whitespace-only name
    // (`{{ns:   }}`) trims to "" and is not a reference: it is skipped, but
    // the scan continues past it to any following valid token.
    assert!(referenced_names("{{ns:}}").is_empty());
    assert!(referenced_names("{{ns:   }}").is_empty());
    assert_eq!(
        referenced_names("{{ns:}} then {{ns:dev}}"),
        vec!["dev".to_string()]
    );
}

#[test]
fn referenced_names_valid_then_unterminated_returns_valid_only() {
    // spec: NS-15
    // A valid terminated token followed by an unterminated one yields the
    // valid name then stops at the dangling token (which is not a reference).
    assert_eq!(
        referenced_names("use {{ns:dev}} and then {{ns:planner"),
        vec!["dev".to_string()]
    );
}

#[test]
fn referenced_names_whitespace_or_empty_content_is_empty() {
    // spec: NS-15
    // Whitespace-only or empty content carries no tokens and no references.
    assert!(referenced_names("").is_empty());
    assert!(referenced_names("   \n\t  ").is_empty());
}

#[test]
fn referenced_names_empty_token_does_not_swallow_following_close() {
    // spec: NS-15
    // `{{ns:}}{{ns:dev}}` is two adjacent tokens: the first is empty (skipped)
    // and the scan resumes after its `}}`, so the second is still parsed.
    assert_eq!(
        referenced_names("{{ns:}}{{ns:dev}}"),
        vec!["dev".to_string()]
    );
}

// ---- validate_prefix (NS-25) ----------------------------------------------

#[test]
fn validate_prefix_rejects_reserved_kind_words() {
    // spec: NS-25 CMD-9
    // `command` is rejected both as a real kind word (NS-25) and by the
    // extended list it was on before the kind existed (NS-29); the error is
    // the same either way, so no source's prefix changes validity.
    for word in ["skill", "agent", "rule", "command", "tool"] {
        let err = validate_prefix(word).unwrap_err();
        assert!(
            matches!(err, crate::error::MindError::ReservedPrefix { ref prefix } if prefix == word),
            "expected ReservedPrefix for '{word}', got: {err:?}"
        );
    }
}

#[test]
fn validate_prefix_accepts_normal_prefix_and_empty() {
    // spec: NS-25
    // A normal user-chosen prefix is fine.
    assert!(validate_prefix("jk").is_ok(), "'jk' must be accepted");
    assert!(
        validate_prefix("my-org").is_ok(),
        "'my-org' must be accepted"
    );
    // Empty is fine: it means "no prefix in effect".
    assert!(validate_prefix("").is_ok(), "empty must be accepted");
}

#[test]
fn validate_prefix_rejects_path_traversal_and_separators() {
    // spec: NS-28 -- a prefix with path traversal, separators, or control
    // characters is unsafe and must be rejected with UnsafePrefix.
    for bad in [
        "../evil", "..", ".", "a/b", "a\\b", "~home", "a:b", "a\x00b",
    ] {
        let err = validate_prefix(bad).unwrap_err();
        assert!(
            matches!(err, crate::error::MindError::UnsafePrefix { .. }),
            "expected UnsafePrefix for {bad:?}, got {err:?}"
        );
    }
}

#[test]
fn validate_prefix_rejects_blocked_unicode_with_unsafe_prefix() {
    // spec: NS-72 NS-73 -- `validate_prefix` (the chokepoint every
    // user/repo-supplied prefix ingress calls) rejects the broadened
    // blocked-Unicode set with the same structured `UnsafePrefix` error as
    // the ASCII path-safety violations, not a silent pass-through or a
    // different error variant.
    for bad in [
        "pay\u{202E}oot", // pre-NS-73 baseline (a bidi override)
        "acme\u{E0041}",  // NS-73: Unicode tag block
        "acme\u{FE0F}",   // NS-73: variation selector
    ] {
        let err = validate_prefix(bad).unwrap_err();
        assert!(
            matches!(err, crate::error::MindError::UnsafePrefix { .. }),
            "expected UnsafePrefix for {bad:?}, got {err:?}"
        );
    }
}

#[test]
fn is_safe_prefix_component_rejects_multibyte_control_and_bidi() {
    // spec: NS-72 NS-73 -- the byte scan catches ASCII controls, but a
    // multi-byte bidi override / directional mark / zero-width / C1
    // control / tag-block / variation-selector code point must be
    // rejected too, so a user-supplied `meld --namespace`/`-N` prefix or a
    // repo's declared `[source].namespace` (the live paths this guard
    // affects via `validate_prefix`; end-to-end coverage in
    // tests/cli/prefix_guard.rs) cannot carry a spoofing or invisibly
    // smuggled payload.
    for ok in ["plugin", "my-plugin", "caf\u{00e9}"] {
        assert!(is_safe_prefix_component(ok), "{ok:?} should be accepted");
    }
    for bad in [
        "pay\u{202E}",   // bidi override
        "a\u{2066}b",    // isolate
        "a\u{200B}b",    // zero-width space
        "a\u{200E}b",    // LRM
        "a\u{FEFF}b",    // BOM
        "a\u{0085}b",    // NEL, a C1 control
        "acme\u{E0041}", // NS-73: Unicode tag block
        "acme\u{FE0F}",  // NS-73: variation selector
    ] {
        assert!(!is_safe_prefix_component(bad), "{bad:?} should be rejected");
    }
}

#[test]
fn validate_prefix_rejects_extended_reserved_words() {
    // spec: NS-29 -- future kind words are banned even though they are not
    // item-kind words (so NS-25 alone would not catch them).
    for word in [
        "command",
        "hook",
        "mcp",
        "plugin",
        "prompt",
        "mode",
        "output-style",
    ] {
        let err = validate_prefix(word).unwrap_err();
        assert!(
            matches!(err, crate::error::MindError::ReservedPrefix { .. }),
            "expected ReservedPrefix for {word:?}, got {err:?}"
        );
    }
}

// ---- path-reference tokens ({{self}}, {{tools:}}, {{path:}}) -------------

fn psib(kind: ItemKind, name: &str, bin: Option<&str>) -> Sibling {
    Sibling {
        bin: bin.map(str::to_string),
        ..Sibling::fixture(kind, name, None)
    }
}

/// The scope of an item in a source that offers `items` under `prefix`. The
/// siblings are leaked, so that a [`PathCtx`] can be built in one expression.
fn scope(prefix: &Option<String>, items: &[Sibling]) -> Scope<'static> {
    let siblings = Siblings::new(items.iter().cloned().map(|s| Sibling {
        prefix: prefix.clone(),
        ..s
    }));
    Box::leak(Box::new(siblings)).scope(None)
}

fn ctx<'a>(
    store: &'a Path,
    prefix: &'a Option<String>,
    self_kind: ItemKind,
    self_name: &'a str,
    siblings: &[Sibling],
) -> PathCtx<'a> {
    PathCtx {
        store_root: store,
        home: None,
        prefix,
        self_kind,
        self_name,
        scope: scope(prefix, siblings),
    }
}

#[test]
fn self_token_resolves_to_own_store_dir() {
    // spec: TOOL-10
    let store = Path::new("/m/store");
    let none = None;
    let c = ctx(store, &none, ItemKind::Skill, "review", &[]);
    assert_eq!(
        expand_paths("run {{self}}/resources/pr.py here", &c).unwrap(),
        "run /m/store/skill/review/resources/pr.py here"
    );
}

#[test]
fn self_token_is_prefix_aware() {
    // spec: TOOL-10 TOOL-13
    let store = Path::new("/m/store");
    let pfx = Some("jk".to_string());
    let c = ctx(store, &pfx, ItemKind::Skill, "review", &[]);
    assert_eq!(
        expand_paths("{{self}}", &c).unwrap(),
        "/m/store/skill/jk:review"
    );
}

#[test]
fn resources_token_resolves_to_resource_store_path() {
    // spec: RES-10 RES-12 RES-7
    // A file resource expands to the file, a directory resource to the
    // directory (a path joined after the token reaches inside it), the
    // `{{path:resource:}}` spelling agrees, inner whitespace is trimmed,
    // a prefix applies, and the store root renders with `~` under home.
    let home = Path::new("/home/jk");
    let store = Path::new("/home/jk/.mind/store");
    let none = None;
    let sibs = vec![
        psib(ItemKind::Resource, "allowlist.json", None),
        psib(ItemKind::Resource, "templates", None),
    ];
    let c = PathCtx {
        store_root: store,
        home: Some(home),
        prefix: &none,
        self_kind: ItemKind::Skill,
        self_name: "review",
        scope: scope(&none, &sibs),
    };
    assert_eq!(
        expand_paths("{{resources:allowlist.json}}", &c).unwrap(),
        "~/.mind/store/resource/allowlist.json"
    );
    assert_eq!(
        expand_paths("{{ resources:templates }}/pr.md", &c).unwrap(),
        "~/.mind/store/resource/templates/pr.md"
    );
    assert_eq!(
        expand_paths("{{path:resource:allowlist.json}}", &c).unwrap(),
        "~/.mind/store/resource/allowlist.json"
    );
    let pfx = Some("jk".to_string());
    let c = ctx(store, &pfx, ItemKind::Skill, "review", &sibs);
    assert_eq!(
        expand_paths("{{resources:allowlist.json}}", &c).unwrap(),
        "/home/jk/.mind/store/resource/jk:allowlist.json"
    );
}

#[test]
fn resources_token_miss_is_a_no_match_bad_reference() {
    // spec: RES-11
    // A tool of the same name is not a resource: the token narrows by kind.
    let store = Path::new("/m/store");
    let none = None;
    let sibs = vec![psib(ItemKind::Tool, "detect", Some("detect"))];
    let c = ctx(store, &none, ItemKind::Skill, "review", &sibs);
    for text in ["{{resources:nope}}", "{{resources:detect}}"] {
        let (token, reason) = expand_paths(text, &c).unwrap_err();
        assert_eq!(token, text);
        assert_eq!(reason, crate::error::BadRefReason::NoMatch);
    }
}

#[test]
fn hardcoded_resource_store_path_maps_to_resources_token() {
    // spec: RES-13
    let store = Path::new("/m/store");
    let none = None;
    let sibs = vec![psib(ItemKind::Resource, "templates", None)];
    let c = ctx(store, &none, ItemKind::Skill, "review", &sibs);
    let (out, n) = rewrite_hardcoded_paths("read ~/.mind/store/resource/templates/pr.md now", &c);
    assert_eq!(n, 1);
    assert_eq!(out, "read {{resources:templates}}/pr.md now");
}

#[test]
fn store_paths_render_with_tilde_when_under_home() {
    // spec: TOOL-16
    let home = Path::new("/home/jk");
    let store = Path::new("/home/jk/.mind/store");
    let none = None;
    let sibs = vec![psib(ItemKind::Tool, "shard-plan", Some("shard-plan"))];
    let c = PathCtx {
        store_root: store,
        home: Some(home),
        prefix: &none,
        self_kind: ItemKind::Skill,
        self_name: "review",
        scope: scope(&none, &sibs),
    };
    // Every token kind keeps the leading `~` instead of spelling out home.
    assert_eq!(
        expand_paths("{{self}}/resources/pr.py", &c).unwrap(),
        "~/.mind/store/skill/review/resources/pr.py"
    );
    assert_eq!(
        expand_paths("{{tools:shard-plan}}", &c).unwrap(),
        "~/.mind/store/tool/shard-plan/shard-plan"
    );
    assert_eq!(
        expand_paths("{{path:tool:shard-plan}}/lib.sh", &c).unwrap(),
        "~/.mind/store/tool/shard-plan/lib.sh"
    );
}

#[test]
fn store_paths_stay_absolute_when_store_not_under_home() {
    // spec: TOOL-16
    let home = Path::new("/home/jk");
    // A MIND_HOME pointing outside home (or no home) yields an absolute path.
    let store = Path::new("/srv/mind/store");
    let none = None;
    let c = PathCtx {
        store_root: store,
        home: Some(home),
        prefix: &none,
        self_kind: ItemKind::Skill,
        self_name: "review",
        scope: scope(&none, &[]),
    };
    assert_eq!(
        expand_paths("{{self}}", &c).unwrap(),
        "/srv/mind/store/skill/review"
    );
    // With no home at all, also absolute.
    let c = PathCtx { home: None, ..c };
    assert_eq!(
        expand_paths("{{self}}", &c).unwrap(),
        "/srv/mind/store/skill/review"
    );
}

#[test]
fn tools_token_resolves_to_entrypoint() {
    // spec: TOOL-12
    let store = Path::new("/m/store");
    let none = None;
    let sibs = vec![psib(ItemKind::Tool, "shard-plan", Some("shard-plan"))];
    let c = ctx(store, &none, ItemKind::Skill, "review", &sibs);
    assert_eq!(
        expand_paths("pipe to {{tools:shard-plan}} --max 5", &c).unwrap(),
        "pipe to /m/store/tool/shard-plan/shard-plan --max 5"
    );
}

#[test]
fn tools_token_is_prefix_aware() {
    // spec: TOOL-12 TOOL-13
    let store = Path::new("/m/store");
    let pfx = Some("jk".to_string());
    let sibs = vec![psib(ItemKind::Tool, "shard-plan", Some("shard-plan"))];
    let c = ctx(store, &pfx, ItemKind::Skill, "review", &sibs);
    assert_eq!(
        expand_paths("{{tools:shard-plan}}", &c).unwrap(),
        "/m/store/tool/jk:shard-plan/shard-plan"
    );
}

#[test]
fn tools_token_errors_on_missing_or_binless_or_non_tool() {
    // spec: TOOL-12 TOOL-17
    use crate::error::BadRefReason::{NoMatch, ToolNoBin};
    let store = Path::new("/m/store");
    let none = None;
    // No such sibling: a plain miss.
    let c = ctx(store, &none, ItemKind::Skill, "review", &[]);
    assert_eq!(
        expand_paths("{{tools:nope}}", &c),
        Err(("{{tools:nope}}".to_string(), NoMatch))
    );
    // A tool with no resolvable bin: the distinct ToolNoBin cause (TOOL-17).
    let binless = vec![psib(ItemKind::Tool, "x", None)];
    let c = ctx(store, &none, ItemKind::Skill, "review", &binless);
    assert_eq!(
        expand_paths("{{tools:x}}", &c),
        Err(("{{tools:x}}".to_string(), ToolNoBin))
    );
    // A sibling of that name exists but is not a tool: a miss, not ToolNoBin.
    let not_tool = vec![psib(ItemKind::Skill, "x", None)];
    let c = ctx(store, &none, ItemKind::Skill, "review", &not_tool);
    assert_eq!(
        expand_paths("{{tools:x}}", &c),
        Err(("{{tools:x}}".to_string(), NoMatch))
    );
}

#[test]
fn path_token_resolves_sibling_dir_qualified_and_bare() {
    // spec: TOOL-11
    let store = Path::new("/m/store");
    let none = None;
    let sibs = vec![psib(ItemKind::Tool, "detect", Some("detect"))];
    let c = ctx(store, &none, ItemKind::Skill, "review", &sibs);
    // Kind-qualified, reaching a non-entrypoint file.
    assert_eq!(
        expand_paths("{{path:tool:detect}}/lib/helper.sh", &c).unwrap(),
        "/m/store/tool/detect/lib/helper.sh"
    );
    // Bare name (unambiguous).
    assert_eq!(
        expand_paths("{{path:detect}}", &c).unwrap(),
        "/m/store/tool/detect"
    );
}

#[test]
fn path_token_ambiguity_errors_unless_kind_qualified() {
    // spec: TOOL-11 TOOL-18
    let store = Path::new("/m/store");
    let none = None;
    // A skill and an agent share the bare name `x`.
    let sibs = vec![
        psib(ItemKind::Skill, "x", None),
        psib(ItemKind::Agent, "x", None),
    ];
    let c = ctx(store, &none, ItemKind::Skill, "self", &sibs);
    // Ambiguous across kinds without a qualifier: a distinct cause from a
    // plain miss (TOOL-18). The referent does match -- it is under-qualified.
    assert_eq!(
        expand_paths("{{path:x}}", &c),
        Err((
            "{{path:x}}".to_string(),
            crate::error::BadRefReason::AmbiguousKind
        ))
    );
    // A kind qualifier disambiguates.
    assert_eq!(
        expand_paths("{{path:agent:x}}", &c).unwrap(),
        "/m/store/agent/x"
    );
    // A miss keeps the NoMatch wording, distinct from the ambiguity above.
    assert_eq!(
        expand_paths("{{path:none}}", &c),
        Err((
            "{{path:none}}".to_string(),
            crate::error::BadRefReason::NoMatch
        ))
    );
}

#[test]
fn rewrite_maps_hardcoded_paths_to_tokens() {
    // spec: CLI-138
    let store = Path::new("/m/store");
    let none = None;
    let sibs = vec![
        psib(ItemKind::Tool, "detect", Some("detect")),
        psib(ItemKind::Skill, "release", None),
    ];
    let c = ctx(store, &none, ItemKind::Skill, "review", &sibs);
    let input = "self ~/.claude/skills/review/resources/pr.py \
                     tool ~/.mind/store/tool/detect/detect \
                     other ~/.mind/store/skill/release/x.sh \
                     foreign ~/.claude/skills/unknown/y.sh";
    let (out, n) = rewrite_hardcoded_paths(input, &c);
    assert_eq!(n, 3, "three confident rewrites: {out}");
    assert!(out.contains("self {{self}}/resources/pr.py"), "{out}");
    assert!(out.contains("tool {{tools:detect}}"), "{out}");
    assert!(out.contains("other {{path:skill:release}}/x.sh"), "{out}");
    // A path naming no sibling is left untouched (conservative).
    assert!(
        out.contains("foreign ~/.claude/skills/unknown/y.sh"),
        "{out}"
    );
}

#[test]
fn detect_reports_paths_with_and_without_suggestions() {
    // spec: CLI-136
    let store = Path::new("/m/store");
    let none = None;
    let sibs = vec![psib(ItemKind::Tool, "detect", Some("detect"))];
    let c = ctx(store, &none, ItemKind::Skill, "review", &sibs);
    let found = detect_hardcoded_paths(
        "a ~/.mind/store/tool/detect/detect b ~/.agents/resources/x.sh",
        &c,
    );
    assert_eq!(found.len(), 2);
    assert_eq!(found[0].suggestion.as_deref(), Some("{{tools:detect}}"));
    // ~/.agents/resources/... maps to no kind/name, so it is flagged without a
    // concrete suggestion rather than mis-rewritten.
    assert_eq!(found[1].suggestion, None);
}

#[test]
fn hardcoded_detects_env_and_absolute_home_forms() {
    // spec: CLI-136
    let store = Path::new("/m/store");
    let none = None;
    let sibs = vec![psib(ItemKind::Tool, "detect", Some("detect"))];
    let c = ctx(store, &none, ItemKind::Skill, "review", &sibs);
    // Every home-root spelling reduces to the same tool token.
    for path in [
        "$HOME/.mind/store/tool/detect/detect",
        "${HOME}/.mind/store/tool/detect/detect",
        "/home/jk/.mind/store/tool/detect/detect",
        "/Users/jk/.mind/store/tool/detect/detect",
    ] {
        let found = detect_hardcoded_paths(&format!("run {path} now"), &c);
        assert_eq!(found.len(), 1, "{path}");
        assert_eq!(found[0].matched, path, "matched span is the original form");
        assert_eq!(
            found[0].suggestion.as_deref(),
            Some("{{tools:detect}}"),
            "{path}"
        );
    }
    // A `/home` path that is not an install layout is not flagged, nor is one
    // in an install layout that names no item.
    for text in [
        "see /home/jk/projects/x",
        "edit ~/.claude/settings.json and ~/.claude/CLAUDE.md",
        "allow Bash(~/.mind/store/**)",
        "list ~/.claude/skills/ and ~/.agents/skills",
        "read ~/.claude/skills/*/SKILL.md and ~/.claude/skills/<name>/SKILL.md",
        "read ~/.claude/skills/$NAME/SKILL.md and ~/.claude/agents/{name}.md",
    ] {
        let found = detect_hardcoded_paths(text, &c);
        assert!(found.is_empty(), "{text}: {found:?}");
    }
}

#[test]
fn hardcoded_classifies_what_the_path_names_and_where_it_resolves() {
    // spec: CLI-145
    let store = Path::new("/m/store");
    let none = None;
    let sibs = vec![
        psib(ItemKind::Tool, "detect", Some("detect")),
        psib(ItemKind::Skill, "release", None),
    ];
    let c = ctx(store, &none, ItemKind::Skill, "review", &sibs);
    let found = detect_hardcoded_paths(
        "own ~/.claude/skills/review/resources/pr.py \
             tool ~/.mind/store/tool/detect/detect \
             other ~/.mind/store/skill/release/x.sh \
             foreign ~/.claude/skills/unknown/y.sh \
             own-store ~/.mind/store/skill/review/resources/pr.py \
             tool-lobe ~/.claude/tools/detect/detect",
        &c,
    );
    assert_eq!(found.len(), 6);
    assert_eq!(found[0].kind, HardcodedKind::OwnResource(Reach::AgentHome));
    assert_eq!(found[1].kind, HardcodedKind::SharedTool(Reach::Store));
    assert_eq!(found[2].kind, HardcodedKind::OtherItem);
    // A recognized layout naming no sibling is OtherItem with no suggestion.
    assert_eq!(found[3].kind, HardcodedKind::OtherItem);
    assert_eq!(found[3].suggestion, None);
    assert_eq!(found[4].kind, HardcodedKind::OwnResource(Reach::Store));
    // A tool is not linked into an agent home, its own files included.
    let nowhere = Reach::Nowhere(ItemKind::Tool);
    assert_eq!(found[5].kind, HardcodedKind::SharedTool(nowhere));
    assert_eq!(found[5].suggestion.as_deref(), Some("{{tools:detect}}"));
    let c = ctx(store, &none, ItemKind::Tool, "detect", &sibs);
    let found = detect_hardcoded_paths("own ~/.claude/tools/detect/lib.sh", &c);
    assert_eq!(found[0].kind, HardcodedKind::OwnResource(nowhere));
}

#[test]
fn parse_install_path_strips_md_suffix_for_agent_rule_and_command() {
    // spec: M17 -- the `ItemKind::Command` arm of `parse_install_path`'s
    // `.md`-stripping match had no test. Reverting it (falling into the
    // `_ => first.to_string()` arm) would leave a command's parsed name as
    // `deploy.md`, which never matches a sibling bare name, so the
    // `{{ns:}}` rewrite would silently skip. Cover both the lobe spelling
    // (`~/.claude/<dir>/<name>.md`) and the store spelling
    // (`~/.mind/store/<kind>/<name>`, already suffixless), alongside the
    // agent/rule cases the same match arm shares.
    for (kind, dir) in [
        (ItemKind::Agent, "agents"),
        (ItemKind::Rule, "rules"),
        (ItemKind::Command, "commands"),
    ] {
        let lobe = format!("~/.claude/{dir}/deploy.md");
        assert_eq!(
            parse_install_path(&lobe),
            Some((kind, "deploy".to_string(), String::new())),
            "lobe spelling for {kind:?}"
        );
        let store = format!("~/.mind/store/{}/deploy", kind.as_str());
        assert_eq!(
            parse_install_path(&store),
            Some((kind, "deploy".to_string(), String::new())),
            "store spelling for {kind:?}"
        );
    }
}

#[test]
fn token_for_path_maps_command_lobe_and_store_spellings() {
    // spec: M17 -- exercises `token_for_path`/`parse_install_path` for a
    // real `Command` sibling through both the lobe and the store path
    // spellings mirrored by `rewrite_hardcoded_paths`. If the `Command` arm
    // stopped stripping `.md`, the parsed name `deploy.md` would never
    // match the sibling's bare `deploy` and neither path would rewrite.
    let store = Path::new("/m/store");
    let none = None;
    let sibs = vec![psib(ItemKind::Command, "deploy", None)];
    let c = ctx(store, &none, ItemKind::Skill, "review", &sibs);
    let (out, n) = rewrite_hardcoded_paths(
        "lobe ~/.claude/commands/deploy.md store ~/.mind/store/command/deploy",
        &c,
    );
    assert_eq!(n, 2, "{out}");
    assert!(out.contains("lobe {{path:command:deploy}}"), "{out}");
    assert!(out.contains("store {{path:command:deploy}}"), "{out}");
}

#[test]
fn bare_tool_refs_finds_tool_names_outside_tokens() {
    // spec: CLI-137
    let sibs = vec![
        psib(ItemKind::Tool, "detect", Some("detect")),
        psib(ItemKind::Skill, "review", None),
    ];
    let sibs = Siblings::new(sibs);
    // `detect` in prose is found; the skill `review` (not a tool) is not; a
    // `{{tools:detect}}` token is not double-counted.
    let refs = bare_tool_refs("run detect then review; later {{tools:detect}}", &sibs);
    assert_eq!(refs, vec!["detect".to_string()]);
    // Prefix-independence: no prefix here, yet the bare tool ref is reported.
    assert!(bare_tool_refs("just detect", &sibs).contains(&"detect".to_string()));
}

#[test]
fn path_tokens_ignore_ns_and_handle_edges() {
    // spec: TOOL-14
    let store = Path::new("/m/store");
    let none = None;
    let c = ctx(store, &none, ItemKind::Tool, "t", &[]);
    // An `{{ns:}}` token is left verbatim; a following path token still resolves.
    assert_eq!(
        expand_paths("{{ns:foo}} then {{self}}", &c).unwrap(),
        "{{ns:foo}} then /m/store/tool/t"
    );
    // Inner whitespace is trimmed.
    assert_eq!(expand_paths("{{ self }}", &c).unwrap(), "/m/store/tool/t");
    // An unterminated token is left verbatim.
    assert_eq!(
        expand_paths("see {{self", &c).unwrap(),
        "see {{self".to_string()
    );
    // Content with no token is unchanged.
    assert_eq!(expand_paths("plain prose", &c).unwrap(), "plain prose");
    // A stray `{{` that is not a known token passes through.
    assert_eq!(expand_paths("a {{x}} b", &c).unwrap(), "a {{x}} b");
}

// ---- misplaced {{ns:}} detection / un-wrap / templatize hardening (NS-24) -

#[test]
fn scan_ns_refs_classifies_context() {
    // spec: NS-24
    let doc = "---\nname: {{ns:dev}}\ndescription: see {{ns:review}}\n---\n\
                   prose {{ns:dev}} here\n`{{ns:test}}` span\n~/{{ns:dev}}\n\
                   ```\n{{ns:do}}\n```\n";
    let got: Vec<(String, NsContext)> = scan_ns_refs(doc)
        .into_iter()
        .map(|r| (r.name, r.context))
        .collect();
    assert_eq!(
        got,
        vec![
            ("dev".into(), NsContext::FrontmatterName),
            ("review".into(), NsContext::Prose), // other frontmatter is prose
            ("dev".into(), NsContext::Prose),
            ("test".into(), NsContext::CodeSpan),
            ("dev".into(), NsContext::Path),
            ("do".into(), NsContext::CodeBlock),
        ]
    );
}

/// Collect the classified context of each token, for the structural tests.
fn contexts(doc: &str) -> Vec<(String, NsContext)> {
    scan_ns_refs(doc)
        .into_iter()
        .map(|r| (r.name, r.context))
        .collect()
}

#[test]
fn token_after_a_multiline_code_span_is_prose() {
    // spec: NS-46
    // The reported repro: a code span opened on one line and closed on the
    // next leaves the closing backtick alone on the continuation line, which
    // line-local backtick parity read as "inside a span" for everything after
    // it. The span is matched document-wide, so the token is prose.
    let doc = "Set up the token with `gh auth\n\
                   token --hostname github.com` and the bundle (via {{ns:cert}}).\n";
    assert_eq!(contexts(doc), vec![("cert".into(), NsContext::Prose)]);
}

#[test]
fn token_inside_a_multiline_code_span_is_a_code_span() {
    // spec: NS-46
    // The true positive the fix must not break: a token genuinely inside a
    // span that wraps across a line break is still misplaced.
    let doc = "run `mind learn\n{{ns:dev}}` now\n";
    assert_eq!(contexts(doc), vec![("dev".into(), NsContext::CodeSpan)]);
}

#[test]
fn code_spans_match_by_run_length_and_stop_at_a_blank_line() {
    // spec: NS-46
    // A double-backtick span may contain a single backtick: only a run of the
    // same length closes it.
    let doc = "``a ` {{ns:dev}}`` and {{ns:do}} after\n";
    assert_eq!(
        contexts(doc),
        vec![
            ("dev".into(), NsContext::CodeSpan),
            ("do".into(), NsContext::Prose),
        ]
    );
    // An unmatched run is literal text, and a blank line ends the paragraph,
    // so a backtick in one paragraph cannot open a span over the next.
    let doc = "a stray ` backtick\n\nsee {{ns:dev}} here\n";
    assert_eq!(contexts(doc), vec![("dev".into(), NsContext::Prose)]);
    // A block boundary ends it too: two list items are two blocks, so the
    // stray backtick in the first cannot pair with the one in the second.
    let doc = "- a stray ` backtick\n- hand off to {{ns:dev}} ` now\n";
    assert_eq!(contexts(doc), vec![("dev".into(), NsContext::Prose)]);
    // A span still crosses the line break inside one list item.
    let doc = "- run `gh auth\n  token` then {{ns:dev}}\n";
    assert_eq!(contexts(doc), vec![("dev".into(), NsContext::Prose)]);
    let doc = "- run `gh {{ns:dev}}\n  token` now\n";
    assert_eq!(contexts(doc), vec![("dev".into(), NsContext::CodeSpan)]);
}

#[test]
fn fences_close_only_on_an_equal_or_longer_run_of_their_own_char() {
    // spec: NS-47
    // A four-backtick fence wrapping a three-backtick example: the inner
    // fence is content, so the outer block ends where it says it does and the
    // prose after it is prose.
    let doc = "````markdown\n{{ns:dev}}\n```sh\necho {{ns:do}}\n```\n````\n\
                   then see {{ns:dev}} in prose\n";
    assert_eq!(
        contexts(doc),
        vec![
            ("dev".into(), NsContext::CodeBlock),
            ("do".into(), NsContext::CodeBlock),
            ("dev".into(), NsContext::Prose),
        ]
    );
    // A tilde fence is a fence too, and a backtick run does not close it.
    let doc = "~~~\n{{ns:dev}}\n```\n{{ns:do}}\n~~~\nprose {{ns:dev}}\n";
    assert_eq!(
        contexts(doc),
        vec![
            ("dev".into(), NsContext::CodeBlock),
            ("do".into(), NsContext::CodeBlock),
            ("dev".into(), NsContext::Prose),
        ]
    );
}

#[test]
fn a_line_initial_backtick_run_with_an_info_backtick_is_not_a_fence() {
    // spec: NS-47
    // ```` ``a ` b`` ```` at the start of a line is a code span, not a fence
    // opener: a backtick fence's info string may not contain a backtick. The
    // old prefix test flipped the fence state here and misclassified the rest
    // of the document as a code block.
    let doc = "``run ` here`` opens nothing\n\nprose {{ns:dev}} here\n";
    assert_eq!(contexts(doc), vec![("dev".into(), NsContext::Prose)]);
}

#[test]
fn templatize_reads_the_same_structure_as_the_token_scan() {
    // spec: NS-46 NS-47
    // Wrapping and un-wrapping must agree about what is code, or `--fix`
    // un-wraps a token that it then declines to re-wrap. A bare sibling name
    // after a multi-line code span is prose and gets wrapped; one inside a
    // nested fence stays bare.
    let s = sibs(&["dev", "do"]);
    let doc = "run `gh auth\nprint` then dev runs\n\n\
                   ````md\n```sh\ndev do\n```\n````\n";
    let (out, n) = templatize(doc, &s);
    assert_eq!(n, 1, "only the prose mention is wrapped: {out}");
    assert!(out.contains("then {{ns:dev}} runs"), "{out}");
    assert!(out.contains("dev do\n"), "fenced content untouched: {out}");
}

#[test]
fn fix_passes_never_introduce_an_unguarded_reference() {
    // spec: NS-48
    // The class-level guard, over a corpus of the reported shapes whose
    // sibling mentions all sit in prose: run the same two passes `review
    // --fix` runs (un-wrap misplaced tokens, then templatize bare prose refs)
    // and require the result to be clean by the independent
    // unguarded-reference check (NS-20/NS-21).
    let s = sibs(&["cos-spec", "cos-cert-setup"]);
    let corpus = [
        // Multi-line code span, then a prose token (the cos-http repro).
        "Get it with `gh auth\ntoken --hostname github.com` (via {{ns:cos-cert-setup}}).\n",
        // Nested fence, then a prose token (the cos-handoff repro).
        "````md\n```sh\necho hi\n```\n````\nSee the {{ns:cos-spec}} skill for EARS.\n",
        // A bare prose mention after a multi-line span: templatize must reach
        // it, or the fixed file keeps an unguarded reference.
        "Get it with `gh auth\ntoken` then read the cos-spec skill.\n",
        // A line-initial backtick run that is not a fence opener.
        "``a ` b`` is a span\n\nhand off to {{ns:cos-spec}} now\n",
    ];
    for doc in corpus {
        let (unwrapped, _) = unwrap_misplaced(doc, false);
        let (fixed, _) = templatize(&unwrapped, &s);
        assert_eq!(
            unguarded_refs(&fixed, &s),
            Vec::<String>::new(),
            "--fix left an unguarded reference in: {fixed}"
        );
    }
}

// ---- outside-in coverage of the structural scan (NS-46 / NS-47 / NS-48) --

/// The two passes `review --fix` runs over a markdown file, in order:
/// un-wrap misplaced tokens, then wrap bare prose mentions.
fn fix_passes(content: &str, siblings: &HashSet<String>) -> String {
    let (unwrapped, _) = unwrap_misplaced(content, false);
    templatize(&unwrapped, siblings).0
}

/// Every structural shape the classifier has to get right, in one corpus, so
/// the whole-pipeline properties below are checked against all of them
/// rather than against one hand-picked happy path.
const SHAPES: &[&str] = &[
    // A code span that closes on the next line, then a prose mention.
    "Read it with `gh auth\ntoken --hostname github.com` and see dev now.\n",
    // A four-backtick fence quoting a three-backtick one.
    "````md\n```sh\ndev do\n```\n````\nThen see dev in prose.\n",
    // A tilde fence quoting a backtick one.
    "~~~text\n```\ndev\n~~~\nThen see do.\n",
    // A tilde fence carrying an info string.
    "~~~ruby\ndev\n~~~\nThen see dev.\n",
    // A line-initial backtick run that is a span, not a fence opener.
    "``a ` b`` is a span\n\nhand off to dev now\n",
    // A span crossing a line break inside one list item, and a second item.
    "- run `gh auth\n  token` then dev\n- and do\n",
    // A table: each row is its own block.
    "| a | b |\n|---|---|\n| `dev` | do |\n",
    // Frontmatter, a heading, and prose.
    "---\nname: dev\ndescription: see do\n---\n# Title\n\nsee do here\n",
    // Path-adjacent mentions, which are never prose.
    "# Heading\n\nsee ~/dev and dev/x and dev.\n",
    // A fence that never closes.
    "```\nunclosed fence\ndev\n",
    // Existing tokens in all three misplaced contexts.
    "prose {{ns:dev}} and `{{ns:do}}` and ~/{{ns:dev}}\n",
    // Brace pairs inside code spans.
    "`{{`  and `}}` then dev\n",
    // CRLF line endings.
    "a\r\n\r\nsee dev here\r\n",
    // A blockquote holding a fence: `>` keeps the fence from being seen.
    "> ```\n> dev\n> ```\n\nsee do after\n",
    // An indented code block whose content is a lone fence delimiter.
    "Open it with:\n\n    ```\n\nThen see dev.\n",
    // An over-indented lazy continuation of a paragraph.
    "This sentence wraps\n    onto dev here.\n",
    // A fence in an ordered item whose content column is four.
    "1.  step:\n\n    ```sh\n    dev do\n    ```\n\nThen see dev.\n",
    // An escaped backtick before a real code span.
    "Escape it with \\` in prose. Then dev and `do`.\n",
    // A fence left unclosed inside a list item the document then dedents out of.
    "- item:\n\n  ```sh\n  dev\n\nBack at top level, see do.\n",
    // A fence opened on the list-marker line itself.
    "Setup:\n\n- ```sh\n  dev\n  ```\n\n  Then see do.\n",
    // A setext underline, which ends the paragraph above it.
    "Type a lone ` in prose\n---\nThen see dev and run `do`.\n",
    // A thematic break, likewise.
    "Type a lone ` in prose\n***\nThen see dev and run `do`.\n",
    // An HTML block, which runs to the next blank line.
    "Type a lone ` in prose\n<div>\nThen see dev and run `do`.\n",
    // A `{{ns:}}` token written across a line break.
    "see {{ns:\ndev }} for the handoff, then do\n",
    // A blockquoted fence, and a blockquoted paragraph after it.
    "> ```sh\n> mind learn dev\n> ```\n>\n> Then see do.\n",
];

#[test]
fn fix_is_a_fixed_point_on_every_structural_shape() {
    // spec: NS-46 NS-47
    // What the reporter actually complained about: `--fix` re-dirtying files
    // on every run. Note what this does and does not prove. Because the pass
    // pair is wrap-after-un-wrap, a wrap that disagrees with the scan still
    // converges after one run (the next un-wrap removes exactly what the
    // last wrap added, and the wrap puts it back). What this pins down is
    // that inserting `{{ns:` / `}}` never changes the structure map itself,
    // so no rewrite can turn a line into a different kind of block. The
    // wrap/scan agreement claim is `templatize_only_ever_creates_prose_tokens`.
    let s = sibs(&["dev", "do"]);
    for doc in SHAPES {
        let once = fix_passes(doc, &s);
        let twice = fix_passes(&once, &s);
        assert_eq!(
            once, twice,
            "--fix is not idempotent on:\n{doc}\nfirst:\n{once}\nsecond:\n{twice}"
        );
    }
}

#[test]
fn templatize_only_ever_creates_prose_tokens() {
    // spec: NS-46 NS-47
    // The same agreement from the other side: strip every token from a
    // shape, wrap it, and require the scan to call each token it created
    // prose. A token wrapping puts anywhere else is one `--fix` deletes.
    let s = sibs(&["dev", "do"]);
    for doc in SHAPES {
        let (bare, _) = unwrap_misplaced(doc, true);
        let (wrapped, _) = templatize(&bare, &s);
        for r in scan_ns_refs(&wrapped) {
            assert!(
                !r.context.is_misplaced(),
                "templatize wrapped {} into {:?} in:\n{wrapped}",
                r.name,
                r.context
            );
        }
    }
}

#[test]
fn wrapping_and_the_token_scan_read_one_map_position_by_position() {
    // spec: NS-46 NS-47 NS-51
    // Agreement asserted directly, position by position, rather than
    // inferred from idempotence: the `--fix` pass pair is wrap-after-unwrap,
    // so a wrap that disagrees with the scan still converges after one run
    // and a fixed-point test cannot see it.
    //
    // For every whole-word sibling mention in every shape, ask the two
    // passes the same question about the same byte offset: did wrapping
    // rewrite this occurrence, and does the scan call a token written at
    // this offset prose? The two must answer alike. The frontmatter
    // `name:` field is the one remaining documented asymmetry (NS-24,
    // NS-56): a token there is a reference the scan calls
    // `FrontmatterName` (not `Prose`), so both sides already agree it is
    // not a wrap target and neither branch below needs to special-case it.
    // Every other frontmatter field agrees with prose now (NS-56).
    let s = sibs(&["dev", "do"]);
    for doc in SHAPES {
        let (bare, _) = unwrap_misplaced(doc, true);
        let (wrapped, _) = templatize(&bare, &s);
        let wrapped_at = wrapped_offsets(&bare, &wrapped);
        for name in ["dev", "do"] {
            for start in occurrences(&bare, name) {
                let end = start + name.len();
                let did_wrap = wrapped_at.contains(&start);
                // What the scan says about a token written right here.
                let probe = format!("{}{{{{ns:{name}}}}}{}", &bare[..start], &bare[end..]);
                let scanned = scan_ns_refs(&probe)
                    .into_iter()
                    .find(|r| r.start == start)
                    .map(|r| r.context);
                let scan_prose = scanned == Some(NsContext::Prose);
                if did_wrap {
                    assert!(
                        scan_prose,
                        "wrapping created a token at {start} the scan calls \
                             {scanned:?} in:\n{bare}"
                    );
                } else {
                    assert!(
                        !scan_prose,
                        "the scan calls a token at {start} prose but wrapping \
                             declined to create one in:\n{bare}"
                    );
                }
            }
        }
    }
}

/// The byte offsets of `bare` that `templatize` wrapped, recovered by
/// walking the original and the rewritten text in step. Doubles as a check
/// that the only edit wrapping makes is inserting `{{ns:` and `}}` around a
/// whole word: any other divergence fails here.
fn wrapped_offsets(bare: &str, wrapped: &str) -> HashSet<usize> {
    let (b, w) = (bare.as_bytes(), wrapped.as_bytes());
    let mut out = HashSet::new();
    let (mut i, mut j) = (0usize, 0usize);
    while i < b.len() {
        if j < w.len() && b[i] == w[j] {
            i += 1;
            j += 1;
            continue;
        }
        assert!(
            wrapped[j..].starts_with("{{ns:"),
            "templatize changed a byte it did not wrap:\n{bare}\n{wrapped}"
        );
        j += "{{ns:".len();
        out.insert(i);
        while let Some(c) = bare[i..].chars().next() {
            if !is_word_char(c) {
                break;
            }
            assert_eq!(&bare[i..i + c.len_utf8()], &wrapped[j..j + c.len_utf8()]);
            i += c.len_utf8();
            j += c.len_utf8();
        }
        assert!(
            wrapped[j..].starts_with("}}"),
            "an unterminated wrapper:\n{bare}\n{wrapped}"
        );
        j += 2;
    }
    assert_eq!(j, w.len(), "trailing bytes:\n{bare}\n{wrapped}");
    out
}

/// Byte offsets of every whole-word occurrence of `name` in `content`.
fn occurrences(content: &str, name: &str) -> Vec<usize> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(rel) = content[from..].find(name) {
        let start = from + rel;
        let end = start + name.len();
        let before = content[..start].chars().next_back();
        let after = content[end..].chars().next();
        if !before.is_some_and(is_word_char) && !after.is_some_and(is_word_char) {
            out.push(start);
        }
        from = end;
    }
    out
}

#[test]
fn a_split_token_is_copied_verbatim_rather_than_wrapped_into() {
    // spec: NS-51
    // `expand` reads a `{{ns:}}` token document-wide, so one written across
    // a line break is a live reference at install time. Wrapping line by
    // line used to swallow the opening line looking for `}}`, read the next
    // line as ordinary prose, and wrap the name inside the token, producing
    // `{{ns:\n{{ns:dev}} }}` -- which `install` rejects as a bad reference,
    // so the source stops installing at all. The whole brace span is copied
    // verbatim now, whatever it spans.
    let s = sibs(&["dev", "do"]);
    for doc in [
        "see {{ns:\ndev }} for the handoff\n",
        "see {{ns:  \n  dev\n}} and {{tools:\ndev}} too\n",
    ] {
        let (out, _) = templatize(doc, &s);
        assert!(
            !out.contains("{{ns:{{ns:") && !out.contains("\n{{ns:dev}} }}"),
            "wrapping nested a token inside a split one: {out}"
        );
        assert_eq!(
            expand_in(&out, Some("jk"), &["dev", "do"], &[]),
            expand_in(doc, Some("jk"), &["dev", "do"], &[]),
            "the rewrite changed what install expands: {out}"
        );
    }
    // And the bare mention outside the span is still wrapped.
    let (out, n) = templatize("see {{ns:\ndev }} then do\n", &s);
    assert_eq!(n, 1, "{out}");
    assert_eq!(out, "see {{ns:\ndev }} then {{ns:do}}\n");
}

#[test]
fn fix_clears_prose_mentions_behind_every_desyncing_fence_shape() {
    // spec: NS-48
    // NS-48 over the fence shapes that actually desynchronized the old
    // toggle, which needs an *odd* number of line-initial triple-backtick
    // lines. A balanced nested fence (four such lines) does not desync, so a
    // corpus built only from balanced shapes cannot fail when NS-47 breaks.
    let s = sibs(&["dev"]);
    for doc in [
        // Three: a four-backtick fence quoting one delimiter.
        "````md\n```\nreply here\n````\nThen see the {{ns:dev}} skill.\n",
        // One: a tilde fence quoting a backtick delimiter.
        "~~~md\n```\nreply here\n~~~\nThen see the {{ns:dev}} skill.\n",
        // The same with the mention bare: wrapping has to reach it.
        "~~~md\n```\nreply here\n~~~\nThen see the dev skill.\n",
        // One, unfenced: a triple-backtick *span* at the start of a line.
        // (A line-initial run followed by plain text, e.g. "``` is the
        // delimiter", is a real fence opener with an info string in
        // CommonMark, and is read as one here.)
        "```mind sync``` at line start\n\nThen see the {{ns:dev}} skill.\n",
    ] {
        let fixed = fix_passes(doc, &s);
        assert_eq!(
            unguarded_refs(&fixed, &s),
            Vec::<String>::new(),
            "--fix left an unguarded reference in: {fixed}"
        );
        assert!(
            fixed.contains("{{ns:dev}} skill"),
            "the prose reference must end up tokenized: {fixed}"
        );
    }
}

#[test]
fn fix_clears_prose_mentions_past_an_indented_block_or_an_escaped_backtick() {
    // spec: NS-48 NS-49 NS-50
    // NS-48 over the two shapes that still misclassified after the
    // structural read landed. Both are destructive in the same way as the
    // filed report: a false fence opener (an indented ``` ) and a false span
    // opener (an escaped backtick) each swallow a prose token, and `--fix`
    // deletes its wrapper. Asserted through the whole `--fix` pass pair, in
    // both the already-tokenized and the still-bare direction.
    let s = sibs(&["dev"]);
    for doc in [
        // A lone fence delimiter shown inside an indented code block.
        "Wrap the reply in a fence, opened by:\n\n    ```\n\nThen see the {{ns:dev}} skill.\n",
        "Wrap the reply in a fence, opened by:\n\n    ```\n\nThen see the dev skill.\n",
        // An escaped backtick ahead of a real code span.
        "Escape it with \\` in prose. Then see the {{ns:dev}} skill, then run `mind sync`.\n",
        "Escape it with \\` in prose. Then see the dev skill, then run `mind sync`.\n",
    ] {
        let fixed = fix_passes(doc, &s);
        assert_eq!(
            unguarded_refs(&fixed, &s),
            Vec::<String>::new(),
            "--fix left an unguarded reference in: {fixed}"
        );
        assert!(
            fixed.contains("{{ns:dev}} skill"),
            "the prose reference must end up tokenized: {fixed}"
        );
    }
}

#[test]
fn tilde_fences_take_an_info_string_and_close_only_on_a_bare_run() {
    // spec: NS-47
    // A tilde opener may carry an info string (and, unlike a backtick one,
    // may carry backticks in it); a run that carries trailing text is not a
    // closer, so the block runs on to the real one.
    let doc = "~~~ruby `x`\n{{ns:dev}}\n~~~ still open\n{{ns:do}}\n~~~\nprose {{ns:dev}}\n";
    assert_eq!(
        contexts(doc),
        vec![
            ("dev".into(), NsContext::CodeBlock),
            ("do".into(), NsContext::CodeBlock),
            ("dev".into(), NsContext::Prose),
        ]
    );
    // A longer closing run closes a shorter opener; the reverse does not.
    let doc = "~~~\n{{ns:dev}}\n~~~~~\nprose {{ns:do}}\n";
    assert_eq!(
        contexts(doc),
        vec![
            ("dev".into(), NsContext::CodeBlock),
            ("do".into(), NsContext::Prose),
        ]
    );
}

#[test]
fn an_unclosed_fence_runs_to_the_end_of_the_document() {
    // spec: NS-47
    // CommonMark closes an unterminated fence at the end of the document,
    // and so does this: every later token is in code, and `--fix` un-wraps
    // it. That is correct for a genuinely unclosed fence, and it is why a
    // *false* opener (see the indented-fence tests) is destructive.
    let doc = "```sh\necho {{ns:dev}}\n\nstill fenced {{ns:do}}\n";
    assert_eq!(
        contexts(doc),
        vec![
            ("dev".into(), NsContext::CodeBlock),
            ("do".into(), NsContext::CodeBlock),
        ]
    );
    let (out, n) = unwrap_misplaced(doc, false);
    assert_eq!(n, 2, "both tokens are un-wrapped: {out}");
}

#[test]
fn crlf_documents_classify_and_rewrite_like_lf_ones() {
    // spec: NS-46 NS-47
    // A carriage return rides along on every line; it must not break fence
    // matching (the run is followed by `\r`, not by end-of-line), span
    // matching, or byte-exact round-tripping of the line ending.
    let doc = "````md\r\n```sh\r\n{{ns:dev}}\r\n```\r\n````\r\n\r\n\
                   Read it with `gh auth\r\ntoken` then {{ns:do}} runs.\r\n";
    assert_eq!(
        contexts(doc),
        vec![
            ("dev".into(), NsContext::CodeBlock),
            ("do".into(), NsContext::Prose),
        ]
    );
    // Wrapping preserves CRLF byte for byte and reaches the prose mention.
    let s = sibs(&["dev", "do"]);
    let (out, n) = templatize("a\r\n\r\nRun `gh auth\r\ntoken` then dev.\r\n", &s);
    assert_eq!(n, 1, "{out}");
    assert_eq!(out, "a\r\n\r\nRun `gh auth\r\ntoken` then {{ns:dev}}.\r\n");
}

#[test]
fn a_code_span_may_contain_brace_pairs() {
    // spec: NS-46
    // `{{` / `}}` inside a span are literal text, not token syntax: the span
    // still matches by backtick run, the token inside one is still code, and
    // a token after one is still prose.
    let doc = "see `{{ns:dev}}` and `a }} b` then {{ns:do}} here\n";
    assert_eq!(
        contexts(doc),
        vec![
            ("dev".into(), NsContext::CodeSpan),
            ("do".into(), NsContext::Prose),
        ]
    );
    // Wrapping steps over a lone brace pair in a span without losing the
    // prose mention that follows it.
    let s = sibs(&["dev"]);
    let (out, n) = templatize("`{{` and `}}` then dev\n", &s);
    assert_eq!(n, 1, "{out}");
    assert_eq!(out, "`{{` and `}}` then {{ns:dev}}\n");
}

#[test]
fn a_token_on_a_fence_delimiter_line_is_not_scanned() {
    // spec: NS-47
    // A delimiter line is structure, not content. A token in an info string
    // is invisible to the scan, so `--fix` neither reports nor rewrites it
    // (`expand` still substitutes it at install time).
    let doc = "```{{ns:dev}}\nbody\n```\nprose {{ns:do}}\n";
    assert_eq!(contexts(doc), vec![("do".into(), NsContext::Prose)]);
    let (out, n) = unwrap_misplaced(doc, false);
    assert_eq!(n, 0, "nothing on a delimiter line is rewritten: {out}");
    assert_eq!(out, doc);
    // A run that carries text while a block is open is content, not a
    // closer, so a token on it *is* seen, as code.
    let doc = "```\n``` {{ns:dev}}\n```\nprose {{ns:do}}\n";
    assert_eq!(
        contexts(doc),
        vec![
            ("dev".into(), NsContext::CodeBlock),
            ("do".into(), NsContext::Prose),
        ]
    );
}

#[test]
fn a_table_row_bounds_a_code_span() {
    // spec: NS-46
    // Rows are separate blocks: an unmatched backtick in one cannot pair
    // with one in the next and swallow the token between them.
    let doc = "| col | note |\n|---|---|\n| a ` b | see {{ns:dev}} |\n\
                   | c ` d | and {{ns:do}} |\n";
    assert_eq!(
        contexts(doc),
        vec![
            ("dev".into(), NsContext::Prose),
            ("do".into(), NsContext::Prose),
        ]
    );
    // A real span inside one cell still classifies its token as code.
    let doc = "| a | `{{ns:dev}}` | {{ns:do}} |\n";
    assert_eq!(
        contexts(doc),
        vec![
            ("dev".into(), NsContext::CodeSpan),
            ("do".into(), NsContext::Prose),
        ]
    );
}

#[test]
fn an_indented_fence_line_opens_a_block() {
    // spec: NS-47 NS-49
    // A fence nested in a list item is indented to the item's content
    // column, and is still a fence. The indent allowance is measured from
    // that column (NS-49), not from column zero, which is what keeps this
    // working while a four-column indent at document level does not open a
    // fence (`an_indented_code_block_...` below).
    let doc = "- item:\n\n  ```sh\n  echo {{ns:dev}}\n  ```\n\nprose {{ns:do}}\n";
    assert_eq!(
        contexts(doc),
        vec![
            ("dev".into(), NsContext::CodeBlock),
            ("do".into(), NsContext::Prose),
        ]
    );
}

#[test]
fn a_fence_opens_inside_a_list_item_whose_content_column_is_four() {
    // spec: NS-49
    // The case that rules out "just stop trimming indentation": an ordered
    // item written `1.  text` starts its content at column 4, so its fence
    // is indented four columns and must still open. Only four columns *past*
    // the item's own content column is indented code.
    let doc = "1.  step:\n\n    ```sh\n    echo {{ns:dev}}\n    ```\n\nprose {{ns:do}}\n";
    assert_eq!(
        contexts(doc),
        vec![
            ("dev".into(), NsContext::CodeBlock),
            ("do".into(), NsContext::Prose),
        ]
    );
    // Nested items compose: the inner item's content column is 4, so its
    // fence at column 4 opens too.
    let doc = "- outer\n  - inner\n\n    ```sh\n    echo {{ns:dev}}\n    ```\n\nprose {{ns:do}}\n";
    assert_eq!(
        contexts(doc),
        vec![
            ("dev".into(), NsContext::CodeBlock),
            ("do".into(), NsContext::Prose),
        ]
    );
    // And a line four columns past the inner item's content column is
    // indented code inside the item, not a fence.
    let doc = "- outer\n  - inner:\n\n        ```\n\n    still the item, {{ns:dev}}\n";
    assert_eq!(contexts(doc), vec![("dev".into(), NsContext::Prose)]);
}

#[test]
fn an_indented_code_block_containing_a_lone_fence_line_is_not_a_fence() {
    // spec: NS-49
    // An indented code block (four columns, at document level) showing a
    // literal fence delimiter. CommonMark reads the ``` as content of the
    // indented block, and so does this: it opens nothing, so the token in
    // the prose below it is prose and `review --fix` leaves it alone.
    // Previously it opened a fence nothing closed, and every token after it
    // classified CodeBlock -- the same destructive shape as the filed bug.
    let doc = "Wrap the reply in a fence, opened by:\n\n    ```\n\n\
                   Then see the {{ns:dev}} skill.\n";
    assert_eq!(contexts(doc), vec![("dev".into(), NsContext::Prose)]);
    // The indented block is code, so a token *in* it is still misplaced and
    // a bare name in it is never wrapped.
    let doc = "Sample:\n\n    mind learn {{ns:dev}}\n\nprose {{ns:do}} here\n";
    assert_eq!(
        contexts(doc),
        vec![
            ("dev".into(), NsContext::CodeBlock),
            ("do".into(), NsContext::Prose),
        ]
    );
    let s = sibs(&["dev", "do"]);
    let (out, n) = templatize("Sample:\n\n    mind learn dev\n\nprose do here\n", &s);
    assert_eq!(n, 1, "only the prose mention is wrapped: {out}");
    assert!(out.contains("    mind learn dev\n"), "{out}");
}

#[test]
fn an_unclosed_fence_in_a_list_item_ends_with_the_item() {
    // spec: NS-49
    // A fence's content is written from its list item's content column, so
    // a line that dedents past it leaves the item and closes the fence. An
    // unclosed fence inside an item would otherwise swallow the rest of the
    // document and `--fix` would de-tokenize every prose token below it --
    // the same destructive shape as an indented ``` opening a false fence.
    let doc = "- item:\n\n  ```sh\n  echo hi\n\nBack at top level, {{ns:dev}}.\n";
    assert_eq!(contexts(doc), vec![("dev".into(), NsContext::Prose)]);
    // The content of the fence is still code while the item holds it.
    let doc = "- item:\n\n  ```sh\n  echo {{ns:dev}}\n\ntop level {{ns:do}}\n";
    assert_eq!(
        contexts(doc),
        vec![
            ("dev".into(), NsContext::CodeBlock),
            ("do".into(), NsContext::Prose),
        ]
    );
    // A top-level fence has no such boundary: it still runs to the end of
    // the document (NS-47), because no dedent can leave column zero.
    let doc = "```sh\necho hi\n\nstill fenced {{ns:dev}}\n";
    assert_eq!(contexts(doc), vec![("dev".into(), NsContext::CodeBlock)]);
}

#[test]
fn an_indented_line_that_continues_a_paragraph_is_still_prose() {
    // spec: NS-49
    // An indented code block cannot interrupt a paragraph, so a wrapped and
    // over-indented continuation line is prose, not code. Reading it as code
    // would be the same destructive un-wrap in the other direction.
    let doc = "This sentence runs long and wraps\n    onto {{ns:dev}} here.\n";
    assert_eq!(contexts(doc), vec![("dev".into(), NsContext::Prose)]);
    // A blank line closes the paragraph, so the same indent then *is* code.
    let doc = "This sentence ends.\n\n    onto {{ns:dev}} here.\n";
    assert_eq!(contexts(doc), vec![("dev".into(), NsContext::CodeBlock)]);
    // A heading leaves no paragraph open behind it.
    let doc = "# Title\n    {{ns:dev}} here\n";
    assert_eq!(contexts(doc), vec![("dev".into(), NsContext::CodeBlock)]);
}

#[test]
fn a_backslash_escaped_backtick_does_not_open_a_code_span() {
    // spec: NS-50
    // CommonMark treats `\`` as a literal backtick, never a delimiter.
    // Previously it counted as a run, so it paired with the opener of the
    // next real span and everything between them -- including a prose token
    // -- read as code, which `review --fix` then deleted the wrapper of.
    let doc = "Escape it with \\` in prose. Then see {{ns:dev}} and run `mind sync`.\n";
    assert_eq!(contexts(doc), vec![("dev".into(), NsContext::Prose)]);
    // A doubled backslash escapes the backslash, not the backtick, so the
    // run is a real opener again and the token between the two is code.
    let doc = "Literal \\\\` opens. Then {{ns:dev}} and `x`.\n";
    assert_eq!(contexts(doc), vec![("dev".into(), NsContext::CodeSpan)]);
    // Escapes do not apply inside a span: an escaped backtick still closes
    // one that is already open, so the token after it is prose.
    let doc = "run `a \\` then {{ns:dev}} here\n";
    assert_eq!(contexts(doc), vec![("dev".into(), NsContext::Prose)]);
    // Wrapping agrees: the bare mention after an escaped backtick is prose.
    let s = sibs(&["dev"]);
    let (out, n) = templatize("Escape it with \\` then see dev and run `x`.\n", &s);
    assert_eq!(n, 1, "{out}");
    assert_eq!(out, "Escape it with \\` then see {{ns:dev}} and run `x`.\n");
}

#[test]
fn fix_clears_mentions_that_used_to_be_permanently_unclearable() {
    // spec: NS-48 NS-55 NS-56
    // NS-48 used to list a sibling name inside a code span, inside a fence,
    // or in the frontmatter as three of its six known false positives:
    // `unguarded_refs` was context-free, so it reported all three both
    // before and after `--fix`, which had no move left to clear any of
    // them (un-wrapping put the first two there; wrapping never touched any
    // of the three). Structure-aware `unguarded_refs` (NS-55) no longer
    // reports a mention inside a code span or a fence at all -- it was
    // never a real reference there -- and `templatize` wrapping into a
    // non-`name:` frontmatter field (NS-56) clears the frontmatter case
    // instead of leaving it forever reported.
    let s = sibs(&["dev"]);
    for doc in [
        "run `{{ns:dev}}` now\n",
        "```sh\nmind learn {{ns:dev}}\n```\n",
        "---\nname: thing\ndescription: hand off to dev\n---\nbody\n",
    ] {
        let fixed = fix_passes(doc, &s);
        assert_eq!(
            unguarded_refs(&fixed, &s),
            Vec::<String>::new(),
            "no longer reported: {fixed}"
        );
    }
}

#[test]
fn templatize_skips_code_paths_and_frontmatter() {
    // spec: NS-24 INIT-5
    let s = sibs(&["dev", "do"]);
    let doc = "---\nname: dev\n---\nuse dev here\n`dev`\n~/dev\n```\nfor x; do\n```\n";
    let (out, n) = templatize(doc, &s);
    assert_eq!(n, 1, "only the prose mention is wrapped: {out}");
    assert!(out.contains("use {{ns:dev}} here"), "{out}");
    assert!(out.contains("`dev`"), "code span untouched: {out}");
    assert!(out.contains("~/dev"), "path untouched: {out}");
    assert!(out.contains("for x; do"), "code block untouched: {out}");
    assert!(out.contains("name: dev"), "frontmatter untouched: {out}");
}

#[test]
fn templatize_wraps_the_description_field_but_never_name() {
    // spec: NS-56
    // A sibling mention in the `description:` *value* is ordinary prose and
    // gets wrapped; the `name:` field itself stays unwrappable (NS-24) even
    // when its value happens to also be another sibling's name.
    let s = sibs(&["dev", "review"]);
    let doc = "---\nname: review\ndescription: hand off to dev when done\n---\nbody\n";
    let (out, n) = templatize(doc, &s);
    assert_eq!(n, 1, "only the description mention is wrapped: {out}");
    assert!(
        out.contains("description: hand off to {{ns:dev}} when done"),
        "{out}"
    );
    assert!(out.contains("name: review"), "name: stays bare: {out}");

    // Idempotent: a second pass changes nothing further.
    let (again, m) = templatize(&out, &s);
    assert_eq!(again, out);
    assert_eq!(m, 0);
}

#[test]
fn templatize_never_wraps_a_structured_frontmatter_field() {
    // spec: NS-56 NS-24
    // The other half of NS-56, and the half that is destructive to get
    // wrong. `description:` is the only frontmatter field that is free
    // prose. Every other one is machine-read structure parsed out of *this*
    // source file, where no token is ever expanded: `requires:` is a list of
    // item refs (DEP-4/DEP-5) `catalog.rs` reads and `install.rs` validates,
    // and `build:`/`install:`/`uninstall:`/`bin:` are shell commands run
    // verbatim. Wrapping a sibling name into any of them writes a token
    // nothing expands, which breaks the field rather than templating it.
    let s = sibs(&["dev", "review", "detect", "description"]);
    for doc in [
        "---\nname: review\nrequires: agent:dev\n---\nbody\n",
        "---\nname: review\nbuild: make detect\n---\nbody\n",
        "---\nname: review\ninstall: ./setup dev\n---\nbody\n",
        "---\nname: review\nuninstall: ./teardown dev\n---\nbody\n",
        "---\nname: review\nbin: detect\n---\nbody\n",
        "---\nname: review\nmodel: dev\n---\nbody\n",
        // The `description:` KEY is not its value: a source that happens to
        // ship a sibling literally named `description` must not have the
        // key itself wrapped into `{{ns:description}}:`, which would destroy
        // the field outright.
        "---\nname: review\ndescription: a runner\n---\nbody\n",
    ] {
        assert_eq!(
            templatize(doc, &s),
            (doc.to_string(), 0),
            "a structured frontmatter field must never be wrapped: {doc}"
        );
    }
    // And the check agrees with wrapping (NS-48/NS-55): what wrapping
    // declines here is not reported as an unguarded reference either.
    assert_eq!(
        unguarded_refs("---\nname: review\nrequires: agent:dev\n---\nbody\n", &s),
        Vec::<String>::new()
    );
}

// ---- outside-in second pass over the structural scan (NS-46..NS-50) ------
//
// Written against CommonMark rather than against the implementation: each
// case below states what a markdown renderer does with the document, and
// requires the classifier to agree wherever disagreeing would make `--fix`
// rewrite prose. A `#[ignore]`d test here is a demonstrated defect, not a
// style preference; its comment says which way the miss goes.

/// Un-wrapping is what `--fix` does to a token it calls code, so the whole
/// question for any document is: which tokens survive it?
fn surviving(doc: &str) -> String {
    unwrap_misplaced(doc, false).0
}

#[test]
fn a_fence_opens_at_the_content_column_of_every_list_marker_shape() {
    // spec: NS-49
    // The indent baseline, probed through documents rather than through a
    // helper: every list-marker shape puts its item's content in a
    // different column, and a fence written from that column is a fence
    // while the prose after the item is prose. The old classifier computed
    // that column by hand; the parser owns it now, so the assertion is
    // about the outcome and not about the arithmetic.
    for (marker, indent) in [
        ("- ", "  "),
        ("* ", "  "),
        ("+ ", "  "),
        ("-   ", "    "),
        ("1. ", "   "),
        ("1) ", "   "),
        ("10. ", "    "),
        ("1.  ", "    "),
        ("123456789. ", "           "),
        ("\t- ", "\t  "),
    ] {
        let doc = format!(
            "{marker}step:\n\n{indent}```sh\n{indent}echo {{{{ns:dev}}}}\n\
                 {indent}```\n\nprose {{{{ns:do}}}}\n"
        );
        assert_eq!(
            contexts(&doc),
            vec![
                ("dev".into(), NsContext::CodeBlock),
                ("do".into(), NsContext::Prose)
            ],
            "marker {marker:?}:\n{doc}"
        );
    }
    // Not markers: the text after them is an ordinary paragraph, so a
    // four-column line under one is a lazy continuation, not a fence base.
    for line in ["-item", "1.step", "text"] {
        let doc = format!("{line}\n\n    ```\n\nThen see {{{{ns:dev}}}}.\n");
        assert_eq!(
            contexts(&doc),
            vec![("dev".into(), NsContext::Prose)],
            "{line:?} opens no list, so the indented ``` is code, not a fence"
        );
    }
}

#[test]
fn a_tab_indented_block_is_code_at_document_level() {
    // spec: NS-49
    // The column count is only worth measuring if it reaches the decision:
    // one tab is a full indent, so the block below is code and its token is
    // un-wrapped, while the paragraph after it keeps its own. A tab counted
    // as one column would make the sample prose and let wrapping rewrite
    // the names in it.
    let doc = "Sample:\n\n\tmind learn {{ns:dev}}\n\nprose {{ns:do}}\n";
    assert_eq!(
        contexts(doc),
        vec![
            ("dev".into(), NsContext::CodeBlock),
            ("do".into(), NsContext::Prose)
        ]
    );
    let s = sibs(&["dev", "do"]);
    let (out, n) = templatize("Sample:\n\n\tmind learn dev\n\nprose do\n", &s);
    assert_eq!(n, 1, "only the prose mention is wrapped: {out}");
    assert!(out.contains("\tmind learn dev\n"), "{out}");
}

#[test]
fn a_blank_line_keeps_a_list_item_open_and_a_dedent_closes_it() {
    // spec: NS-49
    // The container stack, probed at its two decision points. An item holds
    // its blank lines, so the block after one is measured from the item's
    // content column; a non-blank line at a lower column leaves the item,
    // and leaves every item nested inside it.
    //
    // Item content at column 2 with a fence written at column 2: inside.
    let doc = "- item:\n\n  ```sh\n  echo {{ns:a}}\n  ```\n\n  Then {{ns:b}}.\n";
    assert_eq!(
        contexts(doc),
        vec![
            ("a".into(), NsContext::CodeBlock),
            ("b".into(), NsContext::Prose)
        ],
        "a blank line inside the item does not end it"
    );
    // Two levels of nesting, then one line back at column 0: both pop, so
    // the four-column line that follows is indented code again.
    let doc = "- outer\n  - inner\n\n    text {{ns:a}}\n\nback at zero\n\n    {{ns:b}} here\n";
    assert_eq!(
        contexts(doc),
        vec![
            ("a".into(), NsContext::Prose),
            ("b".into(), NsContext::CodeBlock)
        ],
        "the inner item's content column is 4, so `    text` is prose; after \
             the dedent the baseline is 0 again, so the same indent is code"
    );
    // Sibling items at the same column do not stack a deeper baseline: the
    // eight-column line under the second item is still indented code.
    let doc = "- one\n- two\n- three\n\n        {{ns:a}} deep\n";
    assert_eq!(contexts(doc), vec![("a".into(), NsContext::CodeBlock)]);
}

#[test]
fn an_escape_never_reaches_across_a_line_break() {
    // spec: NS-50
    // The backslash scan walks backwards over bytes; a line ending in a
    // backslash (a hard line break) must not escape the first backtick of
    // the next line, or a real span opener would be dropped and the token
    // *inside* it would read as prose and survive a `--fix` that should
    // have un-wrapped it. Checked in the direction that matters: the token
    // between the two runs is code.
    let doc = "A trailing backslash \\\nthen `run {{ns:dev}} now` here\n";
    assert_eq!(contexts(doc), vec![("dev".into(), NsContext::CodeSpan)]);
    // The same with CRLF: the byte before the backtick is `\n`, not `\\`.
    let doc = "A trailing backslash \\\r\nthen `run {{ns:dev}} now` here\r\n";
    assert_eq!(contexts(doc), vec![("dev".into(), NsContext::CodeSpan)]);
    // A hard line break written as two trailing spaces changes nothing.
    let doc = "Wrapped line  \nthen `run {{ns:dev}} now` here\n";
    assert_eq!(contexts(doc), vec![("dev".into(), NsContext::CodeSpan)]);
    // A backslash at the very start of the paragraph escapes the backtick
    // right after it, and the scan stops at the paragraph boundary rather
    // than reading backslashes out of the block above.
    let doc = "para one ends \\\n\n\\` opens nothing, so {{ns:dev}} is prose and `x` is a span\n";
    assert_eq!(contexts(doc), vec![("dev".into(), NsContext::Prose)]);
}

#[test]
fn an_escaped_backtick_closes_an_open_span_and_is_literal_after_it() {
    // spec: NS-50
    // The asymmetry, driven past the first span: escapes do not apply inside
    // a span, so `\`` closes one; the run after the close is a fresh opener
    // and *is* escape-checked, so an escaped one there opens nothing.
    let doc = "run `a \\` then {{ns:one}} and \\` still prose {{ns:two}} and `x`\n";
    assert_eq!(
        contexts(doc),
        vec![
            ("one".into(), NsContext::Prose),
            ("two".into(), NsContext::Prose)
        ],
        "the span is `a \\`; both later tokens sit in prose"
    );
    // Two backslashes escape the backslash, so the backtick is a live
    // opener again and the token between it and the next run is code.
    let doc = "literal \\\\` opens a span with {{ns:dev}} in it `\n";
    assert_eq!(contexts(doc), vec![("dev".into(), NsContext::CodeSpan)]);
    // Three backslashes: the backtick is escaped again.
    let doc = "literal \\\\\\` opens nothing, {{ns:dev}} is prose, `x` is a span\n";
    assert_eq!(contexts(doc), vec![("dev".into(), NsContext::Prose)]);
}

#[test]
fn a_word_after_a_multibyte_character_is_measured_in_bytes() {
    // spec: NS-46
    // Code-span ranges are byte offsets into the document, while `wrap_line`
    // walks the line by `char`. A single multi-byte character ahead of a
    // sibling name shifts one against the other, so a mention inside a span
    // would be wrapped (corrupting the sample) and one outside skipped.
    let doc = "R\u{e9}sum\u{e9}: run `mind learn {{ns:dev}}` then see {{ns:do}}.\n";
    assert_eq!(
        contexts(doc),
        vec![
            ("dev".into(), NsContext::CodeSpan),
            ("do".into(), NsContext::Prose)
        ]
    );
    let s = sibs(&["dev"]);
    let (out, n) = templatize("R\u{e9}sum\u{e9}: run `dev` then see dev.\n", &s);
    assert_eq!(n, 1, "only the mention outside the span is wrapped: {out}");
    assert_eq!(out, "R\u{e9}sum\u{e9}: run `dev` then see {{ns:dev}}.\n");
    // The same across a line break, where the offset is the line's own base.
    let (out, n) = templatize("caf\u{e9} `gh auth\ntoken` then dev.\n", &s);
    assert_eq!(n, 1, "{out}");
    assert_eq!(out, "caf\u{e9} `gh auth\ntoken` then {{ns:dev}}.\n");
}

#[test]
fn a_spaced_thematic_break_is_a_break_and_not_a_list_marker() {
    // spec: NS-49
    // `* * *` is a thematic break, and opens no container. The hand-rolled
    // classifier read it as a list marker and measured every line under it
    // from column 2, which made an indented code sample prose (wrapping
    // could rewrite a name inside it) and a two-column fence a no-op. Both
    // now read the way a renderer reads them, so both flip to code.
    let doc = "intro\n\n* * *\n\n    mind learn {{ns:dev}}\n";
    assert_eq!(
        contexts(doc),
        vec![("dev".into(), NsContext::CodeBlock)],
        "four columns under a break is an indented code block"
    );
    let s = sibs(&["dev"]);
    let (out, n) = templatize("intro\n\n* * *\n\n    mind learn dev\n", &s);
    assert_eq!(n, 0, "nothing in the code sample is wrapped: {out}");
    // A fence written at column 2 under the break is a top-level fence with
    // no container to end it, so it runs to the end of the document
    // (NS-47), exactly as one written at column 0 does.
    let doc = "intro\n\n* * *\n\n  ```\n\nThen see {{ns:dev}}.\n";
    assert_eq!(contexts(doc), vec![("dev".into(), NsContext::CodeBlock)]);
    // Closed, it bounds nothing after itself.
    let doc = "intro\n\n* * *\n\n  ```\n  echo hi\n  ```\n\nThen see {{ns:dev}}.\n";
    assert_eq!(contexts(doc), vec![("dev".into(), NsContext::Prose)]);
}

#[test]
fn a_fence_opened_on_a_list_marker_line_is_still_a_fence() {
    // spec: NS-47 NS-49
    // A fenced block may open on the same line as the list marker. The
    // classifier only looks for a delimiter at the *start* of a line, so it
    // reads the opener as prose and then reads the real closer as an
    // opener: from there the rest of the item is a code block and `--fix`
    // deletes every token in it.
    let doc = "Setup:\n\n- ```sh\n  mind sync\n  ```\n\n  Then see the {{ns:dev}} skill.\n";
    // NS-48 fails here too: every sibling mention in this document sits in
    // prose, yet `--fix` leaves a bare one behind.
    let s = sibs(&["dev"]);
    assert_eq!(
        unguarded_refs(&fix_passes(doc, &s), &s),
        Vec::<String>::new(),
        "NS-48"
    );
    assert_eq!(
        contexts(doc),
        vec![("dev".into(), NsContext::Prose)],
        "the item's trailing paragraph is prose, not code"
    );
    assert_eq!(surviving(doc), doc, "`--fix` must not touch it");
}

#[test]
fn a_thematic_break_ends_the_paragraph_a_code_span_may_cross() {
    // spec: NS-46
    // A code span may cross a line break inside one paragraph, so the run
    // it is matched over has to stop at every block boundary. A thematic
    // break (`***`) and a setext underline (`---`) both end the paragraph
    // above them, and neither is recognized, so a lone literal backtick in
    // that paragraph pairs with the opener of a real span two blocks later
    // and everything between them -- including a prose token -- reads as a
    // code span that `--fix` un-wraps.
    let doc = "Type a lone ` in prose\n---\nThen see {{ns:dev}} and run `mind sync`.\n";
    // NS-48 fails on the same documents: the mention is prose, and `--fix`
    // hands back the bare name the unguarded-reference check reports.
    let s = sibs(&["dev"]);
    assert_eq!(
        unguarded_refs(&fix_passes(doc, &s), &s),
        Vec::<String>::new(),
        "NS-48"
    );
    assert_eq!(
        contexts(doc),
        vec![("dev".into(), NsContext::Prose)],
        "setext"
    );
    assert_eq!(surviving(doc), doc);
    let doc = "Type a lone ` in prose\n***\nThen see {{ns:dev}} and run `mind sync`.\n";
    assert_eq!(
        contexts(doc),
        vec![("dev".into(), NsContext::Prose)],
        "break"
    );
    assert_eq!(surviving(doc), doc);
    // An HTML block interrupts a paragraph the same way.
    let doc = "Type a lone ` in prose\n<div>\nThen see {{ns:dev}} and run `mind sync`.\n";
    assert_eq!(
        contexts(doc),
        vec![("dev".into(), NsContext::Prose)],
        "html"
    );
    assert_eq!(surviving(doc), doc);
    // NS-48 fails on the same documents: the mention is prose, and `--fix`
    // hands back the bare name the unguarded-reference check reports.
    let s = sibs(&["dev"]);
    assert_eq!(
        unguarded_refs(&fix_passes(doc, &s), &s),
        Vec::<String>::new()
    );
}

#[test]
fn a_setext_heading_leaves_no_paragraph_open_behind_it() {
    // spec: NS-49
    // The lazy-continuation rule asks whether a paragraph is open above an
    // indented line. A setext heading closes the paragraph it is made of,
    // so the indented block after one is code; reading it as a lazy
    // continuation makes it prose, and wrapping then rewrites a bare name
    // inside a code sample.
    let doc = "Title\n---\n    mind learn {{ns:dev}}\n";
    assert_eq!(contexts(doc), vec![("dev".into(), NsContext::CodeBlock)]);
    let s = sibs(&["dev"]);
    let (out, n) = templatize("Title\n---\n    mind learn dev\n", &s);
    assert_eq!(n, 0, "nothing in the code block is wrapped: {out}");
    // A thematic break closes the paragraph above it for the same reason.
    let doc = "Some prose\n***\n    mind learn {{ns:dev}}\n";
    assert_eq!(contexts(doc), vec![("dev".into(), NsContext::CodeBlock)]);
}

#[test]
fn a_token_broken_across_a_line_break_is_left_alone() {
    // spec: NS-24 NS-46 NS-51
    // `expand` finds a `{{ns:}}` token document-wide, so a token split over
    // a line break is a live reference at install time. The line-by-line
    // wrapper swallowed the rest of the opening line looking for `}}`, then
    // treated the next line as ordinary prose and wrapped the name inside
    // the token, producing `{{ns:\n{{ns:dev}}}}`, which `install` rejects as
    // a bad reference (the source stops installing at all). The whole brace
    // span is copied verbatim now (NS-51), so the token is left as written.
    let s = sibs(&["dev"]);
    let doc = "see {{ns:\ndev }} for the handoff\n";
    let (out, n) = templatize(doc, &s);
    assert_eq!(n, 0, "a split token is left alone, not nested: {out}");
    assert_eq!(out, doc);
}

#[test]
fn a_fence_inside_a_blockquote_is_a_fence() {
    // spec: NS-47
    // Quoted code is code for both passes. `> ` before the delimiter used
    // to hide it, so the quoted block classified as prose throughout: that
    // cannot delete a token, but it is the same defect pointed the other
    // way, since wrapping rewrites a bare sibling name inside quoted code
    // and the rewritten sample is wrong for the reader and expands to a
    // prefixed name at install.
    let s = sibs(&["dev"]);
    let (out, n) = templatize("> ```sh\n> mind learn dev\n> ```\n", &s);
    assert_eq!(n, 0, "quoted code is not prose: {out}");
    assert_eq!(out, "> ```sh\n> mind learn dev\n> ```\n");
    let doc = "> ```sh\n> mind learn {{ns:dev}}\n> ```\n\nThen see {{ns:do}}.\n";
    assert_eq!(
        contexts(doc),
        vec![
            ("dev".into(), NsContext::CodeBlock),
            ("do".into(), NsContext::Prose)
        ]
    );
    // An indented code block inside a blockquote is code too, and quoted
    // prose around it is still prose (so its mentions are still wrapped).
    let doc = "> Sample:\n>\n>     mind learn {{ns:dev}}\n>\n> Then see {{ns:do}}.\n";
    assert_eq!(
        contexts(doc),
        vec![
            ("dev".into(), NsContext::CodeBlock),
            ("do".into(), NsContext::Prose)
        ]
    );
    let (out, n) = templatize(
        "> Sample:\n>\n>     mind learn dev\n>\n> Then see do.\n",
        &s,
    );
    assert_eq!(n, 0, "only `do` is a sibling here: {out}");
    let s2 = sibs(&["dev", "do"]);
    let (out, n) = templatize(
        "> Sample:\n>\n>     mind learn dev\n>\n> Then see do.\n",
        &s2,
    );
    assert_eq!(n, 1, "the quoted prose mention is wrapped: {out}");
    assert_eq!(
        out,
        "> Sample:\n>\n>     mind learn dev\n>\n> Then see {{ns:do}}.\n"
    );
}

#[test]
fn unwrap_misplaced_restores_words() {
    // spec: NS-24
    let doc = "prose {{ns:dev}}\n`{{ns:test}}`\n~/{{ns:dev}}\n";
    let (out, n) = unwrap_misplaced(doc, false);
    assert_eq!(
        n, 2,
        "code-span and path tokens un-wrapped, prose kept: {out}"
    );
    assert_eq!(out, "prose {{ns:dev}}\n`test`\n~/dev\n");
    // all_code: every token is misplaced.
    let (all, m) = unwrap_misplaced(doc, true);
    assert_eq!(m, 3);
    assert_eq!(all, "prose dev\n`test`\n~/dev\n");
}

// ---- outside-in third pass: constructs the parser swap did not exercise --
//
// Every case below is stated as what CommonMark says about the document,
// derived from the spec and not from the classifier's output, and then
// asserted in the direction that would corrupt a file: a prose token must
// survive `--fix`, a token in code must still be un-wrapped, and wrapping
// must never rewrite a name inside something a reader reads as code.

/// Does `templatize` rewrite `name` in `doc`? The one question wrapping
/// answers, asked without the caller having to spell out the whole rewrite.
fn wraps(doc: &str, name: &str) -> bool {
    let (out, n) = templatize(doc, &sibs(&[name]));
    assert!(n <= 1, "more than one wrap in:\n{doc}\n{out}");
    n == 1
}

#[test]
fn an_html_block_is_prose_and_its_preformatted_content_is_not_protected() {
    // spec: NS-46 NS-47
    // Characterization, not endorsement. A raw HTML block is not a code
    // block in CommonMark and the parser reports it as HTML, so the map
    // leaves it prose: a token in one survives `--fix` (the safe
    // direction), and a bare name in one is wrapped. That is right for a
    // `<div>` wrapper around prose and wrong for `<pre>`, whose content a
    // reader reads as a code sample exactly like a fence's. See the
    // report: the `<pre>` leg is a known gap, pinned here so a change to it
    // is a decision.
    //
    // The decision, taken with the NS-52 link fix and recorded here: leave
    // it. Calling a `<pre>`-led HTML block code would newly *delete* tokens
    // inside it (`--fix` un-wraps what it calls code), which is the
    // destructive direction, and the rule available is only CommonMark's
    // type-1 block condition -- a block that *begins* with `<pre>`. A
    // `<pre>` opened inside a `<div>` block, or inline in a paragraph, would
    // stay prose, so the inconsistency would survive in a shape at least as
    // common as the one fixed. NS-52 is the opposite case: a link is a
    // construct the parser hands over whole, so the rule is complete and
    // costs no deletion the destination did not already invite.
    let doc = "<div align=\"center\">\nSee {{ns:dev}} for details.\n</div>\n";
    assert_eq!(
        contexts(doc),
        vec![("dev".into(), NsContext::Prose)],
        "a token inside an HTML block survives --fix"
    );
    assert_eq!(surviving(doc), doc);
    // Wrapped, because the block is prose to the map.
    assert!(wraps("<div>\nHand off to dev.\n</div>\n", "dev"));
    // The gap: `<pre>` content is preformatted, and wrapping rewrites it.
    assert!(
        wraps("Sample:\n\n<pre>\nmind learn dev\n</pre>\n", "dev"),
        "known gap: a `<pre>` code sample is not protected the way a fence is"
    );
    // Inline HTML is prose either way, and a token beside it is prose.
    let doc = "A <b>bold</b> word, then {{ns:dev}} here.\n";
    assert_eq!(contexts(doc), vec![("dev".into(), NsContext::Prose)]);
    assert_eq!(surviving(doc), doc);
}

#[test]
fn an_html_block_bounds_the_paragraph_a_code_span_may_cross() {
    // spec: NS-46
    // A type-6 HTML block interrupts a paragraph, so an unmatched backtick
    // above one cannot pair with the opener of a real span below it. The
    // token between them is prose and `--fix` must leave it alone.
    let doc = "Type a lone ` in prose\n<div>\n</div>\n\n\
                   Then see {{ns:dev}} and run `mind sync`.\n";
    assert_eq!(contexts(doc), vec![("dev".into(), NsContext::Prose)]);
    assert_eq!(surviving(doc), doc);
}

#[test]
fn a_link_is_prose_and_its_text_is_what_wrapping_is_meant_to_reach() {
    // spec: NS-24 INIT-5
    // A link carries no code, so a token anywhere in one is prose and
    // `--fix` deletes nothing: that is the direction that matters. A URL
    // path segment is held back by the path-adjacency rule rather than by
    // the structure map, and the link text is genuine prose that wrapping
    // is supposed to rewrite.
    let doc = "See [the docs](https://example.com/x) and {{ns:dev}}.\n";
    assert_eq!(contexts(doc), vec![("dev".into(), NsContext::Prose)]);
    assert_eq!(surviving(doc), doc);
    assert!(
        !wraps("See [the docs](https://example.com/dev).\n", "dev"),
        "a name after a `/` is path-adjacent and is left alone"
    );
    let (out, n) = templatize("See [the dev skill](x.md).\n", &sibs(&["dev"]));
    assert_eq!(n, 1);
    assert_eq!(out, "See [the {{ns:dev}} skill](x.md).\n");
}

#[test]
fn wrapping_leaves_link_syntax_alone() {
    // spec: NS-24 NS-52 INIT-5
    // The structure map calls a byte code only when a code block or a code
    // span claims it, so everything a link is made of except its text is
    // prose to wrapping: `[label]: url` at the top of a document, the
    // `[label]` of a reference link, and a relative destination. Wrapping a
    // sibling name in any of them rewrites markdown syntax in the author's
    // working tree -- the reference stops resolving and the file renders
    // with a literal `[{{ns:name}}]` -- which is a file rewrite of the same
    // class as the misclassified fences, reached through the wrapping pass
    // instead of the un-wrapping one.
    let s = sibs(&["dev"]);
    for doc in [
        "[dev]: https://example.com/x\n\nSee [the docs][dev].\n",
        "See [the docs](dev.md).\n",
    ] {
        assert_eq!(
            templatize(doc, &s),
            (doc.to_string(), 0),
            "link syntax must not be rewritten"
        );
    }
}

#[test]
fn every_part_of_a_link_but_its_text_is_syntax() {
    // spec: NS-52
    // The rule the map now states, walked over each part of a link in turn.
    // A destination, a title, a reference label, and a link reference
    // definition are markdown syntax: a sibling name in one is not a prose
    // reference and wrapping must decline it. The visible text of an inline
    // or full-reference link is prose and stays wrappable, because a sibling
    // named there is a real reference to it.
    let s = sibs(&["dev"]);
    for doc in [
        // Inline destination, relative and absolute, with and without a
        // path separator to fall back on.
        "See [the docs](dev.md).\n",
        "See [the docs](docs/dev.md).\n",
        "See [the docs](https://example.com/x#dev).\n",
        // Title, in each of CommonMark's three quotings.
        "See [the docs](x.md \"the dev notes\").\n",
        "See [the docs](x.md 'the dev notes').\n",
        "See [the docs](x.md (the dev notes)).\n",
        // Reference label, and the definition that resolves it.
        "See [the docs][dev].\n\n[dev]: https://example.com/x\n",
        "[dev]: https://example.com/x \"the dev notes\"\n\nSee [the docs][dev].\n",
        // A shortcut and a collapsed link resolve by their own text, so the
        // text is the label and rewriting it breaks the link too.
        "[dev]: https://example.com/x\n\nSee [dev] for details.\n",
        "[dev]: https://example.com/x\n\nSee [dev][] for details.\n",
        // An image is the same construct: its destination is a path.
        "![the diagram](dev.png)\n",
        // An email autolink renders its own destination as its text.
        "Mail <dev@example.com> about it.\n",
        // A URL autolink does too. This spelling puts the name where no
        // path separator touches it, so the path rule (NS-24) cannot be
        // what declines the wrap: only the autolink rule can.
        "See <https://example.com?q=dev> now.\n",
        "Mail <mailto:dev@example.com> about it.\n",
    ] {
        assert_eq!(
            templatize(doc, &s),
            (doc.to_string(), 0),
            "link syntax must not be rewritten:\n{doc}"
        );
    }
    // The other direction, so the rule is not "links are untouchable": the
    // visible text of an inline link and of a full reference link is prose,
    // and a sibling named there is wrapped.
    let (out, n) = templatize("See [the dev skill](x.md).\n", &s);
    assert_eq!(n, 1, "{out}");
    assert_eq!(out, "See [the {{ns:dev}} skill](x.md).\n");
    let (out, n) = templatize("See [the dev skill][docs].\n\n[docs]: x.md\n", &s);
    assert_eq!(n, 1, "{out}");
    assert_eq!(out, "See [the {{ns:dev}} skill][docs].\n\n[docs]: x.md\n");
    // Emphasis inside link text does not make the text syntax again.
    let (out, n) = templatize("See [the **dev** skill](x.md).\n", &s);
    assert_eq!(n, 1, "{out}");
    assert_eq!(out, "See [the **{{ns:dev}}** skill](x.md).\n");
    // And a link is inline structure, so nothing after it changes: the
    // paragraph beside one is still prose.
    let (out, n) = templatize("See [the docs](dev.md), then dev.\n", &s);
    assert_eq!(n, 1, "only the mention outside the link: {out}");
    assert_eq!(out, "See [the docs](dev.md), then {{ns:dev}}.\n");
}

#[test]
fn a_token_in_link_syntax_is_misplaced_and_fix_takes_it_out() {
    // spec: NS-52 NS-24
    // The un-wrapping direction of the same rule. A `{{ns:}}` token in a
    // destination or a label expands at install to the referent's effective
    // name (NS-11), which under a prefix is a destination and a label that
    // no longer resolve -- the same failure a token beside a path separator
    // has, so it is reported as one and `--fix` takes it back out. The two
    // passes agree afterwards, since wrapping declines to put it back.
    let s = sibs(&["dev"]);
    for (doc, fixed) in [
        (
            "See [the docs]({{ns:dev}}.md) now.\n",
            "See [the docs](dev.md) now.\n",
        ),
        (
            "See [the docs](x.md \"{{ns:dev}} notes\") now.\n",
            "See [the docs](x.md \"dev notes\") now.\n",
        ),
        (
            "[{{ns:dev}}]: https://example.com/x\n\nSee [the docs][{{ns:dev}}].\n",
            "[dev]: https://example.com/x\n\nSee [the docs][dev].\n",
        ),
    ] {
        assert!(
            contexts(doc)
                .iter()
                .all(|(name, ctx)| name == "dev" && *ctx == NsContext::Path),
            "every token here is misplaced link syntax: {:?}",
            contexts(doc)
        );
        assert_eq!(surviving(doc), fixed, "`--fix` must un-wrap it");
        assert_eq!(fix_passes(doc, &s), fixed, "and must not put it back");
        assert_eq!(fix_passes(fixed, &s), fixed, "idempotent");
    }
}

#[test]
fn a_link_only_mention_is_no_longer_a_false_positive() {
    // spec: NS-48 NS-52 NS-55
    // A name reachable only as a destination or a label: wrapping still has
    // no move on it, since wrapping it would break the link, but
    // structure-aware `unguarded_refs` (NS-55) now reads the same link-syntax
    // cell and no longer reports it either -- it was never a real reference
    // there. NS-48 no longer names this a false positive: there is nothing
    // left to report.
    let s = sibs(&["dev"]);
    for doc in [
        "See [the docs](dev.md).\n",
        "[dev]: https://example.com/x\n\nSee [the docs][dev].\n",
    ] {
        let fixed = fix_passes(doc, &s);
        assert_eq!(fixed, doc, "wrapping must not rewrite link syntax: {fixed}");
        assert_eq!(
            unguarded_refs(&fixed, &s),
            Vec::<String>::new(),
            "link syntax is not a reference and is no longer reported: {fixed}"
        );
    }
}

#[test]
fn a_list_only_interrupts_a_paragraph_when_commonmark_says_it_does() {
    // spec: NS-49
    // A bullet item, and an ordered item numbered 1, may interrupt a
    // paragraph; an ordered item numbered anything else may not, so it is a
    // lazy continuation of the paragraph and opens no container. That
    // decides the indent baseline for the block below, and so decides
    // whether a four-column code sample is a code sample.
    //
    // `2.` does not interrupt: the baseline stays 0, four columns is an
    // indented code block, and the name in it must not be wrapped.
    let doc = "Intro line\n2. Step:\n\n    mind learn {{ns:dev}}\n";
    assert_eq!(contexts(doc), vec![("dev".into(), NsContext::CodeBlock)]);
    assert!(!wraps(
        "Intro line\n2. Step:\n\n    mind learn dev\n",
        "dev"
    ));
    // `1.` does interrupt: content starts at column 3, so a line at column
    // 4 is one past it -- a paragraph inside the item, which is prose.
    let doc = "Intro line\n1. Step:\n\n    mind learn {{ns:dev}}\n";
    assert_eq!(contexts(doc), vec![("dev".into(), NsContext::Prose)]);
    assert!(wraps("Intro line\n1. Step:\n\n    mind learn dev\n", "dev"));
    // A bullet interrupts too, and eight columns is four past its content
    // column, so the sample inside the item is code again.
    let doc = "Intro line\n- Step:\n\n      mind learn {{ns:dev}}\n";
    assert_eq!(contexts(doc), vec![("dev".into(), NsContext::CodeBlock)]);
}

#[test]
fn an_atx_heading_is_prose_and_bounds_an_inline_run() {
    // spec: NS-46
    // A heading's closing hash sequence is not content, and a heading is
    // its own block: an unmatched backtick in one cannot pair with a run in
    // the paragraph after it, so the token between them is prose.
    let doc = "## Hand off to {{ns:dev}} ##\n";
    assert_eq!(contexts(doc), vec![("dev".into(), NsContext::Prose)]);
    let (out, n) = templatize("## Hand off to dev ##\n", &sibs(&["dev"]));
    assert_eq!(n, 1);
    assert_eq!(out, "## Hand off to {{ns:dev}} ##\n");
    let doc = "# A lone ` in a heading\nThen see {{ns:dev}} and run `x`.\n";
    assert_eq!(contexts(doc), vec![("dev".into(), NsContext::Prose)]);
    assert_eq!(surviving(doc), doc);
    // Seven hashes is not a heading, and no space after the hashes is not
    // one either: both are ordinary paragraphs, and still prose.
    for doc in ["####### {{ns:dev}} here\n", "#{{ns:dev}} here\n"] {
        assert_eq!(
            contexts(doc),
            vec![("dev".into(), NsContext::Prose)],
            "{doc}"
        );
    }
}

#[test]
fn a_nested_blockquote_carries_its_code_block_like_any_other_container() {
    // spec: NS-47 NS-49
    // One `>` was already covered; two is where a container stack that
    // only tracks one level shows up. The quoted fence is code and the
    // quoted prose after it is prose, in both directions.
    let doc = "> > ```sh\n> > mind learn {{ns:dev}}\n> > ```\n>\n> Then see {{ns:do}}.\n";
    assert_eq!(
        contexts(doc),
        vec![
            ("dev".into(), NsContext::CodeBlock),
            ("do".into(), NsContext::Prose)
        ]
    );
    let s = sibs(&["dev", "do"]);
    let (out, n) = templatize(
        "> > ```sh\n> > mind learn dev\n> > ```\n>\n> Then see do.\n",
        &s,
    );
    assert_eq!(n, 1, "only the quoted prose mention is wrapped: {out}");
    assert_eq!(
        out,
        "> > ```sh\n> > mind learn dev\n> > ```\n>\n> Then see {{ns:do}}.\n"
    );
    // A list item inside a blockquote composes the same way.
    let doc = "> - item:\n>\n>   ```sh\n>   echo {{ns:dev}}\n>   ```\n>\n>   Then {{ns:do}}.\n";
    assert_eq!(
        contexts(doc),
        vec![
            ("dev".into(), NsContext::CodeBlock),
            ("do".into(), NsContext::Prose)
        ]
    );
}

#[test]
fn a_table_cell_cannot_hold_a_code_block() {
    // spec: NS-46 NS-47
    // A fence delimiter inside a table cell is inline text, not a block
    // opener, so it cannot swallow the rest of the table. A matched run in
    // one cell is still a span.
    let doc = "| a | b |\n|---|---|\n| ``` | see {{ns:dev}} |\n| x | and {{ns:do}} |\n";
    assert_eq!(
        contexts(doc),
        vec![
            ("dev".into(), NsContext::Prose),
            ("do".into(), NsContext::Prose)
        ]
    );
    assert_eq!(surviving(doc), doc);
    // A pipe inside a code span does not split the cell, and the token in
    // that span is still code.
    let doc = "| a | `x | {{ns:dev}}` |\n|---|---|\n| c | {{ns:do}} |\n";
    assert_eq!(
        contexts(doc),
        vec![
            ("dev".into(), NsContext::CodeSpan),
            ("do".into(), NsContext::Prose)
        ]
    );
}

#[test]
fn a_hard_line_break_does_not_stop_the_block_below_it() {
    // spec: NS-47 NS-50
    // A fenced block may interrupt a paragraph, including one whose last
    // line ends in a hard break. Both hard-break spellings are checked,
    // because the backslash one is also what the escape rule looks at.
    for br in ["\\", "  "] {
        let doc =
            format!("Line one{br}\n```sh\nmind learn {{{{ns:dev}}}}\n```\n\nThen {{{{ns:do}}}}.\n");
        assert_eq!(
            contexts(&doc),
            vec![
                ("dev".into(), NsContext::CodeBlock),
                ("do".into(), NsContext::Prose)
            ],
            "break {br:?}"
        );
    }
    // And a hard break inside a paragraph does not end the span a code
    // span opened before it.
    let doc = "run `gh auth\\\ntoken {{ns:dev}}` now\n";
    assert_eq!(contexts(doc), vec![("dev".into(), NsContext::CodeSpan)]);
}

#[test]
fn a_loose_list_item_is_prose_and_a_tight_one_is_too() {
    // spec: NS-49
    // Tightness changes the events a parser emits (a tight item has no
    // Paragraph), which is exactly the sort of difference a map keyed on
    // events can trip over. Neither shape may change what is code.
    let tight = "- see {{ns:dev}}\n- run `{{ns:do}}`\n";
    let loose = "- see {{ns:dev}}\n\n- run `{{ns:do}}`\n";
    for doc in [tight, loose] {
        assert_eq!(
            contexts(doc),
            vec![
                ("dev".into(), NsContext::Prose),
                ("do".into(), NsContext::CodeSpan)
            ],
            "{doc}"
        );
    }
    let s = sibs(&["dev", "do"]);
    for doc in ["- see dev\n- run `do`\n", "- see dev\n\n- run `do`\n"] {
        let (out, n) = templatize(doc, &s);
        assert_eq!(n, 1, "only the prose mention is wrapped: {out}");
        assert!(out.contains("`do`"), "the span is untouched: {out}");
    }
}

#[test]
fn an_autolink_is_prose_and_a_url_path_segment_is_not_wrapped() {
    // spec: NS-24
    // An autolink's URL is not code, so the only thing keeping a sibling
    // name in one from being rewritten is the path-adjacency rule (NS-24).
    // It covers every segment of a URL path and the host, because both
    // abut a `/`.
    assert!(!wraps("See <https://example.com/dev> now.\n", "dev"));
    assert!(!wraps("See <https://example.com/dev/x> now.\n", "dev"));
    assert!(!wraps("See <https://dev.example.com/> now.\n", "dev"));
    // A token in an autolink is prose and survives, which is what matters
    // for `--fix`: it deletes nothing here.
    let doc = "See <https://example.com/{{ns:dev}}> now.\n";
    assert_eq!(contexts(doc), vec![("dev".into(), NsContext::Path)]);
    // An entity reference is ordinary text and changes nothing around it.
    let doc = "A &amp; B, then {{ns:dev}} and `{{ns:do}}`.\n";
    assert_eq!(
        contexts(doc),
        vec![
            ("dev".into(), NsContext::Prose),
            ("do".into(), NsContext::CodeSpan)
        ]
    );
}

#[test]
fn a_three_backtick_run_carrying_a_backtick_is_a_span_and_not_a_fence() {
    // spec: NS-47
    // The NS-47 clause about a backtick opener's info string, at the run
    // length where it can actually bite. The existing test for it uses a
    // two-backtick run, which is not a fence opener at any length, so it
    // cannot tell a correct reading from one that ignores the clause. A
    // three-backtick run carrying another backtick is the real case: it is
    // a code span, so it opens nothing and the prose below it is prose.
    let doc = "```a ` b``` opens nothing\n\nprose {{ns:dev}} here\n";
    assert_eq!(contexts(doc), vec![("dev".into(), NsContext::Prose)]);
    assert_eq!(surviving(doc), doc);
    // The counterpart: the same run with a backtick-free info string is a
    // fence opener, it never closes, and the token below it is code.
    let doc = "```a b\nstill fenced {{ns:dev}}\n";
    assert_eq!(contexts(doc), vec![("dev".into(), NsContext::CodeBlock)]);
    // And a tilde opener may carry a backtick in its info string.
    let doc = "~~~a ` b\n{{ns:dev}}\n~~~\nprose {{ns:do}}\n";
    assert_eq!(
        contexts(doc),
        vec![
            ("dev".into(), NsContext::CodeBlock),
            ("do".into(), NsContext::Prose)
        ]
    );
}

#[test]
fn a_thematic_break_of_any_spelling_opens_no_list() {
    // spec: NS-49
    // The deleted marker test asserted that `---`, `***` and a spaced
    // `* * *` are not list markers. A thematic break takes precedence over
    // a list item in CommonMark, so none of these lifts the indent
    // baseline, and the four-column block under each is an indented code
    // block whose mention wrapping must not rewrite.
    for brk in ["---", "***", "___", "* * *", "- - -", "  ***"] {
        let doc = format!("intro\n\n{brk}\n\n    mind learn {{{{ns:dev}}}}\n");
        assert_eq!(
            contexts(&doc),
            vec![("dev".into(), NsContext::CodeBlock)],
            "break {brk:?}"
        );
        assert!(
            !wraps(&format!("intro\n\n{brk}\n\n    mind learn dev\n"), "dev"),
            "break {brk:?}"
        );
    }
}

#[test]
fn no_construct_leaks_its_code_into_the_prose_paragraph_after_it() {
    // spec: NS-46 NS-47 NS-48 NS-49 NS-50
    // The systematic form of every bug filed against this classifier: a
    // construct opens something it should not, or fails to close something
    // it should, and the *next* paragraph reads as code -- so `--fix`
    // deletes the token in it. Rather than hand-pick the constructs that
    // have already bitten, run the whole catalogue of them past one prose
    // paragraph and require, for each, that the token survives, that the
    // bare mention beside it is wrapped, and that NS-48 holds.
    let s = sibs(&["dev", "do"]);
    for prefix in [
        "",
        "# Heading\n\n",
        "## Heading ##\n\n",
        "Setext\n---\n\n",
        "***\n\n",
        "* * *\n\n",
        "```sh\nmind sync\n```\n\n",
        "````md\n```sh\nmind sync\n```\n````\n\n",
        "~~~text\n```\n~~~\n\n",
        "```a ` b``` is a span\n\n",
        "    indented code\n\n",
        "\ttab indented code\n\n",
        "> quoted prose\n\n",
        "> ```sh\n> mind sync\n> ```\n\n",
        "> > ```sh\n> > mind sync\n> > ```\n\n",
        "- item\n- item\n\n",
        "- item:\n\n  ```sh\n  mind sync\n  ```\n\n",
        "1.  item:\n\n    ```sh\n    mind sync\n    ```\n\n",
        "- ```sh\n  mind sync\n  ```\n\n",
        "| a | b |\n|---|---|\n| `x` | y |\n\n",
        "<div>\nraw html\n</div>\n\n",
        "<https://example.com/x>\n\n",
        "[label]: https://example.com/x\n\n",
        "Escape a backtick as \\` in prose.\n\n",
        "A lone ` backtick in prose.\n\n",
        "Trailing backslash \\\n\n",
        "Trailing spaces  \n\n",
        "---\nname: thing\ndescription: x\n---\n",
        "Run `gh auth\ntoken --hostname x` inline.\n\n",
        "``a ` b`` is a span.\n\n",
        "Text with {{tools:x}} and {{self}} tokens.\n\n",
    ] {
        // Direction one: an existing prose token must survive `--fix`.
        let doc = format!("{prefix}Then see the {{{{ns:dev}}}} skill.\n");
        assert_eq!(
            contexts(&doc),
            vec![("dev".into(), NsContext::Prose)],
            "prefix {prefix:?} leaked into the paragraph after it:\n{doc}"
        );
        assert_eq!(surviving(&doc), doc, "prefix {prefix:?}");
        // Direction two: a bare mention there must be wrapped, and the
        // result must satisfy NS-48.
        let bare = format!("{prefix}Then see the do skill.\n");
        let fixed = fix_passes(&bare, &s);
        assert!(
            fixed.contains("{{ns:do}} skill"),
            "prefix {prefix:?} kept wrapping from reaching prose:\n{fixed}"
        );
        assert_eq!(
            unguarded_refs(&fixed, &sibs(&["do"])),
            Vec::<String>::new(),
            "prefix {prefix:?} left an unguarded reference:\n{fixed}"
        );
    }
}

// ---- the hand-rolled remnants: frontmatter, and the brace-span copier ----

#[test]
fn frontmatter_delimiters_are_read_at_their_documented_edges() {
    // spec: NS-24 NS-47
    // `mark_frontmatter` is the one part of the structural read that is
    // still hand-rolled, so its edges are pinned directly: the block opens
    // only on the first line, either delimiter may carry trailing
    // whitespace, the closer need not end in a newline, and the body after
    // it is ordinary markdown.
    let s = sibs(&["dev", "do"]);
    // No trailing newline anywhere: the closer is still a closer.
    assert!(!wraps("---\nname: dev\n---", "dev"));
    // Trailing whitespace on both delimiters, and a body that is wrapped.
    let (out, n) = templatize("---  \nname: dev\n--- \nsee do\n", &s);
    assert_eq!(n, 1, "only the body mention is wrapped: {out}");
    assert_eq!(out, "---  \nname: dev\n--- \nsee {{ns:do}}\n");
    // A closer with no trailing newline still ends the block, so the body
    // that follows it on the same read is markdown.
    let (out, n) = templatize("---\nname: dev\n---\nsee do", &s);
    assert_eq!(n, 1, "{out}");
    assert_eq!(out, "---\nname: dev\n---\nsee {{ns:do}}");
    // Degenerate inputs: no panic, no rewrite.
    for doc in ["", "---", "---\n", "\n", "   \n"] {
        assert_eq!(templatize(doc, &s), (doc.to_string(), 0), "{doc:?}");
        assert!(scan_ns_refs(doc).is_empty(), "{doc:?}");
    }
}

#[test]
fn an_unterminated_frontmatter_block_swallows_the_whole_document() {
    // spec: NS-24 NS-47 NS-56
    // Characterization of the documented "runs to the end of the document"
    // rule, in the shape where it costs something. A file whose leading
    // `---` never closes is frontmatter throughout, so every line in it that
    // is not `description:` is a structured field: wrapping rewrites nothing
    // there (NS-56 opens up only the `description:` value) and every token in
    // it classifies prose, so it survives `--fix` (NS-24). Nothing is
    // deleted, which is the direction that matters.
    let s = sibs(&["dev"]);
    let doc = "---\nname: thing\ndescription: x\n\nSee dev in the body.\n";
    assert_eq!(templatize(doc, &s), (doc.to_string(), 0));
    let tokenized = "---\nname: thing\n\nSee {{ns:dev}} in the body.\n";
    assert_eq!(contexts(tokenized), vec![("dev".into(), NsContext::Prose)]);
    assert_eq!(surviving(tokenized), tokenized);
    assert_eq!(
        unguarded_refs(&fix_passes(doc, &s), &s),
        Vec::<String>::new(),
        "and the structure-aware check does not report what wrapping declines"
    );
    // The same rule read the other way: a leading `---` that the author
    // meant as a thematic break opens a frontmatter block, and a later one
    // closes it, so the text between them is read as structured frontmatter
    // and is never wrapped, while the ordinary markdown body after the close
    // is.
    let doc = "---\n\nIntro mentioning dev.\n\n---\n\nBody mentioning dev.\n";
    let (out, n) = templatize(doc, &s);
    assert_eq!(n, 1, "only the text past the second delimiter: {out}");
    assert_eq!(
        out,
        "---\n\nIntro mentioning dev.\n\n---\n\nBody mentioning {{ns:dev}}.\n"
    );
}

#[test]
fn a_setext_underline_is_not_mistaken_for_a_frontmatter_delimiter() {
    // spec: NS-47
    // The block opens only on the document's first line, so a `---` used
    // as a setext underline further down is markdown, not a delimiter, and
    // the heading text above it is prose.
    let s = sibs(&["dev", "do"]);
    let (out, n) = templatize("Title\n---\nSee dev here.\n", &s);
    assert_eq!(n, 1, "{out}");
    assert_eq!(out, "Title\n---\nSee {{ns:dev}} here.\n");
    // The heading text itself is prose and is wrapped like any other.
    let (out, n) = templatize("dev\n---\nSee do here.\n", &s);
    assert_eq!(n, 2, "{out}");
    assert_eq!(out, "{{ns:dev}}\n---\nSee {{ns:do}} here.\n");
}

#[test]
fn a_utf8_bom_does_not_expose_the_frontmatter_to_wrapping() {
    // spec: NS-24
    // `frontmatter.rs` strips a leading BOM before its delimiter check
    // (DSC-23), so a BOM-prefixed SKILL.md is a valid item whose `name:`
    // field mind reads. `mark_frontmatter` does not strip it, so the
    // opening `---` fails its `== "---"` test, the whole file is parsed as
    // markdown, and the frontmatter becomes a setext heading whose text is
    // prose -- which wrapping then rewrites, turning the item's declared
    // name into a token. NS-24 names that field as the one place wrapping
    // must never touch.
    let doc = "\u{feff}---\nname: dev\ndescription: x\n---\nBody text.\n";
    assert_eq!(
        templatize(doc, &sibs(&["dev"])),
        (doc.to_string(), 0),
        "the `name:` field must survive a BOM"
    );
}

#[test]
fn a_bom_is_stripped_without_shifting_any_offset() {
    // spec: NS-47 NS-24
    // The other half of the BOM fix: stripping it must not move the map. The
    // BOM is three bytes ahead of the opening delimiter, so a strip that
    // forgot to add them back would shift every body offset by three and the
    // tokens below -- flush against a code span's delimiters on both sides --
    // would classify wrong in one direction or the other.
    let doc = "\u{feff}---\nname: thing\ndescription: caf\u{e9}\n---\n\
                   `x`{{ns:dev}} and `{{ns:do}}`\n";
    assert_eq!(
        contexts(doc),
        vec![
            ("dev".into(), NsContext::Prose),
            ("do".into(), NsContext::CodeSpan)
        ]
    );
    assert_eq!(
        surviving(doc),
        "\u{feff}---\nname: thing\ndescription: caf\u{e9}\n---\n\
             `x`{{ns:dev}} and `do`\n"
    );
    // The body after a BOM-prefixed frontmatter block is ordinary markdown,
    // so a bare mention in it is still wrapped: the strip protects the
    // `name:` field without turning the rest of the file into a dead zone.
    // The `description:` mention is wrapped too (NS-56): only `name:` is
    // exempt.
    let s = sibs(&["dev"]);
    let (out, n) = templatize(
        "\u{feff}---\nname: thing\ndescription: hands off to dev\n---\nSee dev here.\n",
        &s,
    );
    assert_eq!(n, 2, "the description mention and the body mention: {out}");
    assert_eq!(
        out,
        "\u{feff}---\nname: thing\ndescription: hands off to {{ns:dev}}\n---\n\
             See {{ns:dev}} here.\n"
    );
    // A BOM on a file with no frontmatter opens no block: the first line is
    // markdown and its mention is wrapped.
    let (out, n) = templatize("\u{feff}# Title\n\nSee dev here.\n", &s);
    assert_eq!(n, 1, "{out}");
    assert_eq!(out, "\u{feff}# Title\n\nSee {{ns:dev}} here.\n");
}

#[test]
fn the_frontmatter_shift_keeps_every_body_offset_exact() {
    // spec: NS-46 NS-47
    // The body is parsed as its own document and every range is shifted
    // back by the frontmatter's byte length, so a multi-byte character in
    // the frontmatter is where an off-by-one would land. The tokens below
    // sit flush against a code span's delimiters in both directions, so a
    // shift of one byte either way flips one of them.
    let doc = "---\ndescription: caf\u{e9} r\u{e9}sum\u{e9} \u{1d400}\n---\n\
                   `x`{{ns:dev}} and `{{ns:do}}`{{ns:dev}}\n";
    assert_eq!(
        contexts(doc),
        vec![
            ("dev".into(), NsContext::Prose),
            ("do".into(), NsContext::CodeSpan),
            ("dev".into(), NsContext::Prose)
        ]
    );
    assert_eq!(
        surviving(doc),
        "---\ndescription: caf\u{e9} r\u{e9}sum\u{e9} \u{1d400}\n---\n\
                   `x`{{ns:dev}} and `do`{{ns:dev}}\n"
    );
    // The same with a multi-byte character in the body, ahead of the span.
    let doc = "---\nname: thing\n---\nCaf\u{e9} \u{1d400}: `x`{{ns:dev}} and `{{ns:do}}`\n";
    assert_eq!(
        contexts(doc),
        vec![
            ("dev".into(), NsContext::Prose),
            ("do".into(), NsContext::CodeSpan)
        ]
    );
    // CRLF frontmatter shifts by one more byte per line, and the body
    // classification must not move with it.
    let doc = "---\r\ndescription: caf\u{e9}\r\n---\r\n`x`{{ns:dev}} and `{{ns:do}}`\r\n";
    assert_eq!(
        contexts(doc),
        vec![
            ("dev".into(), NsContext::Prose),
            ("do".into(), NsContext::CodeSpan)
        ]
    );
}

#[test]
fn an_unterminated_brace_span_stops_wrapping_at_the_document_level() {
    // spec: NS-51
    // The behavior change NS-51 brought with it: the brace-span copier is
    // document-wide, not line-local, so a stray `{{` copies everything up
    // to the next `}}` anywhere in the file -- and, with no `}}` at all,
    // the whole remainder. That can only *suppress* a wrap, never create
    // or delete one, which is why it is acceptable; pinned so the blast
    // radius is a decision.
    let s = sibs(&["dev", "do"]);
    // No closing `}}` at all: everything after the stray `{{` is verbatim.
    let doc = "Use {{ v } here. Then hand off to dev.\n";
    assert_eq!(templatize(doc, &s), (doc.to_string(), 0));
    // A `}}` further down closes the copied span, and wrapping resumes
    // after it -- so the mention before it is skipped and the one after is
    // not. Line-local consumption used to skip only the first line.
    let doc = "Use {{ v } then dev. Later {{ns:do}} ends it. And dev again.\n";
    let (out, n) = templatize(doc, &s);
    assert_eq!(n, 1, "{out}");
    assert_eq!(
        out,
        "Use {{ v } then dev. Later {{ns:do}} ends it. And {{ns:dev}} again.\n"
    );
    // A word ending exactly at a `{{` is still emitted, and still wrapped.
    assert_eq!(
        templatize("see dev{{", &s),
        ("see {{ns:dev}}{{".to_string(), 1)
    );
    // The pass pair still settles on the same shape, so a stray `{{` does
    // not make `--fix` oscillate.
    let doc = "Use {{ v } then `{{ns:dev}}` here, and do.\n";
    let once = fix_passes(doc, &s);
    assert_eq!(once, fix_passes(&once, &s), "{once}");
}

#[test]
fn a_path_adjacent_mention_is_no_longer_a_false_positive() {
    // spec: NS-48 NS-24 NS-55
    // A path-adjacent mention: wrapping still declines it (NS-24) --
    // wrapping `~/{{ns:dev}}` would rewrite a path -- but structure-aware
    // `unguarded_refs` (NS-55) shares the same path-adjacency test and no
    // longer reports it either, so `--fix` is not asked to clear a mention
    // that was never a real reference to begin with.
    let s = sibs(&["dev"]);
    for doc in [
        "Config lives in ~/dev now.\n",
        "Config lives in etc/dev/x now.\n",
    ] {
        let fixed = fix_passes(doc, &s);
        assert_eq!(fixed, doc, "wrapping must not rewrite a path: {fixed}");
        assert_eq!(
            unguarded_refs(&fixed, &s),
            Vec::<String>::new(),
            "a path-adjacent mention is not a reference and is no longer reported: {fixed}"
        );
    }
    // The proof that it is the path rule and not a structural miss: the
    // same name one space away from the separator is wrapped.
    assert!(wraps("Config lives in ~/ dev now.\n", "dev"));
}

#[test]
fn a_token_on_a_delimiter_line_survives_an_all_code_un_wrap() {
    // spec: NS-47 NS-24
    // Characterization of the `all_code` leg, which `review` uses for a
    // non-markdown file (a shell script, say): the structure map is still a
    // markdown map, so a line in the script that happens to look like a
    // fence delimiter is `Skip`, and a token on it is not reported and so
    // not un-wrapped -- even though `all_code` means "un-wrap everything".
    // Not destructive (a leftover token still expands at install, NS-11),
    // but the cleanup is incomplete, and it is incomplete only for lines
    // that a markdown parser would read as structure.
    let script = "#!/bin/sh\n# hand off to {{ns:dev}}\ncat <<'EOF'\n\
                      ```{{ns:do}}\nEOF\n";
    let (out, n) = unwrap_misplaced(script, true);
    assert_eq!(n, 1, "only the token off the delimiter line: {out}");
    assert_eq!(
        out,
        "#!/bin/sh\n# hand off to dev\ncat <<'EOF'\n```{{ns:do}}\nEOF\n"
    );
    // A script with no delimiter-shaped line is cleaned completely.
    let script = "#!/bin/sh\n# hand off to {{ns:dev}}\nrun {{ns:do}}\n";
    assert_eq!(
        unwrap_misplaced(script, true),
        ("#!/bin/sh\n# hand off to dev\nrun do\n".to_string(), 2)
    );
}

// ---- indentation coverage the removed helper tests used to carry --------

#[test]
fn the_space_run_after_a_list_marker_sets_the_content_column() {
    // spec: NS-49
    // What the deleted `list_item_content_col` cases asserted about the
    // marker's own spacing, restated as documents. One to four spaces after
    // the marker put the content that many columns out; five or more make
    // the item's first block an indented code block whose content column is
    // one past the marker.
    //
    // Three spaces: content column 4, so a line at column 4 continues the
    // item as a paragraph and its mention is wrapped.
    assert!(wraps("-   Step:\n\n    mind learn dev\n", "dev"));
    // Four spaces: content column 5, so the same line is short of it. The
    // item ends and the line is a top-level indented code block.
    assert!(!wraps("-    Step:\n\n    mind learn dev\n", "dev"));
    // Five spaces: the item's own content is an indented code block.
    assert!(!wraps("-     mind learn dev\n", "dev"));
    let doc = "-     mind learn {{ns:dev}}\n";
    assert_eq!(contexts(doc), vec![("dev".into(), NsContext::CodeBlock)]);
    // Ten digits is not an ordered marker (nine is the cap), so the line is
    // a paragraph and the four-column block under it is code.
    assert!(!wraps("1234567890. Step:\n\n    mind learn dev\n", "dev"));
    // Nine digits is a marker, and its content column is 11, so a fence
    // written there is a fence while the same line at column 4 is not.
    let doc = "123456789. Step:\n\n    mind learn {{ns:dev}}\n";
    assert_eq!(contexts(doc), vec![("dev".into(), NsContext::CodeBlock)]);
}

#[test]
fn a_tab_advances_to_the_next_multiple_of_four_columns() {
    // spec: NS-49
    // What the deleted `indent_cols` cases asserted, restated as documents
    // whose classification turns on the column count. A space then a tab is
    // four columns, not two, so the block is code and its mention is never
    // wrapped.
    assert!(!wraps("Sample:\n\n \tmind learn dev\n", "dev"));
    assert!(!wraps("Sample:\n\n\t\tmind learn dev\n", "dev"));
    assert!(!wraps("Sample:\n\n    \tmind learn dev\n", "dev"));
    let doc = "Sample:\n\n \tmind learn {{ns:dev}}\n";
    assert_eq!(contexts(doc), vec![("dev".into(), NsContext::CodeBlock)]);
    // Inside a list item the same four columns is only two past the item's
    // content column, so it is a paragraph and its mention is wrapped.
    assert!(wraps("- Step:\n\n \tmind learn dev\n", "dev"));
    // A tab right after the marker advances to column 4, so the item's
    // content column is 4 and a line at column 6 is a paragraph inside it.
    // The old hand-rolled reading called that column 2, which made the same
    // line an indented code block: the one case where the parser swap
    // changes the answer in the wrapping direction.
    assert!(wraps("-\tStep:\n\n      mind learn dev\n", "dev"));
    // Four past that content column is code again.
    assert!(!wraps("-\tStep:\n\n        mind learn dev\n", "dev"));
}

// ---- outside-in fourth pass: the link rule (NS-52) and the BOM leg ------
//
// Written against CommonMark and against what NS-52 claims, not against the
// shapes the change set names. Each case states what a renderer does with
// the document and requires the classifier to agree wherever disagreeing
// would rewrite the author's working tree.

#[test]
fn an_image_nested_in_a_links_text_is_syntax_in_both_layers() {
    // spec: NS-52
    // The `links` stack exists for this shape and had no case: an image may
    // be the visible text of the link around it, so two link constructs are
    // open over the same bytes. Both destinations are syntax and the
    // image's alt text is the only prose in the whole span. Neither
    // destination here abuts a `/`, so the path rule cannot be what saves
    // them: only the link map can.
    let s = sibs(&["dev", "do"]);
    let (out, n) = templatize("See [![the dev diagram](do.png)](do.md) now.\n", &s);
    assert_eq!(n, 1, "only the alt text is prose: {out}");
    assert_eq!(out, "See [![the {{ns:dev}} diagram](do.png)](do.md) now.\n");
    // The un-wrapping direction over the same nesting: a token in either
    // destination is misplaced, and one in the alt text is not.
    let doc = "See [![the {{ns:dev}} diagram]({{ns:do}}.png)]({{ns:do}}.md).\n";
    assert_eq!(
        contexts(doc),
        vec![
            ("dev".into(), NsContext::Prose),
            ("do".into(), NsContext::Path),
            ("do".into(), NsContext::Path),
        ]
    );
    assert_eq!(
        surviving(doc),
        "See [![the {{ns:dev}} diagram](do.png)](do.md).\n"
    );
    // And the stack pops: the prose after the nest is prose again.
    let (out, n) = templatize("See [![alt](x.png)](y.md), then dev.\n", &s);
    assert_eq!(n, 1, "{out}");
    assert_eq!(out, "See [![alt](x.png)](y.md), then {{ns:dev}}.\n");
    // Two link constructs deep the other way round: an image description
    // may contain a link, and each layer keeps its own parts straight.
    let doc = "![a dev shot with [the do notes](do.md) inside](dev.png)\n";
    let (out, n) = templatize(doc, &s);
    assert_eq!(n, 2, "both visible texts, neither destination: {out}");
    assert_eq!(
        out,
        "![a {{ns:dev}} shot with [the {{ns:do}} notes](do.md) inside](dev.png)\n"
    );
    // The stack's "no open link is opaque" test is written over the whole
    // stack rather than its top, which turns out to be defensive only: an
    // opaque link is a shortcut, a collapsed reference, or an autolink, and
    // none of them can contain a nested link or image, because a link label
    // may not hold an unescaped bracket and an autolink has no inner
    // structure. The shape that would tell the two readings apart is
    // therefore not CommonMark at all -- `[![alt](x.png)]` is not a link,
    // it is literal text, so both of its mentions are ordinary prose.
    let doc = "[![the dev diagram](x.png)]\n\n[![the dev diagram](x.png)]: y.md\n";
    let (out, n) = templatize(doc, &s);
    assert_eq!(n, 2, "a bracketed label is not a label: {out}");
    assert_eq!(
        out,
        "[![the {{ns:dev}} diagram](x.png)]\n\n\
             [![the {{ns:dev}} diagram](x.png)]: y.md\n"
    );
}

#[test]
fn a_link_in_a_table_cell_or_a_blockquote_is_still_a_link() {
    // spec: NS-52
    // Containers were the shapes the fence rule kept getting wrong, so the
    // link rule is asked the same question. A table cell is not CommonMark
    // and a blockquote re-indents its content, so either could move the
    // ranges the map is filled from.
    let s = sibs(&["dev", "do"]);
    let doc = "| step | link |\n|---|---|\n| one | [the dev notes](do.md) |\n";
    let (out, n) = templatize(doc, &s);
    assert_eq!(n, 1, "only the link text in the cell: {out}");
    assert_eq!(
        out,
        "| step | link |\n|---|---|\n| one | [the {{ns:dev}} notes](do.md) |\n"
    );
    let doc = "> See [the dev notes](do.md) first.\n";
    let (out, n) = templatize(doc, &s);
    assert_eq!(n, 1, "{out}");
    assert_eq!(out, "> See [the {{ns:dev}} notes](do.md) first.\n");
    // Two levels of quoting, where the container prefix is longest.
    let doc = "> > See [the dev notes](do.md) first.\n";
    let (out, n) = templatize(doc, &s);
    assert_eq!(n, 1, "{out}");
    assert_eq!(out, "> > See [the {{ns:dev}} notes](do.md) first.\n");
    // A link inside a list item, at a content column the fence rule cares
    // about.
    let doc = "1.  Step:\n\n    See [the dev notes](do.md).\n";
    let (out, n) = templatize(doc, &s);
    assert_eq!(n, 1, "{out}");
    assert_eq!(out, "1.  Step:\n\n    See [the {{ns:dev}} notes](do.md).\n");
    // The un-wrapping direction inside a container: a token in a quoted
    // destination is still misplaced.
    let doc = "> See [the docs]({{ns:dev}}.md).\n";
    assert_eq!(contexts(doc), vec![("dev".into(), NsContext::Path)]);
    assert_eq!(surviving(doc), "> See [the docs](dev.md).\n");
}

#[test]
fn a_code_span_inside_link_text_is_still_a_code_span() {
    // spec: NS-52 NS-46
    // Link text is re-filled as prose from the text events inside the link,
    // and a code span in that text is not a text event: it must keep the
    // span classification rather than be flattened into the prose refill.
    let s = sibs(&["dev", "do"]);
    let doc = "See [the `dev` command](do.md) now.\n";
    assert_eq!(
        templatize(doc, &s),
        (doc.to_string(), 0),
        "a name in a span inside link text is code, and the destination is syntax"
    );
    let doc = "See [the `{{ns:dev}}` command](x.md) now.\n";
    assert_eq!(contexts(doc), vec![("dev".into(), NsContext::CodeSpan)]);
    assert_eq!(surviving(doc), "See [the `dev` command](x.md) now.\n");
    // The prose either side of the span inside the same link text is still
    // wrappable, so the span is a hole in the refill and not a wall.
    let (out, n) = templatize("See [the dev `x` guide](y.md).\n", &s);
    assert_eq!(n, 1, "{out}");
    assert_eq!(out, "See [the {{ns:dev}} `x` guide](y.md).\n");
}

#[test]
fn an_angle_bracket_destination_is_syntax_like_any_other() {
    // spec: NS-52
    // CommonMark lets a destination be wrapped in `<...>` so it may contain
    // spaces. That is the one destination spelling where a sibling name can
    // sit as a bare word with no path separator anywhere near it, so the
    // path rule cannot stand in for the link rule.
    let s = sibs(&["dev", "do"]);
    for doc in [
        "See [the docs](<my dev notes.md>).\n",
        "See [the docs](<dev>).\n",
        "![the diagram](<a dev diagram.png>)\n",
    ] {
        assert_eq!(
            templatize(doc, &s),
            (doc.to_string(), 0),
            "an angle-bracket destination is syntax: {doc}"
        );
    }
    let doc = "See [the docs](<{{ns:dev}} notes.md>).\n";
    assert_eq!(contexts(doc), vec![("dev".into(), NsContext::Path)]);
    assert_eq!(surviving(doc), "See [the docs](<dev notes.md>).\n");
}

#[test]
fn a_link_reference_definition_span_covers_it_and_stops_at_its_end() {
    // spec: NS-52
    // The definition span is read off the parser's own table rather than
    // from an event, so its reach is the thing to pin: too short and the
    // destination or title is wrapped, too long and the prose on the line
    // after it is frozen. Both directions are asserted here.
    let s = sibs(&["dev", "do"]);
    // Label, destination and title all on one line: none of it is prose.
    let doc = "[dev]: https://example.com/x \"the do notes\"\n\nSee [x][dev].\n";
    assert_eq!(templatize(doc, &s), (doc.to_string(), 0), "one-line def");
    // A title on its own continuation line is part of the definition.
    let doc = "[dev]: https://example.com/x\n  \"the do notes\"\n\nSee [x][dev].\n";
    assert_eq!(templatize(doc, &s), (doc.to_string(), 0), "wrapped title");
    // Label on one line and destination on the next is one definition too.
    let doc = "[dev]:\n  https://example.com/do-notes\n\nSee [x][dev].\n";
    assert_eq!(templatize(doc, &s), (doc.to_string(), 0), "wrapped dest");
    // The other edge: an ordinary paragraph on the line right after a
    // definition, with no blank line between them, is prose and is wrapped.
    // A span that over-reached by one line would freeze it.
    let doc = "[dev]: https://example.com/x\nThen see the do skill.\n";
    let (out, n) = templatize(doc, &s);
    assert_eq!(n, 1, "the line after the def is prose: {out}");
    assert_eq!(
        out,
        "[dev]: https://example.com/x\nThen see the {{ns:do}} skill.\n"
    );
    // Two definitions back to back: neither swallows the other's label.
    let doc = "[dev]: https://example.com/a\n[do]: https://example.com/b\n\n\
                   See [x][dev] and [y][do].\n";
    assert_eq!(templatize(doc, &s), (doc.to_string(), 0), "two defs");
}

#[test]
fn a_definition_inside_a_container_is_still_a_definition() {
    // spec: NS-52
    // Link reference definitions are document-global whatever container
    // they were written in, and a blockquote's `>` prefix and a list item's
    // indent both shift the bytes the parser reports them at.
    let s = sibs(&["dev", "do"]);
    for doc in [
        "> [dev]: https://example.com/x\n\nSee [the docs][dev].\n",
        "- [dev]: https://example.com/x\n\nSee [the docs][dev].\n",
        ">   [dev]: https://example.com/x\n\nSee [the docs][dev].\n",
    ] {
        assert_eq!(
            templatize(doc, &s),
            (doc.to_string(), 0),
            "a definition in a container is syntax: {doc}"
        );
    }
    // And the token direction: `--fix` reaches a token in a quoted
    // definition, so the two passes still agree about it.
    let doc = "> [{{ns:dev}}]: https://example.com/x\n\nSee [the docs][{{ns:dev}}].\n";
    assert!(
        contexts(doc).iter().all(|(_, ctx)| *ctx == NsContext::Path),
        "{:?}",
        contexts(doc)
    );
    assert_eq!(
        surviving(doc),
        "> [dev]: https://example.com/x\n\nSee [the docs][dev].\n"
    );
}

#[test]
fn a_definition_below_an_unterminated_frontmatter_block_is_never_read() {
    // spec: NS-52 NS-47 NS-56
    // The frontmatter pre-pass runs before the parse and hands it only the
    // body, so a document whose leading `---` never closes hands it nothing
    // at all: there are no definitions and no links, and every byte is a
    // frontmatter field. Nothing is wrapped -- a swallowed line is a
    // structured field, not the `description:` value NS-56 opens up -- which
    // is the safe direction twice over: the definition's own label would
    // otherwise be rewritten into `[{{ns:dev}}]:`, silently breaking the
    // link the parser never got to see.
    let s = sibs(&["dev", "do"]);
    let doc = "---\nname: thing\n[dev]: https://example.com/x\n\n\
                   See [the do notes][dev].\n";
    assert_eq!(templatize(doc, &s), (doc.to_string(), 0));
    let doc = "---\nname: thing\n\nSee [the docs]({{ns:dev}}.md).\n";
    assert_eq!(
        contexts(doc),
        vec![("dev".into(), NsContext::Prose)],
        "an unterminated block makes everything a field, so nothing is deleted"
    );
    assert_eq!(surviving(doc), doc);
    // Terminated, the same body is read as markdown again and the link rule
    // applies to it.
    let doc = "---\nname: thing\n---\n\nSee [the do notes]({{ns:dev}}.md).\n";
    assert_eq!(contexts(doc), vec![("dev".into(), NsContext::Path)]);
    assert_eq!(
        templatize(&surviving(doc), &s),
        (
            "---\nname: thing\n---\n\nSee [the {{ns:do}} notes](dev.md).\n".to_string(),
            1
        )
    );
}

#[test]
fn an_unresolved_reference_link_is_not_a_link_and_its_label_is_prose() {
    // spec: NS-52
    // The decision NS-52's last clause records, pinned in both directions.
    // `[text][label]` with no definition is not a link in CommonMark: it
    // renders as the literal characters, so the label is ordinary prose and
    // wrapping rewrites it. That is safe because the construct already did
    // not resolve -- the rewrite cannot break a link that was never one, and
    // the expanded form renders literally exactly as the original did.
    let s = sibs(&["dev", "do"]);
    let (out, n) = templatize("See [the docs][dev] now.\n", &s);
    assert_eq!(n, 1, "an unresolved label is prose: {out}");
    assert_eq!(out, "See [the docs][{{ns:dev}}] now.\n");
    // Add the definition and the same document is a link again, so the
    // label stops being wrappable. The rule is the parse, not the spelling.
    let doc = "See [the docs][dev] now.\n\n[dev]: https://example.com/x\n";
    assert_eq!(templatize(doc, &s), (doc.to_string(), 0));
    // The round trip is stable either way: a token written in an unresolved
    // label classifies prose, so `--fix` does not delete what it just wrote.
    let doc = "See [the docs][{{ns:dev}}] now.\n";
    assert_eq!(contexts(doc), vec![("dev".into(), NsContext::Prose)]);
    assert_eq!(surviving(doc), doc);
    assert_eq!(fix_passes(doc, &s), doc, "idempotent");
    // The asymmetry the decision costs, stated rather than left latent: a
    // *defined* shortcut label is syntax that wrapping declines, but writing
    // a token there makes the label unresolvable, so the same position
    // classifies prose and `--fix` leaves the token in place. Wrapping is a
    // subset of the scan here, which is the safe direction (nothing is
    // deleted); the token is dead either way, since it did not resolve
    // before expansion either.
    let doc = "[dev]: https://example.com/x\n\nSee [dev] for details.\n";
    assert_eq!(templatize(doc, &s), (doc.to_string(), 0), "declined");
    let doc = "[dev]: https://example.com/x\n\nSee [{{ns:dev}}] for details.\n";
    assert_eq!(contexts(doc), vec![("dev".into(), NsContext::Prose)]);
    assert_eq!(surviving(doc), doc, "and never deleted");
}

#[test]
fn a_fence_info_string_mention_is_no_longer_a_false_positive() {
    // spec: NS-48 NS-47 NS-55
    // A sibling name in a fence's info string: the delimiter line is
    // `Skip`, so wrapping declines it (NS-47 calls the info string
    // structure, not content), and structure-aware `unguarded_refs` (NS-55)
    // reads the same `Skip` cell, so it no longer reports it either. NS-48's
    // false-positive list, once six deep, is now empty.
    let s = sibs(&["dev"]);
    for doc in ["```dev\nx\n```\n", "~~~ dev\nx\n~~~\n"] {
        let fixed = fix_passes(doc, &s);
        assert_eq!(fixed, doc, "an info string is never rewritten: {fixed}");
        assert_eq!(
            unguarded_refs(&fixed, &s),
            Vec::<String>::new(),
            "delimiter structure is not a reference and is no longer reported: {fixed}"
        );
    }
}

#[test]
fn a_bom_survives_every_frontmatter_spelling() {
    // spec: NS-47 NS-24
    // The BOM strip mirrors `frontmatter.rs` (DSC-23), which trims the
    // first line before comparing it and accepts CRLF, so the strip has to
    // hold up in the same combinations. Each of these is a file mind
    // discovers and installs normally, so wrapping must see its
    // frontmatter and leave the `name:` field alone.
    let s = sibs(&["dev", "do"]);
    // BOM plus CRLF, which shifts every offset by one more byte per line.
    // `name:` stays bare; `description:` and the body mention are both
    // wrapped (NS-56).
    let doc = "\u{feff}---\r\nname: dev\r\ndescription: see do\r\n---\r\nSee do here.\r\n";
    let (out, n) = templatize(doc, &s);
    assert_eq!(n, 2, "the description mention and the body mention: {out}");
    assert_eq!(
        out,
        "\u{feff}---\r\nname: dev\r\ndescription: see {{ns:do}}\r\n---\r\n\
             See {{ns:do}} here.\r\n"
    );
    // BOM plus whitespace before the delimiter: `frontmatter.rs` trims the
    // line, so this is a real item and its `name:` field must be protected
    // too; `description:` is wrapped like the body.
    let doc = "\u{feff} ---\nname: dev\ndescription: see do\n--- \nSee do here.\n";
    let (out, n) = templatize(doc, &s);
    assert_eq!(n, 2, "the description mention and the body mention: {out}");
    assert_eq!(
        out,
        "\u{feff} ---\nname: dev\ndescription: see {{ns:do}}\n--- \nSee {{ns:do}} here.\n"
    );
    // The BOM is marked with the opening delimiter, so a token in the
    // `name:` field three bytes further on still lands on `FmName`: an
    // offset that forgot the BOM would report it as ordinary frontmatter.
    let doc = "\u{feff}---\nname: {{ns:dev}}\n---\n`x`{{ns:do}}\n";
    assert_eq!(
        contexts(doc),
        vec![
            ("dev".into(), NsContext::FrontmatterName),
            ("do".into(), NsContext::Prose),
        ]
    );
    // A BOM-prefixed block that never closes swallows the document, exactly
    // as an unprefixed one does; the swallowed body line is a structured
    // field, not the `description:` value, so nothing in it is wrapped
    // (NS-56).
    let doc = "\u{feff}---\nname: dev\n\nSee do in the body.\n";
    assert_eq!(templatize(doc, &s), (doc.to_string(), 0));
    // The body offset the read returns has to land exactly on the end of
    // the closing delimiter, BOM included. An indented code block as the
    // body's first block is what proves it: hand the parser even one byte
    // of the delimiter line and a paragraph is open above the block, which
    // makes it a lazy continuation -- prose, and its sample wrapped. The
    // classification tests above cannot see that error, because a body
    // offset that is short by the BOM and parser ranges that are long by
    // the same amount cancel out everywhere the extra bytes do not change
    // the parse.
    let doc = "\u{feff}---\nname: thing\n---\n    mind learn do\n";
    assert_eq!(
        templatize(doc, &s),
        (doc.to_string(), 0),
        "the body's first block is an indented code block, not a continuation"
    );
    assert_eq!(
        contexts("\u{feff}---\nname: thing\n---\n    mind learn {{ns:do}}\n"),
        vec![("do".into(), NsContext::CodeBlock)]
    );
    // The same shift seen from the frontmatter side: a `name:` field long
    // enough to put its token past the delimiter's own byte width is still
    // the `name:` field, and still the one hard finding `review` reports.
    // An offset short by the BOM marks it as the delimiter and drops it.
    let doc = "\u{feff}---\nname: aaaaaaaaaaa-{{ns:dev}}\n---\nbody\n";
    assert_eq!(
        contexts(doc),
        vec![("dev".into(), NsContext::FrontmatterName)]
    );
}

#[test]
fn a_bom_does_not_move_the_bytes_an_all_code_un_wrap_deletes() {
    // spec: NS-47 NS-24
    // The `all_code` leg, which `review` uses for a non-markdown file, edits
    // by byte span: `unwrap_misplaced` copies up to `r.start` and resumes at
    // `r.end`. A BOM three bytes wide at the front is exactly where an
    // off-by-three would land, and the damage would be silent -- three bytes
    // of the wrong text, not a panic. This is a splice-integrity net rather
    // than a test of the strip itself: `all_code` un-wraps every token the
    // scan reports whatever it calls them, so the strip changes no outcome
    // here. What the strip decides is pinned by the test above.
    let script = "\u{feff}#!/bin/sh\n# hand off to {{ns:dev}}\nrun {{ns:do}}\n";
    assert_eq!(
        unwrap_misplaced(script, true),
        (
            "\u{feff}#!/bin/sh\n# hand off to dev\nrun do\n".to_string(),
            2
        )
    );
    // A non-markdown file whose first line happens to be `---` (a YAML
    // document, say) opens the frontmatter read even with a BOM in front,
    // and `all_code` still un-wraps the fields, at the right offsets.
    let yaml = "\u{feff}---\nkey: {{ns:dev}}\nother: {{ns:do}}\n";
    assert_eq!(
        unwrap_misplaced(yaml, true),
        ("\u{feff}---\nkey: dev\nother: do\n".to_string(), 2)
    );
    // And the markdown leg leaves the same fields alone, since a token in a
    // frontmatter field is an ordinary reference.
    assert_eq!(unwrap_misplaced(yaml, false), (yaml.to_string(), 0));
}

#[test]
fn a_bom_on_a_file_with_no_frontmatter_is_behind_its_block_structure() {
    // spec: NS-47
    // A BOM is never part of the body, whether or not frontmatter follows.
    // `mark_frontmatter` returns the BOM width even when it finds no block,
    // so the parser never sees U+FEFF -- which is not whitespace to
    // CommonMark and would otherwise displace the first line's structure.
    let s = sibs(&["dev", "do"]);
    // A fence opened on line one is a fence: its sample is code, so the bare
    // name in it is left alone, and the closer pairs correctly so the prose
    // below it is prose and gets wrapped.
    let doc = "\u{feff}```sh\nmind learn dev\n```\n\nThen see dev.\n";
    let (out, n) = templatize(doc, &s);
    assert_eq!(n, 1, "{out}");
    assert_eq!(
        out, "\u{feff}```sh\nmind learn dev\n```\n\nThen see {{ns:dev}}.\n",
        "the sample is code and the prose below it is wrapped"
    );
    // A tilde fence, which has no inline spelling to soften a miss.
    let doc = "\u{feff}~~~sh\nmind learn dev\n~~~\n";
    assert_eq!(templatize(doc, &s), (doc.to_string(), 0));
    // One line down, the BOM is behind the block structure and the same
    // fence is read correctly, which is what bounds the blast radius: only
    // a construct on the document's very first line is affected.
    let doc = "\u{feff}Intro.\n\n~~~sh\nmind learn dev\n~~~\n";
    assert_eq!(templatize(doc, &s), (doc.to_string(), 0));
    // And with frontmatter in front of it -- the shape every SKILL.md has --
    // the body is parsed on its own and the fence is a fence again.
    let doc = "\u{feff}---\nname: thing\n---\n```sh\nmind learn dev\n```\n\nThen see do.\n";
    let (out, n) = templatize(doc, &s);
    assert_eq!(n, 1, "{out}");
    assert_eq!(
        out,
        "\u{feff}---\nname: thing\n---\n```sh\nmind learn dev\n```\n\n\
             Then see {{ns:do}}.\n"
    );
}

#[test]
fn a_bom_prefixed_file_with_no_frontmatter_still_sees_its_first_line_fence() {
    // spec: NS-47 NS-24 NS-48
    // The correct behavior, asserted so the defect is demonstrated rather
    // than described. A `.md` file inside an item need not carry
    // frontmatter (a REFERENCE.md or a README.md does not), `review --fix`
    // rewrites it all the same, and a BOM is what a Windows editor leaves
    // in front of it. Both directions of the damage are here: wrapping
    // rewrites the code sample, and un-wrapping deletes the token in the
    // prose below, which is the filed bug's exact symptom.
    let s = sibs(&["dev", "do"]);
    let doc = "\u{feff}```sh\nmind learn dev\n```\n\nThen see do.\n";
    let (out, n) = templatize(doc, &s);
    assert_eq!(n, 1, "{out}");
    assert_eq!(
        out, "\u{feff}```sh\nmind learn dev\n```\n\nThen see {{ns:do}}.\n",
        "the sample keeps its bare name and the prose below it is wrapped"
    );
    let doc = "\u{feff}```sh\nmind learn {{ns:dev}}\n```\n\nThen see {{ns:do}}.\n";
    assert_eq!(
        contexts(doc),
        vec![
            ("dev".into(), NsContext::CodeBlock),
            ("do".into(), NsContext::Prose),
        ]
    );
    assert_eq!(
        surviving(doc),
        "\u{feff}```sh\nmind learn dev\n```\n\nThen see {{ns:do}}.\n",
        "`--fix` must not delete the prose token below the fence"
    );
}

// ---- inert_tokens (CLI-223): the non-markdown-file token net -------------
// These lock the tokenizer `inert_tokens` shares with `strip_braced`
// (`scan_braced`) and cross-check it against what the expanders (`expand`,
// `expand_paths`) actually treat as a token. The load-bearing direction:
// `inert_tokens` must never MISS a span that covers a token an install would
// expand (a false-clean review that lets a live token silently die in a
// non-markdown file); over-reporting an inert brace construct is the safe
// way to be wrong.

#[test]
fn inert_tokens_reports_each_braced_span_as_written_deduped() {
    // spec: CLI-223
    // Braces included, first-seen order, de-duplicated across token kinds.
    assert_eq!(
        inert_tokens("a {{ns:x}} b {{tools:t}} c {{ns:x}} d"),
        vec!["{{ns:x}}".to_string(), "{{tools:t}}".to_string()],
    );
    // The report is the file's literal text: interior whitespace is kept,
    // not trimmed the way an expander trims before resolving.
    assert_eq!(inert_tokens("{{ self }}"), vec!["{{ self }}".to_string()]);
    // No braces -> nothing.
    assert!(inert_tokens("plain text, no tokens").is_empty());
}

#[test]
fn inert_tokens_agree_with_expanders_on_unterminated_and_empty() {
    // spec: CLI-223
    let store = Path::new("/m/store");
    let none = None;
    let c = ctx(store, &none, ItemKind::Skill, "self", &[]);

    // An unterminated `{{` is not a token to any expander, and inert_tokens
    // must agree: reporting it would be a false positive no install could
    // ever realize. Every parser stops at the missing `}}`.
    assert!(inert_tokens("#!/bin/sh\n{{tools:detect --scan\n").is_empty());
    assert!(referenced_names("{{ns:x").is_empty());
    assert_eq!(expand_paths("{{self", &c).unwrap(), "{{self");
    assert_eq!(expand_in("{{ns:x", None, &["x"], &[]).unwrap(), "{{ns:x",);

    // `{{}}` is a well-formed brace span, so `scan_braced`/`inert_tokens`
    // report it, but no expander treats an empty token as a reference. This
    // is the accepted over-report direction: named by review, expanded by
    // nobody, so it can never be a silently-dropped live reference.
    assert_eq!(inert_tokens("{{}}"), vec!["{{}}".to_string()]);
    assert_eq!(expand_paths("{{}}", &c).unwrap(), "{{}}");
    assert_eq!(expand_in("{{}}", None, &[], &[]).unwrap(), "{{}}",);
}

#[test]
fn inert_tokens_never_misses_a_token_the_path_expander_would_expand() {
    // spec: CLI-223
    // `scan_braced` consumes greedily to the first `}}` then resumes past
    // it, whereas `expand_paths` resumes just past a passthrough `{{`, so
    // the two disagree about token BOUNDARIES on a nested construct. What
    // must never happen is `inert_tokens` failing to name a span that
    // CONTAINS a token `expand_paths` expands -- that would be a review
    // reporting "no tokens here" while the install silently drops a live one.
    let store = Path::new("/m/store");
    let none = None;
    let sib = [psib(ItemKind::Tool, "detect", Some("detect"))];
    let c = ctx(store, &none, ItemKind::Skill, "run", &sib);

    let nested = "{{ {{tools:detect}} }}";
    let expanded = expand_paths(nested, &c).unwrap();
    assert_ne!(
        expanded, nested,
        "the inner path token really does expand once the outer passes through"
    );
    let reported = inert_tokens(nested);
    assert!(
        reported.iter().any(|t| t.contains("tools:detect")),
        "inert_tokens must name a span covering the token expand_paths \
             expands, never miss it: {reported:?}"
    );

    // The same holds for an `{{ns:}}` token nested inside a passthrough span:
    // `expand` reaches the inner token and rewrites it, and inert_tokens
    // names a span covering it.
    let nested_ns = "{{ {{ns:detect}} }}";
    let ns_expanded = expand_in(nested_ns, None, &["detect"], &[]).unwrap();
    assert_ne!(
        ns_expanded, nested_ns,
        "the inner ns token really does expand"
    );
    assert!(
        inert_tokens(nested_ns)
            .iter()
            .any(|t| t.contains("ns:detect")),
        "inert_tokens must also cover a nested ns token"
    );
}

#[test]
fn inert_tokens_dedup_is_linear_and_correct_on_many_distinct_tokens() {
    // spec: CLI-223
    // `inert_tokens` dedups via a `HashSet` seen-set, O(n) over the token
    // count, rather than the O(k^2) `out.iter().any(...)` scan the previous
    // implementation used: `review` is the tool meant to safely inspect a
    // hostile source, and a source can ship a non-markdown file packed with
    // an attacker-controlled number of distinct `{{...}}` tokens, so a
    // quadratic dedup would let review itself become the denial-of-service
    // vector it exists to guard against. A timing assertion would be
    // brittle, so this pins correctness (every distinct token reported
    // exactly once, in first-seen order) on an input large enough that an
    // accidental O(k^2) regression would be conspicuous in a profiler even
    // though the test itself only asserts on output shape.
    let mut content = String::new();
    for i in 0..5000 {
        content.push_str(&format!("{{{{ns:x{i}}}}} "));
    }
    // Re-append the very first and very last tokens again, out of order, so
    // a dedup bug that only catches adjacent duplicates (as an `out.last()`
    // shortcut would) is still caught.
    content.push_str("{{ns:x0}} {{ns:x4999}} ");

    let tokens = inert_tokens(&content);
    assert_eq!(
        tokens.len(),
        5000,
        "5000 distinct tokens plus 2 repeats must dedup to exactly 5000"
    );
    // First-seen order is preserved.
    assert_eq!(tokens[0], "{{ns:x0}}");
    assert_eq!(tokens[1], "{{ns:x1}}");
    assert_eq!(tokens[4999], "{{ns:x4999}}");
    // No duplicates.
    let unique: HashSet<&String> = tokens.iter().collect();
    assert_eq!(
        unique.len(),
        tokens.len(),
        "every reported token is distinct"
    );
}

#[test]
fn strip_braced_leaves_an_unterminated_token_verbatim() {
    // spec: CLI-223
    // Pins the `scan_braced` refactor's behavior for an unterminated `{{`
    // (no closing `}}` anywhere after it): unlike a *closed* span, which is
    // masked to a single space, an unterminated one -- and everything from
    // it to the end of the content -- is left completely untouched, the
    // same "leave the rest verbatim" treatment `expand`/`expand_paths` give
    // an unterminated token. `bare_tool_refs` is `strip_braced`'s only
    // caller, so drive the pin through it: a tool name that appears only
    // inside the unterminated span must still read as bare prose there
    // (unmasked), while one appearing before it is correctly masked.
    let sib = [
        psib(ItemKind::Tool, "before", None),
        psib(ItemKind::Tool, "after", None),
    ];
    // `before` sits inside a well-formed, closed token (masked); `after`
    // sits inside the unterminated tail (left verbatim, so it reads as an
    // ordinary bare prose mention and IS reported).
    let content = "{{tools:before}} unterminated {{tools:after and more text";
    let found = bare_tool_refs(content, &Siblings::new(sib));
    assert!(
        !found.contains(&"before".to_string()),
        "a name inside a closed, masked token must not read as bare prose: {found:?}"
    );
    assert!(
        found.contains(&"after".to_string()),
        "a name inside the unterminated tail is left verbatim, so it reads \
             as an ordinary bare mention: {found:?}"
    );
}

// ---- sibling_reference_tokens (M2, M3) --------------------------------

fn sref(token: &str, name: &str, kind: Option<ItemKind>) -> SiblingRef {
    SiblingRef {
        token: token.to_string(),
        name: name.to_string(),
        kind,
    }
}

struct SiblingRefCase {
    label: &'static str,
    content: &'static str,
    expected: Vec<SiblingRef>,
}

#[test]
fn sibling_reference_tokens_table() {
    // spec: NS-10, TOOL-15, TOOL-18
    let cases = vec![
        SiblingRefCase {
            label: "a plain {{ns:name}} token, matching expand's literal scan",
            content: "hand off to {{ns:dev}}.",
            expected: vec![sref("{{ns:dev}}", "dev", None)],
        },
        SiblingRefCase {
            label: "whitespace INSIDE the ns: token is trimmed off the name, \
                         matching expand's trim of the name",
            content: "see {{ns: dev }}",
            expected: vec![sref("{{ns: dev }}", "dev", None)],
        },
        SiblingRefCase {
            // M2: `expand` only scans for the literal `{{ns:` substring, so
            // a space between the braces and `ns:` is not a token there and
            // never expands. This scanner must agree, not over-report.
            label: "whitespace BETWEEN the braces and ns: is not a token (M2)",
            content: "Hand off to {{ ns:dev }}.",
            expected: vec![],
        },
        SiblingRefCase {
            label: "a {{tools:name}} token, matching expand_paths",
            content: "run {{tools:build}}",
            expected: vec![sref("{{tools:build}}", "build", Some(ItemKind::Tool))],
        },
        SiblingRefCase {
            // expand_paths trims the WHOLE inner span before testing, so
            // (unlike ns:) whitespace before the tools:/path: prefix is
            // still a live token there, and this scanner must still report
            // it.
            label: "whitespace between the braces and tools: IS a token, \
                         matching expand_paths' trim-then-test",
            content: "run {{ tools:build }}",
            expected: vec![sref("{{ tools:build }}", "build", Some(ItemKind::Tool))],
        },
        SiblingRefCase {
            label: "a kind-qualified {{path:kind:name}} token",
            content: "see {{path:skill:dev}}",
            expected: vec![sref("{{path:skill:dev}}", "dev", Some(ItemKind::Skill))],
        },
        SiblingRefCase {
            label: "an unqualified {{path:name}} token matches any kind",
            content: "see {{path:dev}}",
            expected: vec![sref("{{path:dev}}", "dev", None)],
        },
        SiblingRefCase {
            // The `kind` segment does not parse, so it is not a qualifier:
            // `resolve_token` fails immediately (Bad(NoMatch)), and this
            // scanner reports the whole reference text as the (unmatchable)
            // name -- both agree the token cannot resolve.
            label: "{{path:notakind:name}} treats the whole reference as the name",
            content: "see {{path:notakind:name}}",
            expected: vec![sref("{{path:notakind:name}}", "notakind:name", None)],
        },
        SiblingRefCase {
            label: "{{self}} is excluded, but the scan resumes after it",
            content: "{{self}} then {{ns:dev}}",
            expected: vec![sref("{{ns:dev}}", "dev", None)],
        },
        SiblingRefCase {
            label: "an unrecognized token is passed through, and the scan \
                         resumes just past its opening brace",
            content: "{{foo}}{{ns:dev}}",
            expected: vec![sref("{{ns:dev}}", "dev", None)],
        },
        SiblingRefCase {
            // The passthrough resume rule must back up to just past the
            // FIRST `{{`, not past the whole failed span. Here the failed
            // reading is `{{ns:dev` (closed early by the `}}` inside
            // `dev}}`), and only resuming right after the outermost `{{`
            // finds the real `{{ns:dev}}` nested one brace-pair in.
            // Resuming past the failed span instead (as if the passthrough
            // arm were `rest = &after[end + 2..]`) skips straight past the
            // end of content and misses it entirely -- this case must fail
            // under that mutation (M3).
            label: "nested {{{{ns:dev}} is still found by resuming just \
                         past the opening brace, not past the failed span",
            content: "{{{{ns:dev}}",
            expected: vec![sref("{{ns:dev}}", "dev", None)],
        },
        SiblingRefCase {
            label: "an unterminated token stops the scan entirely",
            content: "{{ns:dev}} {{ns:oops and more text with no closing braces",
            expected: vec![sref("{{ns:dev}}", "dev", None)],
        },
        SiblingRefCase {
            label: "duplicate token text is deduped to the first occurrence",
            content: "{{ns:dev}} again {{ns:dev}}",
            expected: vec![sref("{{ns:dev}}", "dev", None)],
        },
        SiblingRefCase {
            // Dedup keys on TOKEN TEXT, not referent name: these two tokens
            // name the same sibling but are spelled differently, so both
            // are reported.
            label: "same referent name, different token text: both reported",
            content: "{{ns:dev}} {{ns: dev }}",
            expected: vec![
                sref("{{ns:dev}}", "dev", None),
                sref("{{ns: dev }}", "dev", None),
            ],
        },
        SiblingRefCase {
            label: "an empty {{ns:}} name is still reported, matching \
                         expand's rejection of an empty referent",
            content: "{{ns:}}",
            expected: vec![sref("{{ns:}}", "", None)],
        },
    ];

    for case in cases {
        assert_eq!(
            sibling_reference_tokens(case.content),
            case.expected,
            "case: {}",
            case.label
        );
    }
}

/// Dedicated pin for the M3-required mutation catch: the passthrough arm
/// must resume scanning just past the FIRST `{{` (`rest = after`), not
/// past the whole failed reading (`rest = &after[end + 2..]`). The table
/// case above covers this too; this test isolates it so a regression here
/// fails loudly and specifically rather than as one row among many.
#[test]
fn sibling_reference_tokens_passthrough_resumes_past_the_open_brace_not_the_failed_span() {
    // spec: NS-10
    assert_eq!(
        sibling_reference_tokens("{{{{ns:dev}}"),
        vec![sref("{{ns:dev}}", "dev", None)],
        "resuming past the failed span instead of past the opening brace \
             would miss the nested {{{{ns:dev}} token entirely"
    );
}

/// M2: the `ns:` prefix test must agree with [`expand`], the real
/// install-time expander, not merely with a hand-derived expectation.
#[test]
fn sibling_reference_tokens_ns_prefix_test_agrees_with_expand() {
    // spec: NS-10, LNK-18
    // A well-formed token: both agree it references `dev`.
    let content = "hand off to {{ns:dev}}.";
    assert_eq!(
        sibling_reference_tokens(content),
        vec![sref("{{ns:dev}}", "dev", None)]
    );
    assert_eq!(
        expand_in(content, None, &["dev"], &[]).unwrap(),
        "hand off to dev."
    );

    // A space between the braces and `ns:`: `expand` leaves it completely
    // untouched (dead text, never a reference), so the scanner must agree
    // and report nothing.
    let spaced = "hand off to {{ ns:dev }}.";
    assert_eq!(sibling_reference_tokens(spaced), vec![]);
    assert_eq!(expand_in(spaced, None, &["dev"], &[]).unwrap(), spaced);
}

/// M2 (converse): the `tools:`/`path:` prefix tests must keep agreeing with
/// [`expand_paths`], which trims the whole span before testing -- so
/// whitespace before those prefixes is still a live token, unlike `ns:`.
#[test]
fn sibling_reference_tokens_tools_prefix_test_agrees_with_expand_paths() {
    // spec: TOOL-15, LNK-18
    let sib = [psib(ItemKind::Tool, "build", Some("run.sh"))];
    let ctx = PathCtx {
        store_root: Path::new("/store"),
        home: None,
        prefix: &None,
        self_kind: ItemKind::Skill,
        self_name: "self-item",
        scope: scope(&None, &sib),
    };

    let content = "run {{ tools:build }}";
    assert_eq!(
        sibling_reference_tokens(content),
        vec![sref("{{ tools:build }}", "build", Some(ItemKind::Tool))]
    );
    let expanded = expand_paths(content, &ctx).unwrap();
    assert!(
        expanded.contains("run.sh"),
        "expand_paths must still resolve the spaced tools: token: {expanded}"
    );
}

#[test]
fn templatize_leaves_an_html_tag_alone() {
    // spec: NS-52
    let s = sibs(&["dev"]);
    let (out, n) = templatize("See <a href=\"dev\" title=\"dev\">the dev doc</a>.\n", &s);
    assert_eq!(
        (out.as_str(), n),
        (
            "See <a href=\"dev\" title=\"dev\">the {{ns:dev}} doc</a>.\n",
            1
        )
    );
    assert_eq!(
        unguarded_refs("See <img alt=\"dev\" src=\"x.png\">.\n", &s),
        Vec::<String>::new()
    );
    // An HTML block: the tag and a comment are syntax, the text is prose.
    let (out, n) = templatize(
        "<div id=\"dev\">\nHand off to dev.\n<!-- dev -->\n</div>\n",
        &s,
    );
    assert_eq!(
        (out.as_str(), n),
        (
            "<div id=\"dev\">\nHand off to {{ns:dev}}.\n<!-- dev -->\n</div>\n",
            1
        )
    );
    // A token in an attribute is misplaced, like one in a link destination.
    assert_eq!(
        contexts("See <a href=\"{{ns:dev}}\">x</a>.\n"),
        vec![("dev".into(), NsContext::Path)]
    );
}

/// Each input made one of the scanners search the rest of the file again from
/// every position, which takes hours at this size.
#[test]
fn token_and_path_scans_stay_linear_on_hostile_text() {
    // spec: NS-76
    const N: usize = 300_000;
    let none = None;
    let c = ctx(Path::new("/m/store"), &none, ItemKind::Skill, "self", &[]);

    // Unrecognized openers that all share one distant close, with and without
    // a run of whitespace before it.
    for tail in ["}}".to_string(), format!("{}}}}}", " ".repeat(N))] {
        let text = format!("{}{tail}", "{{".repeat(N));
        assert_eq!(expand_paths(&text, &c).unwrap(), text);
        assert!(bad_path_tokens(&text, &c).is_empty());
        assert!(sibling_reference_tokens(&text).is_empty());
    }

    // Distinct tokens, none of them a sibling.
    let ns: String = (0..N).map(|i| format!("{{{{ns:x{i}}}}}")).collect();
    assert_eq!(referenced_names(&ns).len(), N);
    assert_eq!(bad_names(&ns, c.scope).len(), N);
    assert_eq!(sibling_reference_tokens(&ns).len(), N);
    let paths: String = (0..N).map(|i| format!("{{{{path:x{i}}}}}")).collect();
    assert_eq!(bad_path_tokens(&paths, &c).len(), N);

    // Many of one home spelling and none of the others.
    let homes = "~/x ".repeat(N);
    assert!(detect_hardcoded_paths(&homes, &c).is_empty());
}

// ---- properties ---------------------------------------------------------

/// A store path to a sibling, as the item's author sees it installed
/// (prefix applied), written in a sentence: rewriting it to a token and
/// expanding the token gives the same text back.
// spec: CLI-136 CLI-138 TOOL-10 TOOL-12 TOOL-16
#[test]
fn a_rewritten_store_path_expands_back_to_itself() {
    use crate::test_gen::{Gen, cases};
    let sibs = [
        psib(ItemKind::Skill, "review", None),
        psib(ItemKind::Tool, "detect", Some("bin/detect")),
        psib(ItemKind::Resource, "templates", None),
        psib(ItemKind::Agent, "dev", None),
        psib(ItemKind::Rule, "style", None),
    ];
    let home = Path::new("/home/jk");
    let store = Path::new("/home/jk/.mind/store");
    cases(0x0a3e_0001, 2_000, |g: &mut Gen| {
        let prefix = g.one_in(2).then(|| "jk".to_string());
        let target = g.pick(&sibs);
        let rest = match target.kind {
            ItemKind::Tool => *g.pick(&["", "bin/detect", "lib/x.sh"]),
            _ => *g.pick(&["", "resources/pr.py", "a/b.md"]),
        };
        let mut path = format!(
            "~/.mind/store/{}/{}",
            target.kind.as_str(),
            apply(&target.name, &prefix)
        );
        if !rest.is_empty() {
            path = format!("{path}/{rest}");
        }
        let after = *g.pick(&[" now", ".", ". Then", ":", ")", ",", ""]);
        let text = format!("(run {path}{after}");
        let c = PathCtx {
            store_root: store,
            home: Some(home),
            prefix: &prefix,
            self_kind: ItemKind::Skill,
            self_name: "review",
            scope: scope(&prefix, &sibs),
        };
        let (rewritten, n) = rewrite_hardcoded_paths(&text, &c);
        assert_eq!(n, 1, "{text:?} -> {rewritten:?}");
        assert_eq!(
            expand_paths(&rewritten, &c).unwrap(),
            text,
            "{text:?} -> {rewritten:?}"
        );
    });
}
