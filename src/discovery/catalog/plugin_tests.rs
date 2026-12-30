#![cfg(test)]

use super::*;
use crate::paths::Paths;
use crate::source::{Pin, Source};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

static PLUGIN_COUNTER: AtomicU32 = AtomicU32::new(0);

/// A minimal `plugin.json`.
const ACME: &str = r#"{"name":"acme"}"#;

struct TmpDir(PathBuf);
impl TmpDir {
    fn new() -> Self {
        let n = PLUGIN_COUNTER.fetch_add(1, Ordering::SeqCst);
        let p =
            std::env::temp_dir().join(format!("mind-catalog-plugin-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        TmpDir(p)
    }
    fn path(&self) -> &std::path::Path {
        &self.0
    }
}
impl Drop for TmpDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn write_file(path: &std::path::Path, contents: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, contents).unwrap();
}

fn make_plugin_source(clone: &std::path::Path) -> Source {
    Source {
        name: "local/test/plugin-repo".to_string(),
        url: clone.to_string_lossy().into_owned(),
        host: "local".to_string(),
        owner: "test".to_string(),
        repo: "plugin-repo".to_string(),
        commit: None,
        description: None,
        alias: None,
        as_alias: None,
        pin: Pin::default(),
        roots: None,
        flat_skills: false,
        full_history: false,
        add_roots: None,
        item_path: None,
        plugin_path: None,
        plugin_components: None,
        item_kind: None,
        curated_by: None,
        origin: None,
        plugin_version: None,
        install_hooks: Vec::new(),
        items_hooks: Vec::new(),
        install_hook: None,
        install_hook_commit: None,
        profiles: None,
        profile_snapshot: None,
        whole_snapshot: None,
        auto_update: None,
        lobe: None,
        chosen_home: false,
    }
}

fn paths_for(base: &std::path::Path) -> Paths {
    Paths::new(base.to_path_buf(), base.join("claude"))
}

/// What the plugin or marketplace at `clone` declares that is not installed.
fn skipped_in(clone: &std::path::Path) -> plugin_manifest::SkippedComponents {
    skipped_components(clone, &make_plugin_source(clone), None, None)
}

/// `plugin kind:effective-name` of every item `source` offers, sorted.
fn offered(clone: &std::path::Path, source: &Source) -> Vec<String> {
    let mut items = Vec::new();
    scan_source_at(clone, source, &mut items).unwrap();
    let mut names: Vec<String> = items
        .iter()
        .map(|i| {
            let plugin = i.plugin.as_deref().unwrap_or("-");
            format!("{plugin} {}:{}", i.kind.as_str(), i.effective_name())
        })
        .collect();
    names.sort();
    names
}

// Plugin.json with skill + agent is discovered; prefix from plugin name (MKT-1, MKT-3, MKT-5).
// Agent uses NS-40 harness-name from frontmatter. No rules or tools.
#[test]
fn plugin_json_discovers_skill_and_agent_with_plugin_name_prefix() {
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/plugin-repo");

    write_file(
        &clone.join(".claude-plugin/plugin.json"),
        r#"{"name":"acme","version":"1.0","description":"Acme plugin"}"#,
    );
    write_file(
        &clone.join("skills/foo/SKILL.md"),
        "---\ndescription: foo skill\n---\n# foo\n",
    );
    // Agent with a distinct frontmatter name (NS-40 flattening)
    write_file(
        &clone.join("agents/bar.md"),
        "---\nname: bar-agent\ndescription: bar agent\n---\n# bar\n",
    );

    let paths = paths_for(base);
    let source = make_plugin_source(&clone);
    let mut items = Vec::new();
    scan_source(&paths, &source, &mut items).unwrap();

    // Skill: bare name "foo", effective name "acme:foo"
    let skill = items
        .iter()
        .find(|i| i.kind == ItemKind::Skill && i.name == "foo")
        .expect("skill 'foo' must be discovered from plugin");
    assert_eq!(
        skill.effective_name(),
        "acme:foo",
        "skill must carry plugin name as prefix (MKT-5)"
    );
    assert_eq!(skill.prefix.as_deref(), Some("acme"));

    // Agent: bare catalog name "bar" (file stem), harness name from frontmatter
    let agent = items
        .iter()
        .find(|i| i.kind == ItemKind::Agent && i.name == "bar")
        .expect("agent 'bar' must be discovered from plugin");
    assert_eq!(
        agent.agent_harness_name(),
        Some("bar-agent".to_string()),
        "agent harness name must come from frontmatter `name:` field (NS-40)"
    );

    // No rules or tools from a plugin (MKT-3)
    assert!(
        !items.iter().any(|i| i.kind == ItemKind::Rule),
        "no rules must be emitted from a plugin (MKT-3)"
    );
    assert!(
        !items.iter().any(|i| i.kind == ItemKind::Tool),
        "no tools must be emitted from a plugin (MKT-3)"
    );
}

// A plugin that ships rules/ and tools/ dirs at its root: those kinds have no
// plugin equivalent and must NOT be emitted (MKT-3). The existing discovery
// test asserts "no rules/tools" but its fixture has no such dirs, so it would
// pass even if the scan wrongly emitted them. This test creates real rules/ and
// tools/ trees to make the negative assertion load-bearing.
#[test]
fn plugin_rules_and_tools_dirs_present_are_not_emitted() {
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/plugin-repo");

    write_file(
        &clone.join(".claude-plugin/plugin.json"),
        r#"{"name":"acme"}"#,
    );
    // A supported skill so the scan produces at least one item.
    write_file(
        &clone.join("skills/foo/SKILL.md"),
        "---\ndescription: foo\n---\n# foo\n",
    );
    // A rules/ dir with a well-formed rule that convention discovery WOULD emit.
    write_file(
        &clone.join("rules/housestyle.md"),
        "---\ndescription: a rule\n---\n# housestyle\n",
    );
    // A tools/ dir with a tool that convention discovery WOULD emit.
    write_file(&clone.join("tools/helper/helper"), "#!/bin/sh\n");
    write_file(
        &clone.join("tools/helper/TOOL.md"),
        "---\ndescription: a tool\n---\n# helper\n",
    );

    let paths = paths_for(base);
    let source = make_plugin_source(&clone);
    let mut items = Vec::new();
    scan_source(&paths, &source, &mut items).unwrap();

    assert!(
        items
            .iter()
            .any(|i| i.kind == ItemKind::Skill && i.name == "foo"),
        "the plugin's skill must still be discovered"
    );
    assert!(
        !items.iter().any(|i| i.kind == ItemKind::Rule),
        "a rules/ dir at a plugin root must NOT be emitted (MKT-3): {:?}",
        items
            .iter()
            .map(|i| (i.kind, i.name.as_str()))
            .collect::<Vec<_>>()
    );
    assert!(
        !items.iter().any(|i| i.kind == ItemKind::Tool),
        "a tools/ dir at a plugin root must NOT be emitted (MKT-3): {:?}",
        items
            .iter()
            .map(|i| (i.kind, i.name.as_str()))
            .collect::<Vec<_>>()
    );
}

// A plugin agent WITHOUT a frontmatter `name:` flattens to its file stem as
// the harness name (NS-40). The existing discovery test only covers an agent
// that DOES carry a frontmatter name, so the fallback branch on the plugin
// path was untested.
#[test]
fn plugin_agent_without_frontmatter_name_flattens_to_file_stem() {
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/plugin-repo");

    write_file(
        &clone.join(".claude-plugin/plugin.json"),
        r#"{"name":"acme"}"#,
    );
    // Agent file `agents/nameless.md` with NO `name:` key in its frontmatter.
    write_file(
        &clone.join("agents/nameless.md"),
        "---\ndescription: an agent with no name field\n---\n# nameless\n",
    );

    let paths = paths_for(base);
    let source = make_plugin_source(&clone);
    let mut items = Vec::new();
    scan_source(&paths, &source, &mut items).unwrap();

    let agent = items
        .iter()
        .find(|i| i.kind == ItemKind::Agent && i.name == "nameless")
        .expect("plugin agent 'nameless' must be discovered");
    assert_eq!(
        agent.agent_harness_name(),
        Some("nameless".to_string()),
        "an agent with no frontmatter name must flatten to its file stem (NS-40)"
    );
}

// Consumer alias overrides the plugin name as the effective prefix (MKT-5).
#[test]
fn consumer_alias_overrides_plugin_name_as_prefix() {
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/plugin-repo");

    write_file(
        &clone.join(".claude-plugin/plugin.json"),
        r#"{"name":"acme"}"#,
    );
    write_file(
        &clone.join("skills/foo/SKILL.md"),
        "---\ndescription: foo\n---\n# foo\n",
    );

    let paths = paths_for(base);
    let mut source = make_plugin_source(&clone);
    source.alias = Some("z".to_string());
    let mut items = Vec::new();
    scan_source(&paths, &source, &mut items).unwrap();

    let skill = items.iter().find(|i| i.name == "foo").unwrap();
    assert_eq!(
        skill.effective_name(),
        "z:foo",
        "consumer alias must override plugin name as prefix (MKT-5)"
    );
}

// Explicitly cleared alias (Some("")) yields no prefix, overriding plugin name (MKT-5).
#[test]
fn cleared_alias_yields_no_prefix_overriding_plugin_name() {
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/plugin-repo");

    write_file(
        &clone.join(".claude-plugin/plugin.json"),
        r#"{"name":"acme"}"#,
    );
    write_file(
        &clone.join("skills/foo/SKILL.md"),
        "---\ndescription: foo\n---\n# foo\n",
    );

    let paths = paths_for(base);
    let mut source = make_plugin_source(&clone);
    source.alias = Some(String::new()); // explicit empty = clear prefix
    let mut items = Vec::new();
    scan_source(&paths, &source, &mut items).unwrap();

    let skill = items.iter().find(|i| i.name == "foo").unwrap();
    assert_eq!(
        skill.effective_name(),
        "foo",
        "an explicitly-cleared alias must suppress the plugin name prefix"
    );
    assert!(
        skill.prefix.is_none(),
        "prefix must be None when alias was cleared"
    );
}

// A [source]-only mind.toml alongside plugin.json: its prefix participates,
// and items still come from the plugin (not convention). (MKT-2)
#[test]
fn source_only_mind_toml_prefix_participates_with_plugin_json() {
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/plugin-repo");

    write_file(
        &clone.join(".claude-plugin/plugin.json"),
        r#"{"name":"acme"}"#,
    );
    write_file(
        &clone.join("skills/foo/SKILL.md"),
        "---\ndescription: foo\n---\n# foo\n",
    );
    write_file(
        &clone.join("agents/bar.md"),
        "---\ndescription: bar\n---\n# bar\n",
    );
    // [source]-only mind.toml: no [[items]] or [discover], just [source].namespace
    write_file(&clone.join("mind.toml"), "[source]\nnamespace = \"mp\"\n");
    // Also place a conventional rule that would normally be found by convention scan
    // but must NOT appear (plugin defines the items)
    write_file(
        &clone.join("rules/should-not-appear.md"),
        "---\ndescription: nope\n---\n",
    );

    let paths = paths_for(base);
    let source = make_plugin_source(&clone);
    let mut items = Vec::new();
    scan_source(&paths, &source, &mut items).unwrap();

    // [source].namespace "mp" overrides plugin name "acme"
    let skill = items
        .iter()
        .find(|i| i.kind == ItemKind::Skill && i.name == "foo")
        .expect("skill from plugin must be present");
    assert_eq!(
        skill.effective_name(),
        "mp:foo",
        "mind.toml [source].namespace must win over plugin name"
    );

    // Convention scan was skipped (rule not present)
    assert!(
        !items.iter().any(|i| i.name == "should-not-appear"),
        "convention scan must be skipped when plugin.json is present"
    );
}

// Authoritative mind.toml (with [[items]]) alongside plugin.json: plugin is suppressed (MKT-2).
#[test]
fn authoritative_mind_toml_suppresses_plugin_json() {
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/plugin-repo");

    // Plugin with a skill
    write_file(
        &clone.join(".claude-plugin/plugin.json"),
        r#"{"name":"acme"}"#,
    );
    write_file(
        &clone.join("skills/plugin-skill/SKILL.md"),
        "---\ndescription: from plugin\n---\n",
    );
    // Authoritative mind.toml declares a different item
    write_file(
        &clone.join("rules/my-rule.md"),
        "---\ndescription: my rule\n---\n",
    );
    write_file(
        &clone.join("mind.toml"),
        concat!(
            "[[items]]\n",
            "kind = \"rule\"\n",
            "name = \"my-rule\"\n",
            "path = \"rules/my-rule.md\"\n",
        ),
    );

    let paths = paths_for(base);
    let source = make_plugin_source(&clone);
    let mut items = Vec::new();
    scan_source(&paths, &source, &mut items).unwrap();

    // Only the mind.toml-declared item; plugin skill must NOT appear
    assert_eq!(
        items.len(),
        1,
        "authoritative mind.toml must suppress plugin.json (MKT-2); got: {:?}",
        items
            .iter()
            .map(|i| (i.kind, i.name.as_str()))
            .collect::<Vec<_>>()
    );
    assert_eq!(items[0].name, "my-rule");
    assert!(
        items.iter().all(|i| i.kind != ItemKind::Skill),
        "plugin skill must not appear when authoritative mind.toml is present"
    );
}

// Malformed plugin.json is propagated as a MindToml scan error (MKT-9).
#[test]
fn malformed_plugin_json_is_scan_error() {
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/plugin-repo");

    write_file(
        &clone.join(".claude-plugin/plugin.json"),
        r#"{not valid json"#,
    );

    let paths = paths_for(base);
    let source = make_plugin_source(&clone);
    let mut items = Vec::new();
    let err = scan_source(&paths, &source, &mut items).unwrap_err();
    assert!(
        matches!(err, MindError::Manifest { .. }),
        "malformed plugin.json must propagate as a Manifest error (MKT-9): {err:?}"
    );
}

// The components with no `mind` equivalent count (MKT-4); a mapped
// commands/<name>.md, which installs as the command kind, does not.
#[test]
fn skipped_components_counts_unsupported_components() {
    // spec: MKT-4 MKT-18
    let tmp = TmpDir::new();
    let plugin_root = tmp.path().join("my-plugin");

    write_file(
        &plugin_root.join("commands/review.md"),
        "---\ndescription: review\n---\n",
    );
    write_file(&plugin_root.join(".claude-plugin/plugin.json"), ACME);
    write_file(
        &plugin_root.join("hooks/hooks.json"),
        r#"{"description": "checks", "hooks": {
            "PostToolUse": [
                {"matcher": "Edit", "hooks": [{"type": "command", "command": "a"}]},
                {"matcher": "Write", "hooks": [
                    {"type": "command", "command": "a"},
                    {"type": "command", "command": "b"}
                ]}
            ],
            "Stop": [{"hooks": [{"type": "command", "command": "a"}]}]
        }}"#,
    );
    write_file(
        &plugin_root.join(".mcp.json"),
        r#"{"mcpServers": {"db": {"command": "db"}, "web": {"url": "https://x.test"}}}"#,
    );
    write_file(
        &plugin_root.join(".lsp.json"),
        r#"{"go": {"command": "gopls"}}"#,
    );
    write_file(
        &plugin_root.join("monitors/monitors.json"),
        r#"[{"name": "log", "command": "tail"}, {"name": "err", "command": "tail"}]"#,
    );
    write_file(&plugin_root.join("themes/dark.json"), "{}");
    write_file(&plugin_root.join("themes/README.md"), "");
    write_file(&plugin_root.join("output-styles/terse.md"), "");
    write_file(&plugin_root.join("output-styles/long.md"), "");

    let skipped = skipped_in(&plugin_root);
    assert_eq!(
        skipped.summary().unwrap(),
        "4 hooks, 2 mcp servers, 1 lsp server, 2 monitors, 1 theme, 2 output styles not \
         installed (no mind equivalent)"
    );
}

