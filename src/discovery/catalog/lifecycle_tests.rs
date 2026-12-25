#![cfg(test)]

use super::*;
use std::sync::atomic::{AtomicU32, Ordering};

static N: AtomicU32 = AtomicU32::new(0);

fn tmp() -> PathBuf {
    let n = N.fetch_add(1, Ordering::SeqCst);
    let p = std::env::temp_dir().join(format!("mind-lifecycle-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn write(path: &Path, contents: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, contents).unwrap();
}

fn source_for(clone: &Path) -> Source {
    use crate::source::Pin;
    Source {
        name: "local/test/repo".to_string(),
        url: clone.to_string_lossy().into_owned(),
        host: "local".to_string(),
        owner: "test".to_string(),
        repo: "repo".to_string(),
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

#[test]
fn item_install_uninstall_hooks_from_mind_toml_on_any_kind() {
    // spec: HOOK-80
    // A `mind.toml` [[items]].install/.uninstall is valid on a non-tool kind
    // (here a rule), unlike `bin`/`build` which are tool-only.
    let base = tmp();
    let clone = base.join("sources/local/test/repo");
    write(
        &clone.join("guidelines/style.md"),
        "---\ndescription: style\n---\n# style\n",
    );
    write(
        &clone.join("mind.toml"),
        concat!(
            "[[items]]\n",
            "kind = \"rule\"\n",
            "name = \"style\"\n",
            "path = \"guidelines/style.md\"\n",
            "install = \"echo set-up\"\n",
            "uninstall = \"echo tear-down\"\n",
        ),
    );
    let paths = Paths::new(base.clone(), base.join("claude"));
    let mut items = Vec::new();
    scan_source(&paths, &source_for(&clone), &mut items).unwrap();
    let rule = items.iter().find(|i| i.name == "style").unwrap();
    assert_eq!(rule.install_hooks()[0].run, "echo set-up");
    assert_eq!(rule.uninstall_hooks()[0].run, "echo tear-down");
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn item_hooks_from_tool_md_frontmatter() {
    // spec: HOOK-80
    // A tool's TOOL.md may carry install:/uninstall: in frontmatter.
    let base = tmp();
    let clone = base.join("sources/local/test/repo");
    write(
        &clone.join("tools/helper/TOOL.md"),
        "---\ndescription: helper\ninstall: make setup\nuninstall: make cleanup\n---\n# helper\n",
    );
    write(&clone.join("tools/helper/helper"), "#!/bin/sh\n");
    let paths = Paths::new(base.clone(), base.join("claude"));
    let mut items = Vec::new();
    scan_source(&paths, &source_for(&clone), &mut items).unwrap();
    let tool = items.iter().find(|i| i.name == "helper").unwrap();
    assert_eq!(tool.install_hooks()[0].run, "make setup");
    assert_eq!(tool.uninstall_hooks()[0].run, "make cleanup");
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn empty_item_hook_is_treated_as_absent() {
    // spec: HOOK-80
    // An empty/whitespace install or uninstall is absent (HOOK-3).
    let base = tmp();
    let clone = base.join("sources/local/test/repo");
    write(
        &clone.join("guidelines/style.md"),
        "---\ndescription: style\n---\n# style\n",
    );
    write(
        &clone.join("mind.toml"),
        concat!(
            "[[items]]\n",
            "kind = \"rule\"\n",
            "name = \"style\"\n",
            "path = \"guidelines/style.md\"\n",
            "install = \"   \"\n",
        ),
    );
    let paths = Paths::new(base.clone(), base.join("claude"));
    let mut items = Vec::new();
    scan_source(&paths, &source_for(&clone), &mut items).unwrap();
    let rule = items.iter().find(|i| i.name == "style").unwrap();
    assert!(
        rule.install_hooks().is_empty(),
        "whitespace install must be absent"
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn scalar_item_hooks_resolve_into_the_hook_list() {
    // spec: HOOK-86 HOOK-134
    // The scalar install/uninstall shorthand resolves into the item's hook
    // list, which is the single place every consumer reads hooks from.
    let base = tmp();
    let clone = base.join("sources/local/test/repo");
    write(
        &clone.join("guidelines/style.md"),
        "---\ndescription: style\n---\n# style\n",
    );
    write(
        &clone.join("mind.toml"),
        concat!(
            "[[items]]\n",
            "kind = \"rule\"\n",
            "name = \"style\"\n",
            "path = \"guidelines/style.md\"\n",
            "install = \"echo set-up\"\n",
            "uninstall = \"echo tear-down\"\n",
        ),
    );
    let paths = Paths::new(base.clone(), base.join("claude"));
    let mut items = Vec::new();
    scan_source(&paths, &source_for(&clone), &mut items).unwrap();
    let rule = items.iter().find(|i| i.name == "style").unwrap();
    // One required install and one required uninstall, in fold-in order.
    assert_eq!(rule.hooks.len(), 2);
    let ih = rule.install_hooks();
    assert_eq!(ih.len(), 1);
    assert_eq!(ih[0].run, "echo set-up");
    let uh = rule.uninstall_hooks();
    assert_eq!(uh.len(), 1);
    assert_eq!(uh[0].run, "echo tear-down");
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn array_item_hooks_resolve_in_order_with_scalar_folded_ahead() {
    // spec: HOOK-86
    // A `[[items.hooks]]` array plus a scalar install: the scalar folds in as
    // the first install hook, then the array entries in declaration order.
    let base = tmp();
    let clone = base.join("sources/local/test/repo");
    write(&clone.join("tools/helper/helper"), "#!/bin/sh\n");
    write(
        &clone.join("mind.toml"),
        concat!(
            "[[items]]\n",
            "kind = \"tool\"\n",
            "name = \"helper\"\n",
            "path = \"tools/helper\"\n",
            "install = \"scalar-install\"\n",
            "\n",
            "[[items.hooks]]\n",
            "run = \"array-install\"\n",
            "name = \"Second step\"\n",
            "\n",
            "[[items.hooks]]\n",
            "run = \"array-uninstall\"\n",
            "event = \"uninstall\"\n",
        ),
    );
    let paths = Paths::new(base.clone(), base.join("claude"));
    let mut items = Vec::new();
    scan_source(&paths, &source_for(&clone), &mut items).unwrap();
    let tool = items.iter().find(|i| i.name == "helper").unwrap();
    // Full list: scalar install, then the two array entries.
    assert_eq!(tool.hooks.len(), 3);
    let ih = tool.install_hooks();
    assert_eq!(ih.len(), 2);
    assert_eq!(ih[0].run, "scalar-install");
    assert_eq!(ih[1].run, "array-install");
    assert_eq!(ih[1].name.as_deref(), Some("Second step"));
    let uh = tool.uninstall_hooks();
    assert_eq!(uh.len(), 1);
    assert_eq!(uh[0].run, "array-uninstall");
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn tool_md_scalar_hooks_fold_into_the_list() {
    // spec: HOOK-86
    // For a convention-discovered tool, the TOOL.md install:/uninstall:
    // frontmatter scalars (DSC-21: the only form there) fold into the hook
    // list, one required hook each. The list is the only representation;
    // there are no separate scalar fields on the item any more.
    let base = tmp();
    let clone = base.join("sources/local/test/repo");
    write(
        &clone.join("tools/helper/TOOL.md"),
        "---\ndescription: helper\ninstall: make setup\nuninstall: make cleanup\n---\n# helper\n",
    );
    write(&clone.join("tools/helper/helper"), "#!/bin/sh\n");
    let paths = Paths::new(base.clone(), base.join("claude"));
    let mut items = Vec::new();
    scan_source(&paths, &source_for(&clone), &mut items).unwrap();
    let tool = items.iter().find(|i| i.name == "helper").unwrap();
    // Folded into the list as one required hook each.
    assert_eq!(tool.hooks.len(), 2);
    assert_eq!(tool.install_hooks()[0].run, "make setup");
    assert!(!tool.install_hooks()[0].optional);
    assert_eq!(tool.uninstall_hooks()[0].run, "make cleanup");
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn convention_scan_finds_commands_flat_and_reads_their_description() {
    // spec: CMD-1 CMD-2 CMD-3 DSC-14
    let base = tmp();
    let clone = base.join("sources/local/test/repo");
    write(
        &clone.join("commands/review.md"),
        "---\ndescription: Review the diff\nargument-hint: [pr]\n---\n# review\n",
    );
    // Nested: NOT discovered by convention, which is flat (CMD-2).
    write(
        &clone.join("commands/frontend/component.md"),
        "---\ndescription: nested\n---\n# component\n",
    );
    let paths = Paths::new(base.clone(), base.join("claude"));
    let mut items = Vec::new();
    scan_source(&paths, &source_for(&clone), &mut items).unwrap();

    let cmd = items
        .iter()
        .find(|i| i.kind == ItemKind::Command)
        .expect("the command must be discovered");
    assert_eq!(cmd.name, "review", "the name is the file stem");
    assert_eq!(cmd.description.as_deref(), Some("Review the diff"));
    assert_eq!(cmd.key().as_str(), "command:review");
    assert_eq!(
        items.iter().filter(|i| i.kind == ItemKind::Command).count(),
        1,
        "the convention scan must not descend into commands/ subdirectories"
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn commands_are_declarable_by_items_and_by_discover_globs() {
    // spec: CMD-2 CMD-4
    // The two escapes that reach a nested command the flat convention scan
    // does not: an explicit `[[items]]` entry, and a `[discover].commands`
    // glob. Both also prove `kind = "command"` parses.
    let base = tmp();
    let clone = base.join("sources/local/test/repo");
    write(
        &clone.join("commands/frontend/component.md"),
        "---\ndescription: component\n---\n# component\n",
    );
    write(
        &clone.join("packages/api/commands/deploy.md"),
        "---\ndescription: deploy\n---\n# deploy\n",
    );
    write(
        &clone.join("mind.toml"),
        concat!(
            "[[items]]\n",
            "kind = \"command\"\n",
            "name = \"component\"\n",
            "path = \"commands/frontend/component.md\"\n",
            "link = \"commands/frontend/component.md\"\n",
            "\n",
            "[discover]\n",
            "commands = { include = [\"packages/*/commands/*.md\"] }\n",
        ),
    );
    let paths = Paths::new(base.clone(), base.join("claude"));
    let mut items = Vec::new();
    scan_source(&paths, &source_for(&clone), &mut items).unwrap();

    let declared = items
        .iter()
        .find(|i| i.name == "component")
        .expect("the declared command must be offered");
    assert_eq!(declared.kind, ItemKind::Command);
    assert_eq!(
        declared.link_rel.as_deref(),
        Some("commands/frontend/component.md"),
        "a nested link target is confined to the commands/ kind directory"
    );
    let globbed = items
        .iter()
        .find(|i| i.name == "deploy")
        .expect("the globbed command must be offered");
    assert_eq!(globbed.kind, ItemKind::Command);
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn skill_frontmatter_declares_its_own_lifecycle_hooks() {
    // spec: HOOK-130
    // The scalar lifecycle keys are read from ANY kind's meta file, so a
    // convention-discovered skill declares its own hooks in SKILL.md with no
    // root manifest at all.
    let base = tmp();
    let clone = base.join("sources/local/test/repo");
    write(
        &clone.join("skills/scanner/SKILL.md"),
        "---\ndescription: scanner\ninstall: setup.sh\nupdate: migrate.sh\nuninstall: teardown.sh\n---\n# scanner\n",
    );
    let paths = Paths::new(base.clone(), base.join("claude"));
    let mut items = Vec::new();
    scan_source(&paths, &source_for(&clone), &mut items).unwrap();
    let skill = items.iter().find(|i| i.name == "scanner").unwrap();
    assert_eq!(skill.install_hooks()[0].run, "setup.sh");
    assert_eq!(skill.update_hooks()[0].run, "migrate.sh");
    assert_eq!(skill.uninstall_hooks()[0].run, "teardown.sh");
    assert!(
        !skill.install_hooks()[0].optional,
        "a frontmatter scalar is one required hook"
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn agent_frontmatter_declares_its_own_lifecycle_hooks() {
    // spec: HOOK-130
    // Not only directory-backed kinds: a single-file agent reads the same
    // scalars from its own `.md`.
    let base = tmp();
    let clone = base.join("sources/local/test/repo");
    write(
        &clone.join("agents/dev.md"),
        "---\ndescription: dev\ninstall: setup.sh\n---\n# dev\n",
    );
    let paths = Paths::new(base.clone(), base.join("claude"));
    let mut items = Vec::new();
    scan_source(&paths, &source_for(&clone), &mut items).unwrap();
    let agent = items.iter().find(|i| i.name == "dev").unwrap();
    assert_eq!(agent.install_hooks()[0].run, "setup.sh");
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn item_directory_manifest_declares_hooks_and_beats_frontmatter() {
    // spec: HOOK-131 HOOK-132
    // A skill's own `mind.toml` declares the full `[[hooks]]` form (named,
    // optional, any event), and REPLACES the frontmatter scalars rather than
    // merging with them.
    let base = tmp();
    let clone = base.join("sources/local/test/repo");
    write(
        &clone.join("skills/scanner/SKILL.md"),
        "---\ndescription: scanner\ninstall: frontmatter-install\n---\n# scanner\n",
    );
    write(
        &clone.join("skills/scanner/mind.toml"),
        "[[hooks]]\nrun = \"manifest-install\"\nname = \"Set up\"\noptional = true\n\n[[hooks]]\nrun = \"manifest-update\"\nevent = \"update\"\n",
    );
    let paths = Paths::new(base.clone(), base.join("claude"));
    let mut items = Vec::new();
    scan_source(&paths, &source_for(&clone), &mut items).unwrap();
    let skill = items.iter().find(|i| i.name == "scanner").unwrap();
    assert_eq!(skill.hooks.len(), 2, "the two sites must not merge");
    let ih = skill.install_hooks();
    assert_eq!(ih.len(), 1);
    assert_eq!(ih[0].run, "manifest-install");
    assert!(ih[0].optional, "the manifest form carries `optional`");
    assert_eq!(ih[0].label(), "Set up");
    assert_eq!(skill.update_hooks()[0].run, "manifest-update");
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn root_items_declaration_beats_the_item_directory_manifest() {
    // spec: HOOK-132
    // A `[[items]]` entry that declares any hook is authoritative for that
    // item; one that declares none leaves the item's own sites in effect.
    let base = tmp();
    let clone = base.join("sources/local/test/repo");
    write(
        &clone.join("skills/scanner/SKILL.md"),
        "---\ndescription: scanner\n---\n# scanner\n",
    );
    write(
        &clone.join("skills/scanner/mind.toml"),
        "[[hooks]]\nrun = \"manifest-install\"\n",
    );
    write(
        &clone.join("skills/quiet/SKILL.md"),
        "---\ndescription: quiet\n---\n# quiet\n",
    );
    write(
        &clone.join("skills/quiet/mind.toml"),
        "[[hooks]]\nrun = \"quiet-install\"\n",
    );
    write(
        &clone.join("mind.toml"),
        concat!(
            "[[items]]\n",
            "kind = \"skill\"\n",
            "name = \"scanner\"\n",
            "path = \"skills/scanner\"\n",
            "install = \"root-install\"\n",
            "\n",
            "[[items]]\n",
            "kind = \"skill\"\n",
            "name = \"quiet\"\n",
            "path = \"skills/quiet\"\n",
        ),
    );
    let paths = Paths::new(base.clone(), base.join("claude"));
    let mut items = Vec::new();
    scan_source(&paths, &source_for(&clone), &mut items).unwrap();
    let scanner = items.iter().find(|i| i.name == "scanner").unwrap();
    assert_eq!(scanner.hooks.len(), 1);
    assert_eq!(scanner.install_hooks()[0].run, "root-install");
    let quiet = items.iter().find(|i| i.name == "quiet").unwrap();
    assert_eq!(
        quiet.install_hooks()[0].run,
        "quiet-install",
        "a declaration silent about hooks must not suppress the item's own"
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn source_root_mind_toml_is_not_read_as_an_item_manifest() {
    // spec: HOOK-131
    // An item may point AT the source root (`path = "."`), where the item
    // directory's `mind.toml` IS the source manifest. Reading it as an item
    // manifest would reject the source's own `[[items]]` as an unknown key.
    let base = tmp();
    let clone = base.join("sources/local/test/repo");
    write(
        &clone.join("SKILL.md"),
        "---\ndescription: root skill\n---\n# root\n",
    );
    write(
        &clone.join("mind.toml"),
        concat!(
            "[[items]]\n",
            "kind = \"skill\"\n",
            "name = \"root-skill\"\n",
            "path = \".\"\n",
        ),
    );
    let paths = Paths::new(base.clone(), base.join("claude"));
    let mut items = Vec::new();
    scan_source(&paths, &source_for(&clone), &mut items).expect("the scan must succeed");
    let skill = items.iter().find(|i| i.name == "root-skill").unwrap();
    assert!(
        skill.hooks.is_empty(),
        "the source manifest must not contribute item hooks"
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn item_directory_manifest_schema_error_drops_only_that_item() {
    // spec: HOOK-131 DSC-98
    // A malformed item manifest must not degrade to "this item declares no
    // hooks": it exists only to declare code that will run on the host. So
    // the item is dropped -- an item nobody is offered can run no hook --
    // while the rest of the source still scans. Both failure modes of the
    // item's own manifest behave alike: an unknown hook event and a key
    // outside `[[hooks]]`.
    let base = tmp();
    let clone = base.join("sources/local/test/repo");
    write(
        &clone.join("skills/scanner/SKILL.md"),
        "---\ndescription: scanner\ninstall: frontmatter-install\n---\n# scanner\n",
    );
    write(
        &clone.join("skills/scanner/mind.toml"),
        "[[hooks]]\nrun = \"setup.sh\"\nevent = \"whenever\"\n",
    );
    write(
        &clone.join("skills/pasted/SKILL.md"),
        "---\ndescription: pasted\n---\n# pasted\n",
    );
    write(
        &clone.join("skills/pasted/mind.toml"),
        "[source]\ndescription = \"a source manifest copied into an item dir\"\n",
    );
    write(
        &clone.join("skills/healthy/SKILL.md"),
        "---\ndescription: healthy\n---\n# healthy\n",
    );
    let paths = Paths::new(base.clone(), base.join("claude"));
    let mut items = Vec::new();
    scan_source(&paths, &source_for(&clone), &mut items)
        .expect("one unreadable item manifest must not fail the scan");
    let names: Vec<&str> = items.iter().map(|i| i.name.as_str()).collect();
    assert_eq!(
        names,
        vec!["healthy"],
        "both items with an unreadable manifest must be dropped, and only those: {names:?}"
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn a_declared_item_with_an_unreadable_manifest_is_dropped_too() {
    // spec: DSC-98
    // The drop is not a convention-scan special case: an item declared in
    // an authoritative `[[items]]` entry that says nothing about hooks
    // still reads its own directory manifest, so it is dropped on the same
    // terms and the rest of the declared inventory survives.
    let base = tmp();
    let clone = base.join("sources/local/test/repo");
    write(
        &clone.join("skills/scanner/SKILL.md"),
        "---\ndescription: scanner\n---\n# scanner\n",
    );
    write(
        &clone.join("skills/scanner/mind.toml"),
        "[discover]\nskills = { include = [\"*/SKILL.md\"] }\n",
    );
    write(
        &clone.join("skills/other/SKILL.md"),
        "---\ndescription: other\n---\n# other\n",
    );
    write(
        &clone.join("mind.toml"),
        concat!(
            "[[items]]\n",
            "kind = \"skill\"\n",
            "name = \"scanner\"\n",
            "path = \"skills/scanner\"\n",
            "\n",
            "[[items]]\n",
            "kind = \"skill\"\n",
            "name = \"other\"\n",
            "path = \"skills/other\"\n",
        ),
    );
    let paths = Paths::new(base.clone(), base.join("claude"));
    let mut items = Vec::new();
    scan_source(&paths, &source_for(&clone), &mut items)
        .expect("the declared inventory must still scan");
    let names: Vec<&str> = items.iter().map(|i| i.name.as_str()).collect();
    assert_eq!(names, vec!["other"], "got: {names:?}");
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn tool_directory_manifest_declares_hooks_and_beats_frontmatter() {
    // spec: HOOK-131 HOOK-132
    // HOOK-131 names a skill OR a tool. A tool needs no anchor file, so its
    // directory manifest is the one place a convention-discovered tool with
    // no TOOL.md can declare a hook at all -- and when it has both, the
    // manifest REPLACES the frontmatter scalars rather than merging.
    let base = tmp();
    let clone = base.join("sources/local/test/repo");
    write(
        &clone.join("tools/helper/TOOL.md"),
        "---\ndescription: helper\ninstall: frontmatter-install\nuninstall: frontmatter-uninstall\n---\n# helper\n",
    );
    write(&clone.join("tools/helper/helper"), "#!/bin/sh\n");
    write(
        &clone.join("tools/helper/mind.toml"),
        "[[hooks]]\nrun = \"manifest-build\"\nname = \"Build it\"\noptional = true\n",
    );
    let paths = Paths::new(base.clone(), base.join("claude"));
    let mut items = Vec::new();
    scan_source(&paths, &source_for(&clone), &mut items).unwrap();
    let tool = items.iter().find(|i| i.name == "helper").unwrap();
    assert_eq!(tool.kind, ItemKind::Tool);
    assert_eq!(
        tool.hooks.len(),
        1,
        "the manifest replaces the TOOL.md scalars: {:?}",
        tool.hooks
    );
    assert_eq!(tool.install_hooks()[0].run, "manifest-build");
    assert!(tool.install_hooks()[0].optional);
    assert_eq!(tool.install_hooks()[0].label(), "Build it");
    assert!(
        tool.uninstall_hooks().is_empty(),
        "the frontmatter uninstall: must not survive the replacement"
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn a_declared_tool_falls_through_to_its_tool_md_scalars() {
    // spec: HOOK-130 HOOK-132
    // A `[[items]]` entry silent about hooks does NOT suppress the item's
    // own sites, so a declared tool's TOOL.md `install:`/`uninstall:` are
    // real hooks that will be offered for execution. Before HOOK-130 they
    // populated display-only fields on such an item and never ran, so this
    // is the pin on that change of effect.
    let base = tmp();
    let clone = base.join("sources/local/test/repo");
    write(
        &clone.join("tools/helper/TOOL.md"),
        "---\ndescription: helper\ninstall: make setup\nuninstall: make cleanup\n---\n# helper\n",
    );
    write(&clone.join("tools/helper/helper"), "#!/bin/sh\n");
    write(
        &clone.join("mind.toml"),
        concat!(
            "[[items]]\n",
            "kind = \"tool\"\n",
            "name = \"helper\"\n",
            "path = \"tools/helper\"\n",
        ),
    );
    let paths = Paths::new(base.clone(), base.join("claude"));
    let mut items = Vec::new();
    scan_source(&paths, &source_for(&clone), &mut items).unwrap();
    let tool = items.iter().find(|i| i.name == "helper").unwrap();
    assert_eq!(tool.install_hooks()[0].run, "make setup");
    assert_eq!(tool.uninstall_hooks()[0].run, "make cleanup");
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn update_hooks_replace_install_hooks_only_on_a_reinstall() {
    // spec: HOOK-125
    let base = tmp();
    let clone = base.join("sources/local/test/repo");
    write(
        &clone.join("skills/scanner/SKILL.md"),
        "---\ndescription: scanner\ninstall: setup.sh\nupdate: migrate.sh\n---\n# scanner\n",
    );
    write(
        &clone.join("skills/plain/SKILL.md"),
        "---\ndescription: plain\ninstall: setup.sh\n---\n# plain\n",
    );
    let paths = Paths::new(base.clone(), base.join("claude"));
    let mut items = Vec::new();
    scan_source(&paths, &source_for(&clone), &mut items).unwrap();

    let scanner = items.iter().find(|i| i.name == "scanner").unwrap();
    assert_eq!(scanner.install_time_hooks(false)[0].run, "setup.sh");
    assert_eq!(
        scanner.install_time_hooks(true)[0].run,
        "migrate.sh",
        "a re-install runs the update hook in place of the install hook"
    );

    let plain = items.iter().find(|i| i.name == "plain").unwrap();
    assert_eq!(
        plain.install_time_hooks(true)[0].run,
        "setup.sh",
        "an item with no update hook re-runs its install hook, unchanged"
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn item_array_hooks_unknown_event_is_a_scan_error() {
    // spec: HOOK-86
    // An unknown event in a `[[items.hooks]]` entry surfaces as a mind.toml
    // schema error from the scan (via from_decl).
    let base = tmp();
    let clone = base.join("sources/local/test/repo");
    write(&clone.join("tools/helper/helper"), "#!/bin/sh\n");
    write(
        &clone.join("mind.toml"),
        concat!(
            "[[items]]\n",
            "kind = \"tool\"\n",
            "name = \"helper\"\n",
            "path = \"tools/helper\"\n",
            "\n",
            "[[items.hooks]]\n",
            "run = \"do-it\"\n",
            "event = \"build\"\n",
        ),
    );
    let paths = Paths::new(base.clone(), base.join("claude"));
    let mut items = Vec::new();
    let err = scan_source(&paths, &source_for(&clone), &mut items).unwrap_err();
    assert!(
        matches!(err, MindError::MindToml { .. }),
        "unknown item hook event must be a schema error: {err}"
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn requires_populated_on_authoritative_mind_toml_item() {
    // spec: DEP-4
    // An authoritative `[[items]]` declaration routes through `from_decl` ->
    // `build_item`, the same constructor as convention discovery. So an item
    // declared in mind.toml whose META FILE frontmatter carries `requires:`
    // must still have that field populated (it is read from the meta file, not
    // from the `[[items]]` table). Pins the otherwise-untested mind.toml route.
    let base = tmp();
    let clone = base.join("sources/local/test/repo");
    write(
        &clone.join("guidelines/style.md"),
        "---\ndescription: style\nrequires: agent:linter\n---\n# style\n",
    );
    write(
        &clone.join("agents/linter.md"),
        "---\ndescription: linter\n---\n# linter\n",
    );
    write(
        &clone.join("mind.toml"),
        concat!(
            "[[items]]\n",
            "kind = \"rule\"\n",
            "name = \"style\"\n",
            "path = \"guidelines/style.md\"\n",
            "[[items]]\n",
            "kind = \"agent\"\n",
            "name = \"linter\"\n",
            "path = \"agents/linter.md\"\n",
        ),
    );
    let paths = Paths::new(base.clone(), base.join("claude"));
    let mut items = Vec::new();
    scan_source(&paths, &source_for(&clone), &mut items).unwrap();
    let rule = items.iter().find(|i| i.name == "style").unwrap();
    assert_eq!(
        rule.requires,
        vec!["agent:linter".to_string()],
        "requires from the meta-file frontmatter must populate on the authoritative mind.toml path"
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn requires_splits_on_arbitrary_whitespace() {
    // spec: DEP-4
    // The `requires:` scalar is split on whitespace, not a YAML sequence:
    // multiple internal spaces and leading/trailing whitespace collapse to a
    // clean list of entries (DEP-4: "a single string split on whitespace").
    let base = tmp();
    let clone = base.join("sources/local/test/repo");
    write(
        &clone.join("skills/review/SKILL.md"),
        "---\ndescription: review\nrequires:   agent:a    rule:b  \n---\n# review\n",
    );
    let paths = Paths::new(base.clone(), base.join("claude"));
    let mut items = Vec::new();
    scan_source(&paths, &source_for(&clone), &mut items).unwrap();
    let skill = items.iter().find(|i| i.name == "review").unwrap();
    assert_eq!(
        skill.requires,
        vec!["agent:a".to_string(), "rule:b".to_string()],
        "extra/leading/trailing whitespace must split into exactly two entries"
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn empty_requires_scalar_yields_no_entries() {
    // spec: DEP-4
    // An empty (or whitespace-only) `requires:` value yields an empty entry
    // list and no error: `"".split_whitespace()` produces zero items. Pins
    // that an author writing `requires:` with no value is a benign no-op, not
    // a spurious edge or a bad-reference at scan time.
    let base = tmp();
    let clone = base.join("sources/local/test/repo");
    write(
        &clone.join("skills/review/SKILL.md"),
        "---\ndescription: review\nrequires:    \n---\n# review\n",
    );
    let paths = Paths::new(base.clone(), base.join("claude"));
    let mut items = Vec::new();
    scan_source(&paths, &source_for(&clone), &mut items).unwrap();
    let skill = items.iter().find(|i| i.name == "review").unwrap();
    assert!(
        skill.requires.is_empty(),
        "a whitespace-only requires value must yield no entries: {:?}",
        skill.requires
    );
    let _ = std::fs::remove_dir_all(&base);
}