// A plugin says where its components are in its plugin.json too: inline, or as
// paths. One that a file and the manifest both declare is one component.
#[test]
fn skipped_components_counts_what_the_plugin_manifest_declares() {
    // spec: MKT-4
    let tmp = TmpDir::new();
    let plugin_root = tmp.path().join("my-plugin");
    write_file(
        &plugin_root.join(".claude-plugin/plugin.json"),
        r#"{"name": "acme",
            "hooks": ["./more/hooks.json", {"Stop": [{"hooks": [{"command": "s"}]}]}],
            "mcpServers": {"db": {"command": "db"}, "inline": {"command": "i"}},
            "lspServers": "./lsp.json",
            "outputStyles": ["./styles", "./one.md"],
            "experimental": {"themes": "./looks/dark.json", "monitors": [{"name": "m"}]}
        }"#,
    );
    write_file(
        &plugin_root.join("more/hooks.json"),
        r#"{"hooks": {"Stop": [{"hooks": [{"command": "s"}, {"command": "t"}]}]}}"#,
    );
    write_file(
        &plugin_root.join(".mcp.json"),
        r#"{"db": {"command": "db"}}"#,
    );
    write_file(
        &plugin_root.join("lsp.json"),
        r#"{"go": {"command": "gopls"}, "ts": {"command": "ts"}}"#,
    );
    write_file(&plugin_root.join("styles/a.md"), "");
    write_file(&plugin_root.join("one.md"), "");
    write_file(&plugin_root.join("looks/dark.json"), "{}");

    assert_eq!(
        skipped_in(&plugin_root).summary().unwrap(),
        "2 hooks, 2 mcp servers, 2 lsp servers, 1 monitor, 1 theme, 2 output styles not \
         installed (no mind equivalent)"
    );
}

// The files Claude puts on its shell's PATH. One that cannot run is not one.
#[cfg(unix)]
#[test]
fn skipped_components_counts_the_executables_of_a_plugin() {
    // spec: MKT-4
    use std::os::unix::fs::PermissionsExt as _;
    let tmp = TmpDir::new();
    let plugin_root = tmp.path().join("my-plugin");
    write_file(&plugin_root.join(".claude-plugin/plugin.json"), ACME);
    for (name, mode) in [
        ("fmt", 0o755),
        ("lint.sh", 0o755),
        (".hidden", 0o755),
        ("README.md", 0o644),
        ("lib/helper", 0o755),
    ] {
        let file = plugin_root.join("bin").join(name);
        write_file(&file, "#!/bin/sh\n");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).unwrap();
    }
    assert_eq!(
        skipped_in(&plugin_root).summary().unwrap(),
        "2 executables not installed (no mind equivalent)"
    );
}

// What cannot be read is one component, and nothing outside the repo is read.
#[cfg(unix)]
#[test]
fn skipped_components_counts_an_unreadable_declaration_once() {
    // spec: MKT-4 MKT-9
    let tmp = TmpDir::new();
    let plugin_root = tmp.path().join("my-plugin");
    let two = r#"{"a": {"command": "a"}, "b": {"command": "b"}}"#;
    write_file(&tmp.path().join("outside/mcp.json"), two);
    write_file(&tmp.path().join("outside/styles/a.md"), "");
    write_file(&tmp.path().join("outside/styles/b.md"), "");
    write_file(
        &plugin_root.join(".claude-plugin/plugin.json"),
        r#"{"name": "acme",
            "mcpServers": ["../outside/mcp.json", "./linked/mcp.json", "./gone.json", "./bad.json"]
        }"#,
    );
    write_file(&plugin_root.join("bad.json"), "{");
    std::os::unix::fs::symlink(tmp.path().join("outside"), plugin_root.join("linked")).unwrap();
    std::os::unix::fs::symlink(
        tmp.path().join("outside/styles"),
        plugin_root.join("output-styles"),
    )
    .unwrap();

    let skipped = skipped_in(&plugin_root);
    assert_eq!(skipped.mcp_servers, 4, "{skipped:?}");
    assert_eq!(skipped.output_styles, 1, "{skipped:?}");
    assert_eq!(skipped.total(), 5, "{skipped:?}");
}

// Every in-repo plugin of a marketplace counts, with what its entry declares;
// plugins that share a root share its files.
#[test]
fn skipped_components_counts_the_plugins_of_a_marketplace() {
    // spec: MKT-4 MKT-14
    let tmp = TmpDir::new();
    let clone = tmp.path().join("market");
    write_file(
        &clone.join(".claude-plugin/marketplace.json"),
        r#"{"name": "Market", "plugins": [
            {"name": "a", "source": "./plug", "skills": ["./skills/x"],
             "mcpServers": {"entry": {"command": "e"}}},
            {"name": "b", "source": "./plug", "skills": ["./skills/y"]},
            {"name": "c", "source": "./other", "hooks": "./hooks.json"},
            {"name": "gone", "source": "./gone", "mcpServers": {"g": {}}},
            {"name": "ext", "source": "https://git.test/x/y.git", "mcpServers": {"x": {}}}
        ]}"#,
    );
    write_file(
        &clone.join("plug/.mcp.json"),
        r#"{"db": {"command": "db"}}"#,
    );
    write_file(&clone.join("plug/commands/group/deep.md"), "");
    write_file(
        &clone.join("other/hooks.json"),
        r#"{"hooks": {"Stop": [{"hooks": [{"command": "s"}]}]}}"#,
    );

    assert_eq!(
        skipped_in(&clone).summary().unwrap(),
        "1 hook, 2 mcp servers not installed (no mind equivalent); 1 unmapped commands/ entry \
         not installed (mind maps only top-level .md agents and commands, and .js workflows); no \
         component at the declared paths plug/skills/x, plug/skills/y"
    );

    // The convention scan the consumer asked for has no plugins, and an item
    // link takes one item.
    let mut source = make_plugin_source(&clone);
    source.roots = Some(vec!["plug".to_string()]);
    assert_eq!(skipped_components(&clone, &source, None, None).total(), 0);
    let mut source = make_plugin_source(&clone);
    source.item_path = Some("plug/skills/x".to_string());
    assert_eq!(skipped_components(&clone, &source, None, None).total(), 0);
}

// A repo with both manifests offers its own plugin first, then the
// marketplace's other in-repo plugins; an entry for the repo's own plugin adds
// nothing.
#[test]
fn a_repo_with_both_manifests_offers_every_in_repo_plugin() {
    // spec: MKT-14 MKT-23
    let tmp = TmpDir::new();
    let clone = tmp.path().join("both");
    write_file(&clone.join(".claude-plugin/plugin.json"), ACME);
    write_file(
        &clone.join(".claude-plugin/marketplace.json"),
        r#"{"name": "Market", "plugins": [
            {"name": "own", "source": "./"},
            {"name": "extra", "source": "./plugins/extra"}
        ]}"#,
    );
    for dir in ["skills/setup", "plugins/extra/skills/setup"] {
        write_file(
            &clone.join(dir).join("SKILL.md"),
            "---\ndescription: d\n---\n",
        );
    }
    write_file(
        &clone.join("agents/helper.md"),
        "---\nname: helper\ndescription: d\n---\n",
    );

    let mut source = make_plugin_source(&clone);
    assert_eq!(
        offered(&clone, &source),
        [
            "acme agent:acme:helper",
            "acme skill:acme:setup",
            "extra skill:extra:setup"
        ]
    );
    // A consumer's namespace replaces the repo's own plugin's name, and goes in
    // front of the others'. An empty one clears the former only.
    source.alias = Some("z".to_string());
    assert_eq!(
        offered(&clone, &source),
        [
            "acme agent:z:helper",
            "acme skill:z:setup",
            "extra skill:z:extra:setup"
        ]
    );
    source.alias = Some(String::new());
    assert_eq!(
        offered(&clone, &source),
        [
            "acme agent:helper",
            "acme skill:setup",
            "extra skill:extra:setup"
        ]
    );
    // An added root's items get the repo's own plugin's namespace.
    source.alias = None;
    source.add_roots = Some(vec!["more".to_string()]);
    write_file(
        &clone.join("more/skills/late/SKILL.md"),
        "---\ndescription: d\n---\n",
    );
    assert!(offered(&clone, &source).contains(&"- skill:acme:late".to_string()));
}

// An entry with the name of the repo's own plugin is the same plugin: a second
// item of a name it has would be matched with the first one's install.
#[test]
fn an_entry_with_the_own_plugins_name_adds_no_second_item_of_a_name() {
    // spec: MKT-23
    let tmp = TmpDir::new();
    let clone = tmp.path().join("both");
    write_file(&clone.join(".claude-plugin/plugin.json"), ACME);
    write_file(
        &clone.join(".claude-plugin/marketplace.json"),
        r#"{"name": "Market", "plugins": [{"name": "acme", "source": "./next"}]}"#,
    );
    for dir in ["skills/setup", "next/skills/setup", "next/skills/more"] {
        write_file(
            &clone.join(dir).join("SKILL.md"),
            "---\ndescription: d\n---\n",
        );
    }
    let mut source = make_plugin_source(&clone);
    source.alias = Some("z".to_string());
    assert_eq!(
        offered(&clone, &source),
        ["acme skill:z:acme:more", "acme skill:z:setup"]
    );
}

// The other half of MKT-4 for commands: what the flat `.md` scan does not
// map is still a drop, so it must be counted.
#[test]
fn skipped_components_counts_nested_and_non_md_commands() {
    // spec: MKT-4 MKT-18
    let tmp = TmpDir::new();
    let plugin_root = tmp.path().join("my-plugin");

    write_file(&plugin_root.join(".claude-plugin/plugin.json"), ACME);
    // Mapped: installed as command:review, never reported as skipped.
    write_file(
        &plugin_root.join("commands/review.md"),
        "---\ndescription: review\n---\n",
    );
    // Unmapped: a nested group directory (a layout the harness allows,
    // CMD-2) and a non-markdown file.
    write_file(
        &plugin_root.join("commands/frontend/component.md"),
        "---\ndescription: component\n---\n",
    );
    write_file(&plugin_root.join("commands/do.sh"), "#!/bin/sh\n");
    // Not a component anyone meant to publish, so not a reported drop.
    write_file(&plugin_root.join("commands/.gitkeep"), "");

    let skipped = skipped_in(&plugin_root);
    assert_eq!(
        skipped.commands, 2,
        "the nested dir and the .sh must both count; the .md and the \
             dotfile must not: {skipped:?}"
    );
    assert_eq!(
        skipped.total(),
        2,
        "nothing else is present to count: {skipped:?}"
    );
    let summary = skipped.summary().expect("a drop must be reported");
    assert!(
        summary.contains("2 unmapped commands/ entries"),
        "the summary must name what was left behind: {summary}"
    );
}

// `workflows/` is counted by the same rule as `commands/`: a mapped flat
// `.js` installs and is never named, what the scan leaves is a reported
// drop.
#[test]
fn skipped_components_counts_nested_and_non_js_workflows() {
    // spec: MKT-4 WF-40
    let tmp = TmpDir::new();
    let plugin_root = tmp.path().join("my-plugin");

    write_file(&plugin_root.join(".claude-plugin/plugin.json"), ACME);
    // Mapped: installed as workflow:deploy, never reported as skipped.
    write_file(
        &plugin_root.join("workflows/deploy.js"),
        "export const meta = { name: 'deploy', description: 'd' }\n",
    );
    // Unmapped: a nested directory and a file the `.js`-exact scan skips
    // (WF-3), which the harness would not load either.
    write_file(&plugin_root.join("workflows/nested/deep.js"), "");
    write_file(&plugin_root.join("workflows/deploy.ts"), "");
    write_file(&plugin_root.join("workflows/.gitkeep"), "");

    let skipped = skipped_in(&plugin_root);
    assert_eq!(
        skipped.workflows, 2,
        "the nested dir and the .ts must both count; the .js and the \
             dotfile must not: {skipped:?}"
    );
    assert_eq!(skipped.total(), 2, "nothing else is present: {skipped:?}");
    let summary = skipped.summary().expect("a drop must be reported");
    assert!(
        summary.contains("2 unmapped workflows/ entries"),
        "the summary must name what was left behind: {summary}"
    );
}

// A symlinked `workflows/<name>.js` is NOT mapped (DSC-108), so it has to be
// counted as an unmapped entry. Otherwise the one message whose job is to
// say what was dropped calls it installed, and the entry vanishes in
// silence -- the failure mode MKT-4 exists to prevent.
#[cfg(unix)]
#[test]
fn skipped_components_counts_a_symlinked_workflow_as_unmapped() {
    // spec: MKT-4 DSC-108
    let tmp = TmpDir::new();
    let base = tmp.path();
    let plugin_root = base.join("my-plugin");

    write_file(&plugin_root.join(".claude-plugin/plugin.json"), ACME);
    // A real `.js` OUTSIDE the plugin, linked to from inside it: following
    // the link would call this mapped while the scan drops it.
    write_file(
        &base.join("outside/private.js"),
        "export const meta = { name: 'private', description: 'd' }\n",
    );
    std::fs::create_dir_all(plugin_root.join("workflows")).unwrap();
    std::os::unix::fs::symlink(
        base.join("outside/private.js"),
        plugin_root.join("workflows/leak.js"),
    )
    .unwrap();

    let skipped = skipped_in(&plugin_root);
    assert_eq!(
        skipped.workflows, 1,
        "a symlinked workflow entry is not installed, so it must be reported \
             as an unmapped entry rather than counted as mapped: {skipped:?}"
    );

    // And the two halves agree: the scan does not offer it either.
    let source = make_plugin_source(&plugin_root);
    let mut items = Vec::new();
    scan_source_at(&plugin_root, &source, &mut items).unwrap();
    assert!(
        items.is_empty(),
        "the symlinked entry must not be discovered: {items:?}"
    );
}

// A plugin whose whole `workflows/` folder is a symlink is never scanned
// (the container is refused), so the report counts the folder as ONE
// unmapped entry rather than listing the outside directory it points at.
#[cfg(unix)]
#[test]
fn skipped_components_counts_a_symlinked_workflows_dir_once() {
    // spec: MKT-4 DSC-108
    let tmp = TmpDir::new();
    let base = tmp.path();
    let plugin_root = base.join("my-plugin");
    write_file(
        &base.join("outside/a.js"),
        "export const meta = { name: 'a', description: 'd' }\n",
    );
    write_file(
        &base.join("outside/b.js"),
        "export const meta = { name: 'b', description: 'd' }\n",
    );
    write_file(&plugin_root.join(".claude-plugin/plugin.json"), ACME);
    std::os::unix::fs::symlink(base.join("outside"), plugin_root.join("workflows")).unwrap();

    let skipped = skipped_in(&plugin_root);
    assert_eq!(
        skipped.workflows, 1,
        "a symlinked workflows/ folder is one unmapped entry, not a listing of \
             the directory it points at: {skipped:?}"
    );

    let source = make_plugin_source(&plugin_root);
    let mut items = Vec::new();
    scan_source_at(&plugin_root, &source, &mut items).unwrap();
    assert!(
        !items.iter().any(|i| i.kind == ItemKind::Workflow),
        "no workflow may be discovered through a symlinked folder: {items:?}"
    );
}

// The plugin layout is not a second answer to "is a symlink an item": a
// plugin's `skills/<name>/SKILL.md` and `agents/<name>.md` are classified
// exactly as the convention scan's are.
#[cfg(unix)]
#[test]
fn plugin_component_scan_classifies_symlinks_no_follow() {
    // spec: DSC-108 MKT-3
    let tmp = TmpDir::new();
    let base = tmp.path();
    let plugin_root = base.join("my-plugin");

    write_file(&plugin_root.join(".claude-plugin/plugin.json"), ACME);
    // Real components outside the plugin, reachable only by link.
    write_file(
        &base.join("outside/realskill/SKILL.md"),
        "---\ndescription: outside skill\n---\n",
    );
    write_file(
        &base.join("outside/agent.md"),
        "---\ndescription: outside agent\n---\n",
    );
    write_file(
        &base.join("outside/anchor.md"),
        "---\ndescription: outside anchor\n---\n",
    );
    // A linked skill DIRECTORY, a real skill dir with a linked ANCHOR, and a
    // linked agent file.
    std::fs::create_dir_all(plugin_root.join("skills/anchored")).unwrap();
    std::fs::create_dir_all(plugin_root.join("agents")).unwrap();
    std::os::unix::fs::symlink(
        base.join("outside/realskill"),
        plugin_root.join("skills/linked-dir"),
    )
    .unwrap();
    std::os::unix::fs::symlink(
        base.join("outside/anchor.md"),
        plugin_root.join("skills/anchored/SKILL.md"),
    )
    .unwrap();
    std::os::unix::fs::symlink(
        base.join("outside/agent.md"),
        plugin_root.join("agents/linked.md"),
    )
    .unwrap();
    // One genuine component, so an empty result cannot pass by accident.
    write_file(
        &plugin_root.join("skills/real/SKILL.md"),
        "---\ndescription: the plugin's own skill\n---\n",
    );

    let source = make_plugin_source(&plugin_root);
    let mut items = Vec::new();
    scan_source_at(&plugin_root, &source, &mut items).unwrap();
    let names: Vec<&str> = items.iter().map(|i| i.name.as_str()).collect();
    assert_eq!(
        names,
        vec!["real"],
        "only the plugin's own non-symlinked component may be discovered: {items:?}"
    );
    assert!(
        !items
            .iter()
            .any(|i| i.description.as_deref().unwrap_or("").contains("outside")),
        "no linked-to file's description may reach the catalog: {items:?}"
    );
}

// The marketplace in-repo route reaches the same shapes through a third
// scan function, including the `skills` array that names leaf dirs
// directly rather than reading a directory.
#[cfg(unix)]
#[test]
fn marketplace_in_repo_scan_classifies_symlinks_no_follow() {
    // spec: DSC-108 MKT-14
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/plugin-repo");
    write_file(
        &base.join("outside/realskill/SKILL.md"),
        "---\ndescription: outside skill\n---\n",
    );
    std::fs::create_dir_all(clone.join("plug/skills")).unwrap();
    // A linked leaf skill dir named by the entry's `skills` array...
    std::os::unix::fs::symlink(
        base.join("outside/realskill"),
        clone.join("plug/skills/listed"),
    )
    .unwrap();
    // ...and the same shape found by the conventional branch of the scan.
    write_file(
        &clone.join(".claude-plugin/marketplace.json"),
        r#"{
                "name": "Market",
                "plugins": [
                    {"name": "listedplug", "source": "./plug", "skills": ["./skills/listed"]},
                    {"name": "scannedplug", "source": "./plug"}
                ]
            }"#,
    );

    let paths = paths_for(base);
    let source = make_plugin_source(&clone);
    let mut items = Vec::new();
    scan_source(&paths, &source, &mut items).expect("the scan must not fail");
    assert!(
        items.is_empty(),
        "neither marketplace branch may discover a symlinked skill dir: {items:?}"
    );
}

#[test]
fn plugin_with_no_commands_dir_reports_nothing_skipped() {
    // spec: MKT-4
    // An absent commands/ is not an error and not a drop (DSC-13), and a
    // hooks/ directory of scripts declares no hook.
    let tmp = TmpDir::new();
    let plugin_root = tmp.path().join("my-plugin");
    write_file(
        &plugin_root.join("skills/greet/SKILL.md"),
        "---\ndescription: greet\n---\n",
    );
    write_file(&plugin_root.join(".claude-plugin/plugin.json"), ACME);
    write_file(&plugin_root.join("hooks/setup.sh"), "#!/bin/sh\n");
    let skipped = skipped_in(&plugin_root);
    assert_eq!(skipped.commands, 0, "no commands/ dir -> nothing unmapped");
    assert!(
        skipped.summary().is_none(),
        "a plugin with only supported components reports nothing: {skipped:?}"
    );
}

// ---------------------------------------------------------------------------
// Marketplace in-repo scan tests (MKT-14)
// ---------------------------------------------------------------------------

// Two in-repo entries with explicit `skills` arrays each discover only their
// listed skill dirs, namespaced under their respective entry names.
#[test]
fn marketplace_in_repo_with_skills_array_scans_explicit_skill_dirs() {
    // spec: MKT-14
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/plugin-repo");

    // marketplace.json: two entries both pointing at "./" (the repo root),
    // each with an explicit skills array.
    write_file(
        &clone.join(".claude-plugin/marketplace.json"),
        r#"{
                "name": "Acme Market",
                "plugins": [
                    {"name": "p1", "source": "./", "skills": ["./skills/foo"]},
                    {"name": "p2", "source": "./", "skills": ["./skills/bar"]}
                ]
            }"#,
    );
    // Skill dirs at the repo root (plugin_root = clone_root for "./").
    write_file(
        &clone.join("skills/foo/SKILL.md"),
        "---\ndescription: foo skill\n---\n# foo\n",
    );
    write_file(
        &clone.join("skills/bar/SKILL.md"),
        "---\ndescription: bar skill\n---\n# bar\n",
    );

    let paths = paths_for(base);
    let source = make_plugin_source(&clone);
    let mut items = Vec::new();
    scan_source(&paths, &source, &mut items).unwrap();

    // foo should appear under p1's prefix.
    let foo = items
        .iter()
        .find(|i| i.kind == ItemKind::Skill && i.name == "foo")
        .expect("skill 'foo' must be discovered from marketplace entry p1");
    assert_eq!(
        foo.effective_name(),
        "p1:foo",
        "foo must carry entry name 'p1' as prefix (MKT-14)"
    );

    // bar should appear under p2's prefix.
    let bar = items
        .iter()
        .find(|i| i.kind == ItemKind::Skill && i.name == "bar")
        .expect("skill 'bar' must be discovered from marketplace entry p2");
    assert_eq!(
        bar.effective_name(),
        "p2:bar",
        "bar must carry entry name 'p2' as prefix (MKT-14)"
    );
}

// An in-repo entry with no `skills` array falls back to conventional skills/
// directory scanning within the plugin root.
#[test]
fn marketplace_in_repo_without_skills_array_falls_back_to_convention_scan() {
    // spec: MKT-14
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/plugin-repo");

    // One entry with source "./" and no skills field.
    write_file(
        &clone.join(".claude-plugin/marketplace.json"),
        r#"{
                "name": "Acme Market",
                "plugins": [
                    {"name": "p1", "source": "./"}
                ]
            }"#,
    );
    // Skill baz should be discovered via conventional skills/ scan.
    write_file(
        &clone.join("skills/baz/SKILL.md"),
        "---\ndescription: baz skill\n---\n# baz\n",
    );

    let paths = paths_for(base);
    let source = make_plugin_source(&clone);
    let mut items = Vec::new();
    scan_source(&paths, &source, &mut items).unwrap();

    let baz = items
        .iter()
        .find(|i| i.kind == ItemKind::Skill && i.name == "baz")
        .expect("skill 'baz' must be discovered via conventional scan when skills array is absent");
    assert_eq!(
        baz.effective_name(),
        "p1:baz",
        "baz must carry entry name 'p1' as prefix (MKT-14)"
    );
}

// An explicit `skills` array limits scanning to only the listed dirs; skills
// present in skills/ but not in the array must NOT be discovered (no double-count).
#[test]
fn marketplace_in_repo_skills_array_does_not_double_count() {
    // spec: MKT-14
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/plugin-repo");

    // Entry lists only ./skills/foo; skills/qux also exists but must be excluded.
    write_file(
        &clone.join(".claude-plugin/marketplace.json"),
        r#"{
                "name": "Acme Market",
                "plugins": [
                    {"name": "p1", "source": "./", "skills": ["./skills/foo"]}
                ]
            }"#,
    );
    write_file(
        &clone.join("skills/foo/SKILL.md"),
        "---\ndescription: foo skill\n---\n# foo\n",
    );
    // qux is in skills/ but NOT in the skills array.
    write_file(
        &clone.join("skills/qux/SKILL.md"),
        "---\ndescription: qux skill\n---\n# qux\n",
    );

    let paths = paths_for(base);
    let source = make_plugin_source(&clone);
    let mut items = Vec::new();
    scan_source(&paths, &source, &mut items).unwrap();

    // foo is discovered.
    assert!(
        items
            .iter()
            .any(|i| i.kind == ItemKind::Skill && i.name == "foo"),
        "skill 'foo' must be discovered (it is in the skills array)"
    );
    // qux is NOT discovered (not in the skills array; conventional scan bypassed).
    assert!(
        !items
            .iter()
            .any(|i| i.kind == ItemKind::Skill && i.name == "qux"),
        "skill 'qux' must NOT be discovered when it is absent from the skills array (MKT-14)"
    );
}

// Plugin whose name is a reserved kind word (e.g. "skill") falls back to no
// prefix rather than erroring -- resilience over strict enforcement (NS-25, MKT-5).
#[test]
fn plugin_with_reserved_kind_name_falls_back_to_no_prefix() {
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/plugin-repo");

    // Plugin named "skill" -- a reserved kind word per NS-25
    write_file(
        &clone.join(".claude-plugin/plugin.json"),
        r#"{"name":"skill"}"#,
    );
    write_file(
        &clone.join("skills/foo/SKILL.md"),
        "---\ndescription: foo\n---\n# foo\n",
    );

    let paths = paths_for(base);
    let source = make_plugin_source(&clone);
    let mut items = Vec::new();
    // Must NOT error; reserved kind word is silently skipped as prefix
    scan_source(&paths, &source, &mut items)
        .expect("a plugin named with a reserved kind word must not fail scan");

    let skill = items.iter().find(|i| i.name == "foo").unwrap();
    assert_eq!(
        skill.effective_name(),
        "foo",
        "reserved kind word as plugin name must fall through to no prefix"
    );
    assert!(
        skill.prefix.is_none(),
        "prefix must be None when plugin name is a reserved kind word"
    );
}

// ---------------------------------------------------------------------------
// H4: Path-traversal guard in scan_marketplace_in_repo_plugins (MKT-14, MKT-9)
// ---------------------------------------------------------------------------

// A marketplace entry whose `source` path is a symlink that points outside the
// clone root must be skipped silently -- no items, no error.
#[test]
fn marketplace_symlink_outside_clone_is_skipped() {
    // spec: MKT-14
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/plugin-repo");

    // An "outside" directory with a skill that should NOT be discovered.
    let outside = base.join("outside-clone");
    write_file(
        &outside.join("skills/secret/SKILL.md"),
        "---\ndescription: secret\n---\n",
    );

    // Create the clone root and a symlink `clone/external` -> `../outside-clone`.
    std::fs::create_dir_all(clone.join(".claude-plugin")).unwrap();
    std::os::unix::fs::symlink(&outside, clone.join("external")).unwrap();

    // marketplace.json declares an in-repo entry pointing at the symlink.
    write_file(
        &clone.join(".claude-plugin/marketplace.json"),
        r#"{
                "name": "Acme Market",
                "plugins": [
                    {"name": "escape", "source": "external"}
                ]
            }"#,
    );

    let paths = paths_for(base);
    let source = make_plugin_source(&clone);
    let mut items = Vec::new();
    // Must not error; must not discover the skill outside the clone.
    scan_source(&paths, &source, &mut items)
        .expect("path-traversal via symlink must be skipped, not errored");
    assert!(
        !items.iter().any(|i| i.name == "secret"),
        "skill behind a symlink escaping the clone must NOT be discovered (MKT-14, MKT-9)"
    );
}

// A `skills` entry is held to the same containment as the plugin root.
// `..` and absolute paths are refused by the manifest parser; one that
// reaches through a symlinked parent outside the clone is skipped here.
#[test]
fn marketplace_skills_entry_outside_clone_is_skipped() {
    // spec: MKT-14
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/plugin-repo");
    let outside = base.join("outside-clone");
    write_file(
        &outside.join("skills/secret/SKILL.md"),
        "---\ndescription: secret\n---\n",
    );
    write_file(
        &clone.join("skills/ok/SKILL.md"),
        "---\ndescription: ok\n---\n",
    );
    std::fs::create_dir_all(clone.join("linked")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(outside.join("skills"), clone.join("linked/skills")).unwrap();
    write_file(
        &clone.join(".claude-plugin/marketplace.json"),
        r#"{
                "name": "Acme Market",
                "plugins": [
                    {"name": "p", "source": "./", "skills": [
                        "./skills/ok",
                        "./linked/skills/secret"
                    ]}
                ]
            }"#,
    );

    let paths = paths_for(base);
    let source = make_plugin_source(&clone);
    let mut items = Vec::new();
    scan_source(&paths, &source, &mut items).unwrap();
    assert!(
        items.iter().any(|i| i.name == "ok"),
        "the in-clone skill is still offered"
    );
    assert!(
        !items.iter().any(|i| i.name == "secret"),
        "a skill path escaping the clone must not be offered: {:?}",
        items.iter().map(|i| &i.path).collect::<Vec<_>>()
    );
}

// ---------------------------------------------------------------------------
// H5 / M13: per-plugin namespacing when has_explicit_prefix=true (MKT-13)
// ---------------------------------------------------------------------------

// No explicit consumer override: entry name is used as the default prefix (MKT-8).
// Verifies the pre-existing baseline still passes after the H5 refactor.
#[test]
fn marketplace_no_override_uses_entry_name_as_prefix() {
    // spec: MKT-14 MKT-13
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/plugin-repo");

    write_file(
        &clone.join(".claude-plugin/marketplace.json"),
        r#"{
                "name": "Market",
                "plugins": [
                    {"name": "myplugin", "source": "./", "skills": ["./skills/alpha"]}
                ]
            }"#,
    );
    write_file(
        &clone.join("skills/alpha/SKILL.md"),
        "---\ndescription: alpha\n---\n",
    );

    // No alias set -> no explicit override.
    let paths = paths_for(base);
    let source = make_plugin_source(&clone);
    let mut items = Vec::new();
    scan_source(&paths, &source, &mut items).unwrap();

    let skill = items
        .iter()
        .find(|i| i.kind == ItemKind::Skill && i.name == "alpha")
        .expect("skill 'alpha' must be discovered");
    assert_eq!(
        skill.effective_name(),
        "myplugin:alpha",
        "entry name must be the default prefix when no consumer override is set (MKT-8)"
    );
}

// NS-25: an entry named after any kind word, not only the original four, is
// not a prefix; `command:alpha` would read as a kind-qualified ref.
#[test]
fn marketplace_entry_named_after_any_kind_word_is_not_a_prefix() {
    // spec: NS-25 MKT-8
    for word in ["command", "workflow", "resource", "skill"] {
        let tmp = TmpDir::new();
        let base = tmp.path();
        let clone = base.join("sources/local/test/plugin-repo");
        write_file(
            &clone.join(".claude-plugin/marketplace.json"),
            &format!(r#"{{"name": "Market", "plugins": [{{"name": "{word}", "source": "./"}}]}}"#),
        );
        write_file(
            &clone.join("skills/alpha/SKILL.md"),
            "---\ndescription: alpha\n---\n",
        );
        let paths = paths_for(base);
        let source = make_plugin_source(&clone);
        let mut items = Vec::new();
        scan_source(&paths, &source, &mut items).unwrap();
        let skill = items
            .iter()
            .find(|i| i.kind == ItemKind::Skill && i.name == "alpha")
            .expect("skill 'alpha' must be discovered");
        assert_eq!(skill.effective_name(), "alpha", "entry named {word}");
    }
}

// Explicit outer prefix set (Some("outer")): items are named outer:entry:skill.
#[test]
fn marketplace_outer_prefix_combines_with_entry_name() {
    // spec: MKT-14 MKT-13
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/plugin-repo");

    write_file(
        &clone.join(".claude-plugin/marketplace.json"),
        r#"{
                "name": "Market",
                "plugins": [
                    {"name": "myplugin", "source": "./", "skills": ["./skills/beta"]}
                ]
            }"#,
    );
    write_file(
        &clone.join("skills/beta/SKILL.md"),
        "---\ndescription: beta\n---\n",
    );

    // Set alias "outer" -> has_explicit_prefix=true, outer_prefix=Some("outer").
    let paths = paths_for(base);
    let mut source = make_plugin_source(&clone);
    source.alias = Some("outer".to_string());
    let mut items = Vec::new();
    scan_source(&paths, &source, &mut items).unwrap();

    let skill = items
        .iter()
        .find(|i| i.kind == ItemKind::Skill && i.name == "beta")
        .expect("skill 'beta' must be discovered");
    assert_eq!(
        skill.effective_name(),
        "outer:myplugin:beta",
        "outer prefix and entry name must combine (MKT-13): outer:entry:item"
    );
}

// Explicit empty prefix (namespace=""): outer prefix cleared but per-plugin
// entry-name prefix remains intact (MKT-13).
#[test]
fn marketplace_cleared_outer_prefix_keeps_entry_name_prefix() {
    // spec: MKT-14 MKT-13
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/plugin-repo");

    write_file(
        &clone.join(".claude-plugin/marketplace.json"),
        r#"{
                "name": "Market",
                "plugins": [
                    {"name": "myplugin", "source": "./", "skills": ["./skills/gamma"]}
                ]
            }"#,
    );
    write_file(
        &clone.join("skills/gamma/SKILL.md"),
        "---\ndescription: gamma\n---\n",
    );

    // alias = Some("") -> has_explicit_prefix=true, outer_prefix=None (cleared).
    let paths = paths_for(base);
    let mut source = make_plugin_source(&clone);
    source.alias = Some(String::new());
    let mut items = Vec::new();
    scan_source(&paths, &source, &mut items).unwrap();

    let skill = items
        .iter()
        .find(|i| i.kind == ItemKind::Skill && i.name == "gamma")
        .expect("skill 'gamma' must be discovered");
    assert_eq!(
        skill.effective_name(),
        "myplugin:gamma",
        "cleared outer prefix must leave per-plugin entry-name prefix intact (MKT-13)"
    );
}

// ---------------------------------------------------------------------------
// M5a: ANSI stripping of entry.name before use as prefix (MKT-14)
// ---------------------------------------------------------------------------

// An entry whose name contains ANSI escape sequences must produce a clean prefix.
#[test]
fn marketplace_entry_name_with_ansi_produces_clean_prefix() {
    // spec: MKT-14
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/plugin-repo");

    // Entry name with embedded ANSI bold sequence: "\x1b[1mplugin\x1b[0m"
    write_file(
        &clone.join(".claude-plugin/marketplace.json"),
        "{\"name\":\"Market\",\"plugins\":[{\"name\":\"\\u001b[1mplugin\\u001b[0m\",\"source\":\"./\",\"skills\":[\"./skills/delta\"]}]}",
    );
    write_file(
        &clone.join("skills/delta/SKILL.md"),
        "---\ndescription: delta\n---\n",
    );

    let paths = paths_for(base);
    let source = make_plugin_source(&clone);
    let mut items = Vec::new();
    scan_source(&paths, &source, &mut items).unwrap();

    let skill = items
        .iter()
        .find(|i| i.kind == ItemKind::Skill && i.name == "delta")
        .expect("skill 'delta' must be discovered");
    // The effective prefix must be "plugin" with ANSI stripped, not the raw ANSI string.
    assert_eq!(
        skill.effective_name(),
        "plugin:delta",
        "ANSI sequences in entry.name must be stripped before use as prefix (MKT-14)"
    );
    // The raw ANSI sequence must NOT appear in the prefix.
    assert!(
        !skill.prefix.as_deref().unwrap_or("").contains('\x1b'),
        "prefix must not contain raw ANSI escape (\\x1b) after stripping"
    );
    // Positive check: prefix is the clean "plugin".
    assert_eq!(
        skill.prefix.as_deref(),
        Some("plugin"),
        "prefix must be 'plugin' after stripping ANSI escapes"
    );
}

// ---------------------------------------------------------------------------
// M12: Agent scanning in scan_marketplace_in_repo_plugins (MKT-14)
// ---------------------------------------------------------------------------

// A marketplace in-repo entry with no `skills` array and an agent markdown file
// must discover the agent as ItemKind::Agent.
#[test]
fn marketplace_in_repo_entry_discovers_agents() {
    // spec: MKT-14
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/plugin-repo");

    // Entry points at "./" with no skills array; place an agent file.
    write_file(
        &clone.join(".claude-plugin/marketplace.json"),
        r#"{
                "name": "Acme Market",
                "plugins": [
                    {"name": "acme", "source": "./"}
                ]
            }"#,
    );
    write_file(
        &clone.join("agents/myagent.md"),
        "---\ndescription: my agent\n---\n# myagent\n",
    );

    let paths = paths_for(base);
    let source = make_plugin_source(&clone);
    let mut items = Vec::new();
    scan_source(&paths, &source, &mut items).unwrap();

    let agent = items
        .iter()
        .find(|i| i.kind == ItemKind::Agent && i.name == "myagent")
        .expect("agent 'myagent' must be discovered from marketplace in-repo entry");
    assert_eq!(
        agent.effective_name(),
        "acme:myagent",
        "agent must be namespaced under its marketplace entry name (MKT-14)"
    );
}

#[test]
fn mkt15_mind_toml_roots_suppress_plugin_manifest_own_items() {
    // spec: MKT-15
    // A repo ships a `.claude-plugin/plugin.json` AND a mind.toml declaring a
    // `[source].roots` scan layout. The roots layout is an own-item directive:
    // it suppresses the plugin manifest's own-item layer, so convention
    // discovery under the root supplies the repo's items and the plugin's
    // components are NOT scanned.
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/plugin-repo");

    // The plugin manifest would (absent MKT-15) contribute skills/greet.
    write_file(
        &clone.join(".claude-plugin/plugin.json"),
        "{\n  \"name\": \"acme-tools\",\n  \"version\": \"1.0.0\"\n}\n",
    );
    write_file(
        &clone.join("skills/greet/SKILL.md"),
        "---\nname: greet\ndescription: plugin greet\n---\n# greet\n",
    );
    // The mind.toml relocates convention to pkg/, where the repo's own skill lives.
    write_file(&clone.join("mind.toml"), "[source]\nroots = [\"pkg\"]\n");
    write_file(
        &clone.join("pkg/skills/own/SKILL.md"),
        "---\nname: own\ndescription: convention own skill\n---\n# own\n",
    );

    let paths = paths_for(base);
    let source = make_plugin_source(&clone);
    let mut items = Vec::new();
    scan_source(&paths, &source, &mut items).unwrap();

    let names: Vec<&str> = items.iter().map(|i| i.name.as_str()).collect();
    assert!(
        names.contains(&"own"),
        "convention skill under the declared root must be discovered: {names:?}"
    );
    assert!(
        !names.contains(&"greet"),
        "the plugin manifest's own items must be suppressed by the roots layout (MKT-15): {names:?}"
    );
}

#[test]
fn mkt15_mind_toml_flat_skills_suppress_marketplace_own_items() {
    // spec: MKT-15
    // A repo ships a `.claude-plugin/marketplace.json` (in-repo plugin) AND a
    // mind.toml declaring `[source].flat-skills`. The flat layout is an
    // own-item directive: it suppresses the marketplace's in-repo plugin scan,
    // and flat convention discovery supplies the repo's own skills instead.
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/plugin-repo");

    write_file(
        &clone.join(".claude-plugin/marketplace.json"),
        r#"{
                "name": "Acme Market",
                "plugins": [
                    {"name": "acme", "source": "./plugins/alpha"}
                ]
            }"#,
    );
    // The in-repo plugin the marketplace would contribute (suppressed).
    write_file(
        &clone.join("plugins/alpha/skills/mkt/SKILL.md"),
        "---\nname: mkt\ndescription: marketplace skill\n---\n# mkt\n",
    );
    // Flat convention layout: a bare skill dir at the repo root.
    write_file(&clone.join("mind.toml"), "[source]\nflat-skills = true\n");
    write_file(
        &clone.join("own/SKILL.md"),
        "---\nname: own\ndescription: flat own skill\n---\n# own\n",
    );

    let paths = paths_for(base);
    let source = make_plugin_source(&clone);
    let mut items = Vec::new();
    scan_source(&paths, &source, &mut items).unwrap();

    let names: Vec<&str> = items.iter().map(|i| i.name.as_str()).collect();
    assert!(
        names.contains(&"own"),
        "flat convention skill at the repo root must be discovered: {names:?}"
    );
    assert!(
        !names.contains(&"mkt"),
        "the marketplace's in-repo plugin items must be suppressed by the flat layout (MKT-15): {names:?}"
    );
}

#[test]
fn mkt16_bare_discover_sources_does_not_suppress_marketplace_own_items() {
    // spec: MKT-16
    // A repo ships a `.claude-plugin/marketplace.json` (in-repo plugin) AND a
    // mind.toml whose only discovery content is `[discover].sources` (a curator
    // directive over OTHER repos, not an own-item directive). The marketplace
    // still defines the immediate source: its in-repo plugin items ARE
    // discovered. (The nested curator sources are melded at meld time in
    // commands/; this scan-level test asserts the compose, i.e. no
    // suppression of the manifest's own items.)
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/plugin-repo");

    write_file(
        &clone.join(".claude-plugin/marketplace.json"),
        r#"{
                "name": "Acme Market",
                "plugins": [
                    {"name": "acme", "source": "./plugins/alpha"}
                ]
            }"#,
    );
    write_file(
        &clone.join("plugins/alpha/skills/mkt/SKILL.md"),
        "---\nname: mkt\ndescription: marketplace skill\n---\n# mkt\n",
    );
    // A bare [discover].sources list: curator only, not an own-item directive.
    write_file(
        &clone.join("mind.toml"),
        "[source]\ndescription = \"marketplace + curator\"\n\n[discover]\nsources = [{ source = \"owner/repo\" }]\n",
    );

    let paths = paths_for(base);
    let source = make_plugin_source(&clone);
    let mut items = Vec::new();
    scan_source(&paths, &source, &mut items).unwrap();

    let mkt = items
        .iter()
        .find(|i| i.kind == ItemKind::Skill && i.name == "mkt")
        .expect("the marketplace's in-repo plugin skill must still be discovered (MKT-16)");
    assert_eq!(
        mkt.effective_name(),
        "acme:mkt",
        "the in-repo plugin skill keeps its marketplace-entry namespace (MKT-8)"
    );
}

// ---------------------------------------------------------------------------
// Declared component paths (MKT-26..28)
// ---------------------------------------------------------------------------

/// A repo `name` with `files`: skills, agents, and commands by path alone, any
/// other with its text.
fn repo_with(tmp: &TmpDir, name: &str, files: &[(&str, &str)]) -> PathBuf {
    let clone = tmp.path().join(name);
    std::fs::create_dir_all(&clone).unwrap();
    for (path, text) in files {
        let text = match *text {
            "" => "---\ndescription: d\n---\n",
            text => text,
        };
        write_file(&clone.join(path), text);
    }
    clone
}

/// A `plugin.json` with `keys`, JSON members beside its `name`.
fn plugin_json(keys: &str) -> String {
    format!(r#"{{"name":"acme",{keys}}}"#)
}

/// `kind:bare-name` of every item a repo of its own offers.
fn bare_names(clone: &std::path::Path) -> Vec<String> {
    let mut items = Vec::new();
    scan_source_at(clone, &make_plugin_source(clone), &mut items).unwrap();
    let mut names: Vec<String> = items
        .iter()
        .map(|i| format!("{}:{}", i.kind.as_str(), i.name))
        .collect();
    names.sort();
    names
}

// `skills` adds to `skills/`; the other keys replace the directory of their
// kind. A path is one component or a directory of them.
#[test]
fn a_plugin_manifest_says_where_its_components_are() {
    // spec: MKT-26 WF-41
    let files: &[(&str, &str)] = &[
        ("skills/std/SKILL.md", ""),
        ("more/one/SKILL.md", ""),
        ("more/two/SKILL.md", ""),
        ("agents/std.md", ""),
        ("reviewers/sec.md", ""),
        ("commands/std.md", ""),
        ("extras/fix.md", ""),
        ("extras/run.md", ""),
        ("workflows/std.js", "export const meta = {}\n"),
        ("flows/ship.js", "export const meta = {}\n"),
    ];
    let std = ["agent:std", "command:std", "skill:std", "workflow:std"];
    let cases: &[(&str, &[&str])] = &[
        (r#""version":"1""#, &std),
        (
            r#""skills":"./more""#,
            &[
                "agent:std",
                "command:std",
                "skill:one",
                "skill:std",
                "skill:two",
                "workflow:std",
            ],
        ),
        (
            r#""skills":["./more/two","./skills/std"]"#,
            &[
                "agent:std",
                "command:std",
                "skill:std",
                "skill:two",
                "workflow:std",
            ],
        ),
        (
            r#""agents":"./reviewers/sec.md","commands":["extras"],"workflows":"./flows/""#,
            &[
                "agent:sec",
                "command:fix",
                "command:run",
                "skill:std",
                "workflow:ship",
            ],
        ),
        (
            r#""agents":["./agents/","./reviewers"],"commands":[]"#,
            &["agent:sec", "agent:std", "skill:std", "workflow:std"],
        ),
        (
            r#""experimental":{"workflows":["./flows/ship.js"]},"agents":null"#,
            &["agent:std", "command:std", "skill:std", "workflow:ship"],
        ),
    ];
    for (i, (keys, want)) in cases.iter().enumerate() {
        let tmp = TmpDir::new();
        let clone = repo_with(&tmp, &format!("repo-{i}"), files);
        write_file(
            &clone.join(".claude-plugin/plugin.json"),
            &plugin_json(keys),
        );
        assert_eq!(bare_names(&clone), *want, "{keys}");
        assert!(skipped_in(&clone).summary().is_none(), "{keys}");
    }
}

// A `commands` map names its commands, and may describe them; one that holds the
// text itself has no file to install.
#[test]
fn a_commands_map_names_its_commands() {
    // spec: MKT-26 MKT-4
    let tmp = TmpDir::new();
    let clone = repo_with(
        &tmp,
        "mapped",
        &[
            ("commands/std.md", ""),
            ("docs/about.md", "---\ndescription: the file's\n---\n"),
            (
                ".claude-plugin/plugin.json",
                &plugin_json(
                    r#""commands":{
                        "about":{"source":"./docs/about.md","description":"the manifest's"},
                        "again":{"source":"./docs/about.md"},
                        "short":"./docs/about.md",
                        "a/b":{"source":"./docs/about.md"},
                        "inline":{"content":"Say hello."}}"#,
                ),
            ),
        ],
    );
    let mut items = Vec::new();
    scan_source_at(&clone, &make_plugin_source(&clone), &mut items).unwrap();
    let mut got: Vec<(&str, Option<&str>)> = items
        .iter()
        .map(|i| (i.name.as_str(), i.description.as_deref()))
        .collect();
    got.sort();
    assert_eq!(
        got,
        [
            ("about", Some("the manifest's")),
            ("again", Some("the file's")),
            ("short", Some("the file's")),
        ],
        "an unsafe name is dropped"
    );
    assert_eq!(
        skipped_in(&clone).summary().unwrap(),
        "1 inline command not installed (no mind equivalent)"
    );
}

// Only `commands` takes a map, as in Claude.
#[test]
fn a_map_of_another_kind_offers_nothing_and_is_named() {
    // spec: MKT-26
    let map = r#"{"about":{"source":"./docs/about"}}"#;
    let keys = [
        format!(r#""skills":{map}"#),
        format!(r#""agents":{map}"#),
        format!(r#""experimental":{{"workflows":{map}}}"#),
    ];
    let in_plugin_json = plugin_json(&keys.join(","));
    let in_entry = format!(
        r#"{{"name":"m","plugins":[{{"name":"p","source":"./",{}}}]}}"#,
        keys.join(",")
    );
    for (manifest, text) in [
        ("plugin.json", in_plugin_json),
        ("marketplace.json", in_entry),
    ] {
        let tmp = TmpDir::new();
        let clone = repo_with(
            &tmp,
            "maps",
            &[
                ("skills/std/SKILL.md", ""),
                ("commands/std.md", ""),
                ("docs/about/SKILL.md", ""),
                (&format!(".claude-plugin/{manifest}"), &text),
            ],
        );
        assert_eq!(
            bare_names(&clone),
            ["command:std", "skill:std"],
            "{manifest}"
        );
        let skipped = skipped_in(&clone);
        assert_eq!(skipped.maps.len(), 3, "{manifest}: {skipped:?}");
        let summary = skipped.summary().unwrap();
        assert!(
            summary.starts_with(
                "`agents` is a map in a plugin manifest, where only `commands` can be one; "
            ),
            "{summary}"
        );
    }
}

// A declared path that has nothing to offer costs only itself.
#[cfg(unix)]
#[test]
fn a_declared_path_with_no_component_is_named() {
    // spec: MKT-26 MKT-9 DSC-108
    let tmp = TmpDir::new();
    write_file(&tmp.path().join("outside/s/SKILL.md"), "");
    write_file(&tmp.path().join("outside/a.md"), "");
    let clone = repo_with(
        &tmp,
        "broken",
        &[
            ("skills/std/SKILL.md", ""),
            ("notes.txt", "x"),
            (
                ".claude-plugin/plugin.json",
                &plugin_json(
                    r#""skills":["../outside/s","./linked/s","./gone"],
                       "agents":["/etc/a.md","./linked/a.md","./link.md","./notes.txt",{"x":1}],
                       "commands":{"all":"./"}"#,
                ),
            ),
        ],
    );
    std::os::unix::fs::symlink(tmp.path().join("outside"), clone.join("linked")).unwrap();
    std::os::unix::fs::symlink(clone.join("skills/std/SKILL.md"), clone.join("link.md")).unwrap();

    assert_eq!(bare_names(&clone), ["skill:std"]);
    let skipped = skipped_in(&clone);
    assert_eq!(
        skipped.missing,
        [
            "../outside/s",
            "linked/s",
            "gone",
            "/etc/a.md",
            "linked/a.md",
            "link.md",
            "notes.txt",
            r#"{"x":1}"#,
            ".",
        ]
    );
    assert_eq!(
        skipped.summary().unwrap(),
        "no component at the declared paths ../outside/s, linked/s, gone, /etc/a.md, linked/a.md, \
         and 4 more"
    );
}

// What a flat scan leaves behind counts in the directories that are read, and
// only there.
#[test]
fn unmapped_entries_count_in_the_directories_read() {
    // spec: MKT-4 MKT-26
    let files: &[(&str, &str)] = &[
        ("agents/review/deep.md", ""),
        ("agents/flat.md", ""),
        ("commands/group/deep.md", ""),
        ("extras/do.sh", "x"),
        ("extras/fix.md", ""),
    ];
    for (keys, agents, commands) in [
        (r#""version":"1""#, 1, 1),
        (r#""commands":"./extras""#, 1, 1),
        (r#""commands":["./commands/group","./commands"]"#, 1, 0),
        (r#""agents":["./agents","./agents/review/deep.md"]"#, 0, 1),
        (r#""agents":"./agents/flat.md","commands":[]"#, 0, 0),
        (r#""commands":"./""#, 1, 0),
    ] {
        let tmp = TmpDir::new();
        let clone = repo_with(&tmp, "repo", files);
        write_file(
            &clone.join(".claude-plugin/plugin.json"),
            &plugin_json(keys),
        );
        let skipped = skipped_in(&clone);
        assert_eq!(
            (skipped.agents, skipped.commands),
            (agents, commands),
            "{keys}"
        );
        assert_eq!(skipped.total(), agents + commands, "{keys}");
    }
}

// A marketplace entry is the manifest of a plugin without one, and adds to one
// that has it.
#[test]
fn an_entrys_component_paths_join_those_of_the_plugin() {
    // spec: MKT-26 MKT-14
    let tmp = TmpDir::new();
    let clone = repo_with(
        &tmp,
        "market",
        &[
            (
                ".claude-plugin/marketplace.json",
                r#"{"name":"m","plugins":[
                    {"name":"bare","source":"./bare","agents":"./extra/two.md","skills":"./more"},
                    {"name":"own","source":"./own","agents":"./extra/two.md","skills":["./more"]},
                    {"name":"bad","source":"./bad","commands":"./extra"}]}"#,
            ),
            ("bare/agents/std.md", ""),
            ("bare/extra/two.md", ""),
            ("bare/skills/std/SKILL.md", ""),
            ("bare/more/late/SKILL.md", ""),
            (
                "own/.claude-plugin/plugin.json",
                r#"{"commands":"./cmds","skills":"./own-skills"}"#,
            ),
            ("own/agents/std.md", ""),
            ("own/extra/two.md", ""),
            ("own/commands/std.md", ""),
            ("own/cmds/run.md", ""),
            ("own/skills/std/SKILL.md", ""),
            ("own/more/late/SKILL.md", ""),
            ("own/own-skills/mine/SKILL.md", ""),
            ("bad/.claude-plugin/plugin.json", "{"),
            ("bad/commands/std.md", ""),
            ("bad/extra/run.md", ""),
        ],
    );
    assert_eq!(
        offered(&clone, &make_plugin_source(&clone)),
        [
            "bad command:bad:run",
            "bare agent:bare:two",
            "bare skill:bare:late",
            "bare skill:bare:std",
            "own agent:own:std",
            "own agent:own:two",
            "own command:own:run",
            "own skill:own:late",
            "own skill:own:mine",
            "own skill:own:std",
        ]
    );
    let (_, problems) = collecting_dropped(|| offered(&clone, &make_plugin_source(&clone)));
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(
        problems[0].contains("bad/.claude-plugin/plugin.json")
            && problems[0].ends_with("the plugin is read as one without a plugin.json"),
        "{problems:?}"
    );
}

// Two declared paths can lead to components of one name.
#[test]
fn the_first_of_two_components_of_a_name_is_offered() {
    // spec: MKT-26 MKT-23
    let tmp = TmpDir::new();
    let clone = repo_with(
        &tmp,
        "twice",
        &[
            (
                ".claude-plugin/plugin.json",
                &plugin_json(r#""skills":["./b/x","./a/x"]"#),
            ),
            ("a/x/SKILL.md", ""),
            ("b/x/SKILL.md", "---\ndescription: first\n---\n"),
        ],
    );
    let source = make_plugin_source(&clone);
    let mut items = Vec::new();
    let (_, dropped) = collecting_dropped(|| scan_source_at(&clone, &source, &mut items).unwrap());
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(items[0].description.as_deref(), Some("first"));
    assert_eq!(
        dropped,
        ["skill:acme:x is not offered: the source already offers another item of that name"]
    );
}

// The components of an external entry make a plugin of a repo without a
// manifest. Its own mind.toml comes first.
#[test]
fn an_external_entrys_component_paths_are_read() {
    // spec: MKT-27
    let tmp = TmpDir::new();
    let files: &[(&str, &str)] = &[
        ("skills/std/SKILL.md", ""),
        ("pack/late/SKILL.md", ""),
        ("rules/style.md", ""),
        ("commands/std.md", ""),
        ("cmds/run.md", ""),
    ];
    let clone = repo_with(&tmp, "ext", files);
    let mut source = make_plugin_source(&clone);
    source.alias = Some("ext".to_string());
    assert_eq!(
        offered(&clone, &source),
        ["- command:ext:std", "- rule:ext:style", "- skill:ext:std"],
        "by convention"
    );
    let keys = serde_json::json!({"skills": ["./pack"], "commands": "./cmds"});
    source.plugin_components =
        plugin_manifest::ComponentPaths::from_keys(keys.as_object().unwrap()).declared();
    let with_paths = ["- command:ext:run", "- skill:ext:late", "- skill:ext:std"];
    assert_eq!(offered(&clone, &source), with_paths);

    // The same plugin in a directory of its repo.
    let mono = tmp.path().join("mono");
    for (path, _) in files {
        write_file(&mono.join("plug").join(path), "---\ndescription: d\n---\n");
    }
    source.plugin_path = Some("plug".to_string());
    assert_eq!(offered(&mono, &source), with_paths);
    source.plugin_path = None;

    write_file(&clone.join(".claude-plugin/plugin.json"), ACME);
    assert_eq!(
        offered(&clone, &source),
        [
            "- command:ext:run",
            "- command:ext:std",
            "- skill:ext:late",
            "- skill:ext:std"
        ],
        "an entry replaces no default directory of a plugin.json"
    );
    write_file(
        &clone.join("mind.toml"),
        "[discover]\nskills = { include = [\"pack/*/SKILL.md\"] }\n",
    );
    assert_eq!(offered(&clone, &source), ["- skill:ext:late"]);
}

// A plugin that is one skill, whose directory's name is only that of a clone.
#[test]
fn a_plugin_may_be_one_skill() {
    // spec: MKT-28
    let named = "---\nname: lint\ndescription: d\n---\n";
    for (keys, text, extra, want) in [
        (r#""version":"1""#, named, "", &["skill:lint"][..]),
        (r#""version":"1""#, "", "", &["skill:acme"]),
        (
            r#""skills":"./""#,
            "---\nname: a/b\n---\n",
            "",
            &["skill:acme"],
        ),
        (
            r#""skills":["."]"#,
            named,
            "skills/std/SKILL.md",
            &["skill:lint", "skill:std"],
        ),
        (
            r#""version":"1""#,
            named,
            "skills/std/SKILL.md",
            &["skill:std"],
        ),
        (r#""skills":[]"#, named, "", &[]),
    ] {
        let tmp = TmpDir::new();
        let manifest = plugin_json(keys);
        let mut files = vec![
            (".claude-plugin/plugin.json", manifest.as_str()),
            ("SKILL.md", text),
        ];
        if !extra.is_empty() {
            files.push((extra, ""));
        }
        let clone = repo_with(&tmp, "repo", &files);
        assert_eq!(bare_names(&clone), want, "{keys} {text:?} {extra}");
    }

    // Plugins of a marketplace are called what their entries are.
    let tmp = TmpDir::new();
    let clone = repo_with(
        &tmp,
        "market",
        &[
            (
                ".claude-plugin/marketplace.json",
                r#"{"name":"m","plugins":[{"name":"p","source":"./plugins/dir"}]}"#,
            ),
            ("plugins/dir/SKILL.md", ""),
        ],
    );
    assert_eq!(
        offered(&clone, &make_plugin_source(&clone)),
        ["p skill:p:p"]
    );
}
