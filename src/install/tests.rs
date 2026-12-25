#![cfg(test)]

use super::*;
use crate::hash::hash_path_ignoring;
use crate::ignore::IgnoreSet;
use crate::kind::ItemKind;
use crate::paths::Lobe;
use std::sync::atomic::{AtomicU32, Ordering};

static N: AtomicU32 = AtomicU32::new(0);

// NS-28 backstop: an effective name that is not a plain path component never
// reaches a store path, `.` included (it would name the kind directory).
// spec: NS-28
#[test]
fn ensure_safe_name_refuses_non_components() {
    for bad in ["", ".", "..", "/abs", "a/../b", "nul\0"] {
        assert!(ensure_safe_name(bad).is_err(), "{bad:?} must be refused");
    }
    for good in ["review", "jk:review", "frontend:build"] {
        assert!(ensure_safe_name(good).is_ok(), "{good:?} must be allowed");
    }
}

// ---- STO-56: reachability gate -------------------------------------------

/// `Lobe::reachable()` returns true when the parent dir exists, false when it
/// does not. This is the primitive the install-time filter and relink use.
///
/// `link_into_new_lobes` (backfill on explicit lobe-add) intentionally does
/// NOT apply the reachability gate: it is an explicit user action, and
/// `ensure_link` creates intermediate dirs. The gate applies at install-time
/// (`planned_links`) and at `relink` (introspect --fix must not recreate links
/// in vanished projects).
#[test]
fn lobe_reachable_gate_covers_planned_links_and_relink() {
    // spec: STO-56
    let n = N.fetch_add(1, Ordering::SeqCst);
    let base = std::env::temp_dir().join(format!("mind-reach-gate-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();

    let existing_parent = base.join("existing-project");
    std::fs::create_dir_all(&existing_parent).unwrap();
    let reachable_lobe = Lobe {
        path: existing_parent.join(".windsurf"),
        kinds: Some(vec![ItemKind::Skill]),
    };
    assert!(
        reachable_lobe.reachable(),
        "lobe is reachable when parent exists"
    );

    let gone_parent = base.join("vanished-project");
    // Deliberately do NOT create gone_parent.
    let unreachable_lobe = Lobe {
        path: gone_parent.join(".windsurf"),
        kinds: Some(vec![ItemKind::Skill]),
    };
    assert!(
        !unreachable_lobe.reachable(),
        "lobe is unreachable when parent is missing (STO-56)"
    );

    let _ = std::fs::remove_dir_all(&base);
}

/// `relink` must skip a link that belongs to a configured but unreachable lobe
/// (its parent directory has been deleted). The link stays unrepaired and no
/// error is returned. The reachable lobe's link IS repaired.
#[cfg(unix)]
#[test]
fn relink_skips_link_in_unreachable_lobe() {
    // spec: STO-56
    let n = N.fetch_add(1, Ordering::SeqCst);
    let base = std::env::temp_dir().join(format!("mind-reach-relink-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();

    let mind_home = base.join("mind");
    let claude_home = base.join("claude");
    std::fs::create_dir_all(&mind_home).unwrap();
    std::fs::create_dir_all(&claude_home).unwrap();

    // Write a store directory for the item.
    let store_rel = "store/skill/myskill";
    let store_path = mind_home.join(store_rel);
    std::fs::create_dir_all(&store_path).unwrap();
    std::fs::write(store_path.join("SKILL.md"), b"# My Skill\n").unwrap();

    // A project lobe whose parent does NOT exist (vanished project).
    let vanished_project = base.join("vanished");
    let project_lobe = vanished_project.join(".windsurf");
    let project_link = project_lobe.join("skills").join("myskill");

    // Write a config that includes the project lobe (unreachable: its parent
    // vanished_project does not exist).
    let cfg = format!(
        "lobes = [\"{claude}\", \"{project}\"]\n",
        claude = claude_home.display(),
        project = project_lobe.display(),
    );
    std::fs::write(mind_home.join("config.toml"), cfg.as_bytes()).unwrap();

    let paths = crate::paths::Paths::new(mind_home.clone(), claude_home.clone());

    // The installed item has recorded links under both lobes; neither link
    // currently exists (they were broken). relink should repair the one under
    // claude_home (reachable) but skip the one under the project lobe (gone).
    let claude_link = claude_home.join("skills").join("myskill");

    let item = InstalledItem {
        kind: ItemKind::Skill,
        name: "myskill".to_string(),
        bare_name: "myskill".to_string(),
        source: "local/test".to_string(),
        plugin: None,
        commit: "abc".to_string(),
        hash: "deadbeef".to_string(),
        store: store_rel.to_string(),
        links: vec![
            claude_link.to_string_lossy().into_owned(),
            project_link.to_string_lossy().into_owned(),
        ],
        description: None,
        install_hooks: Vec::new(),
        dropped_requires: Vec::new(),
        profiles: Vec::new(),
        explicit: false,
        version: None,
        lobe: None,
    };

    let (fixed, _) = relink(&paths, &item).unwrap();
    // Only the claude_home link should have been repaired; the project link is
    // skipped because the project lobe is unreachable (STO-56).
    assert_eq!(
        fixed, 1,
        "relink must repair exactly 1 link (claude_home); project lobe must be skipped (STO-56)"
    );
    assert!(
        claude_link.exists() || std::fs::symlink_metadata(&claude_link).is_ok(),
        "claude_home link must have been created by relink"
    );
    assert!(
        !project_link.exists(),
        "project lobe link must not be created for an unreachable lobe (STO-56)"
    );

    let _ = std::fs::remove_dir_all(&base);
}

/// A recorded link outside every trusted lobe is not recreated: a doctored
/// manifest must not have `introspect --fix` plant a link at an arbitrary path.
#[cfg(unix)]
#[test]
fn relink_skips_a_link_outside_every_known_lobe() {
    // spec: CLI-91
    let n = N.fetch_add(1, Ordering::SeqCst);
    let base = std::env::temp_dir().join(format!("mind-relink-out-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let mind_home = base.join("mind");
    let claude_home = base.join("claude");
    let store_rel = "store/skill/myskill";
    std::fs::create_dir_all(mind_home.join(store_rel)).unwrap();
    std::fs::create_dir_all(&claude_home).unwrap();
    let paths = crate::paths::Paths::new(mind_home.clone(), claude_home.clone());

    let inside = claude_home.join("skills").join("myskill");
    let outside = base.join("elsewhere").join("planted");
    let item = InstalledItem {
        kind: ItemKind::Skill,
        name: "myskill".to_string(),
        bare_name: "myskill".to_string(),
        source: "local/test".to_string(),
        plugin: None,
        commit: "abc".to_string(),
        hash: "deadbeef".to_string(),
        store: store_rel.to_string(),
        links: vec![
            inside.to_string_lossy().into_owned(),
            outside.to_string_lossy().into_owned(),
        ],
        description: None,
        install_hooks: Vec::new(),
        dropped_requires: Vec::new(),
        profiles: Vec::new(),
        explicit: false,
        version: None,
        lobe: None,
    };

    assert_eq!(relink(&paths, &item).unwrap().0, 1);
    assert!(std::fs::symlink_metadata(&inside).is_ok());
    assert!(std::fs::symlink_metadata(&outside).is_err());
    assert!(!base.join("elsewhere").exists(), "no parent created either");
    let _ = std::fs::remove_dir_all(&base);
}

fn tool_item(build: &str, path: std::path::PathBuf) -> CatalogItem {
    CatalogItem {
        kind: ItemKind::Tool,
        name: "t".to_string(),
        source: "local/test/repo".to_string(),
        plugin: None,
        prefix: None,
        path,
        description: None,
        when_to_use: None,
        link_rel: None,
        bin: None,
        build: Some(build.to_string()),
        requires: Vec::new(),
        expand: Vec::new(),
        hooks: Vec::new(),
        ignore: None,
    }
}

#[test]
fn build_hook_is_skipped_without_a_tty() {
    // spec: HOOK-72
    // The test harness has no TTY, so the build hook must be skipped (the item
    // installs unbuilt): the command must not run, and the call still succeeds.
    let n = N.fetch_add(1, Ordering::SeqCst);
    let staging = std::env::temp_dir().join(format!("mind-build-skip-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).unwrap();
    let marker = staging.join("built");
    let item = tool_item(
        &format!("touch {}", marker.display()),
        std::path::PathBuf::from("/src/tools/t"),
    );

    run_build_hook(
        &item,
        item.build.as_deref().unwrap(),
        &staging,
        "abc123",
        false,
        &crate::hook::HookEnv::default(),
    )
    .unwrap();
    assert!(
        !marker.exists(),
        "a non-TTY context must skip the build hook (HOOK-72)"
    );
    let _ = std::fs::remove_dir_all(&staging);
}

// ---- DEP-6: `requires` validation in expand_references -----------------

/// Build a minimal skill CatalogItem pointing at the given staging dir.
fn skill_item_at(name: &str, path: std::path::PathBuf, requires: Vec<String>) -> CatalogItem {
    CatalogItem {
        kind: ItemKind::Skill,
        name: name.to_string(),
        source: "local/test/repo".to_string(),
        plugin: None,
        prefix: None,
        path,
        description: None,
        when_to_use: None,
        link_rel: None,
        bin: None,
        build: None,
        requires,
        expand: Vec::new(),
        hooks: Vec::new(),
        ignore: None,
    }
}

fn agent_item_at(name: &str, path: std::path::PathBuf) -> CatalogItem {
    CatalogItem {
        kind: ItemKind::Agent,
        name: name.to_string(),
        source: "local/test/repo".to_string(),
        plugin: None,
        prefix: None,
        path,
        description: None,
        when_to_use: None,
        link_rel: None,
        bin: None,
        build: None,
        requires: Vec::new(),
        expand: Vec::new(),
        hooks: Vec::new(),
        ignore: None,
    }
}

#[test]
fn requires_valid_entry_passes_validation() {
    // spec: DEP-6
    // A `requires: agent:test` entry that resolves to an existing sibling
    // must pass validation and allow expand_references to proceed.
    let n = N.fetch_add(1, Ordering::SeqCst);
    let staging = std::env::temp_dir().join(format!("mind-req-ok-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).unwrap();
    // A text file without any {{ so expand_references reaches the requires check
    // but skips file expansion.
    std::fs::write(staging.join("SKILL.md"), "# hello\n").unwrap();

    let item = skill_item_at(
        "review",
        std::path::PathBuf::from("/src/skills/review"),
        vec!["agent:test".to_string()],
    );
    let test_agent = agent_item_at("test", std::path::PathBuf::from("/src/agents/test.md"));
    let siblings = vec![item.clone(), test_agent];

    let result = expand_references(&staging, &item, &siblings, std::path::Path::new("/store"));
    assert!(
        result.is_ok(),
        "valid requires entry must not error: {result:?}"
    );
    let _ = std::fs::remove_dir_all(&staging);
}

#[test]
fn requires_typo_entry_is_bad_reference() {
    // spec: DEP-6
    // A `requires` entry naming a non-existent sibling is a BadReference.
    let n = N.fetch_add(1, Ordering::SeqCst);
    let staging = std::env::temp_dir().join(format!("mind-req-typo-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).unwrap();
    std::fs::write(staging.join("SKILL.md"), "# hello\n").unwrap();

    let item = skill_item_at(
        "review",
        std::path::PathBuf::from("/src/skills/review"),
        vec!["agent:nonexistent".to_string()],
    );
    let siblings = vec![item.clone()]; // no "nonexistent" sibling

    let err =
        expand_references(&staging, &item, &siblings, std::path::Path::new("/store")).unwrap_err();
    assert!(
        matches!(err, crate::error::MindError::BadReference { ref referent, .. }
                if referent.contains("agent:nonexistent")),
        "typo requires entry must be BadReference: {err}"
    );
    let _ = std::fs::remove_dir_all(&staging);
}

#[test]
fn requires_source_qualified_entry_is_bad_reference() {
    // spec: DEP-6
    // A source-qualified `owner/repo#name` entry in `requires` is rejected as
    // a BadReference because `requires` is intra-source only (DEP-5).
    let n = N.fetch_add(1, Ordering::SeqCst);
    let staging = std::env::temp_dir().join(format!("mind-req-cross-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).unwrap();
    std::fs::write(staging.join("SKILL.md"), "# hello\n").unwrap();

    let item = skill_item_at(
        "review",
        std::path::PathBuf::from("/src/skills/review"),
        vec!["owner/repo#agent:test".to_string()],
    );
    let test_agent = agent_item_at("test", std::path::PathBuf::from("/src/agents/test.md"));
    let siblings = vec![item.clone(), test_agent];

    let err =
        expand_references(&staging, &item, &siblings, std::path::Path::new("/store")).unwrap_err();
    assert!(
        matches!(err, crate::error::MindError::BadReference { .. }),
        "source-qualified requires entry must be BadReference: {err}"
    );
    let _ = std::fs::remove_dir_all(&staging);
}

#[test]
fn requires_ambiguous_bare_name_is_bad_reference() {
    // spec: DEP-6
    // A bare `name` that matches siblings of two different kinds and no kind
    // qualifier is supplied is ambiguous and must be a BadReference.
    let n = N.fetch_add(1, Ordering::SeqCst);
    let staging = std::env::temp_dir().join(format!("mind-req-ambig-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).unwrap();
    std::fs::write(staging.join("SKILL.md"), "# hello\n").unwrap();

    let item = skill_item_at(
        "review",
        std::path::PathBuf::from("/src/skills/review"),
        vec!["shared".to_string()], // bare name matches agent:shared AND rule:shared
    );
    let agent = CatalogItem {
        kind: ItemKind::Agent,
        name: "shared".to_string(),
        source: "local/test/repo".to_string(),
        plugin: None,
        prefix: None,
        path: std::path::PathBuf::from("/src/agents/shared.md"),
        description: None,
        when_to_use: None,
        link_rel: None,
        bin: None,
        build: None,
        requires: Vec::new(),
        expand: Vec::new(),
        hooks: Vec::new(),
        ignore: None,
    };
    let rule = CatalogItem {
        kind: ItemKind::Rule,
        name: "shared".to_string(),
        source: "local/test/repo".to_string(),
        plugin: None,
        prefix: None,
        path: std::path::PathBuf::from("/src/rules/shared.md"),
        description: None,
        when_to_use: None,
        link_rel: None,
        bin: None,
        build: None,
        requires: Vec::new(),
        expand: Vec::new(),
        hooks: Vec::new(),
        ignore: None,
    };
    let siblings = vec![item.clone(), agent, rule];

    let err =
        expand_references(&staging, &item, &siblings, std::path::Path::new("/store")).unwrap_err();
    assert!(
        matches!(err, crate::error::MindError::BadReference { ref referent, .. }
                if referent.contains("shared")),
        "ambiguous bare-name requires entry must be BadReference: {err}"
    );
    let _ = std::fs::remove_dir_all(&staging);
}

#[test]
fn requires_kind_qualified_among_two_same_name_siblings_is_accepted() {
    // spec: DEP-5 DEP-6
    // The other side of the ambiguity boundary: when two siblings share a
    // bare name across kinds, a `kind:name` qualifier resolves to exactly one
    // and MUST pass validation (it is not falsely flagged ambiguous). This
    // pins that the `matches.len() > 1 && r.kind.is_none()` guard does NOT
    // fire once the kind narrows the candidate set to one.
    let n = N.fetch_add(1, Ordering::SeqCst);
    let staging = std::env::temp_dir().join(format!("mind-req-kindok-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).unwrap();
    std::fs::write(staging.join("SKILL.md"), "# hello\n").unwrap();

    // `agent:shared` uniquely picks the agent, even though a rule:shared also
    // exists; the bare name alone would be ambiguous.
    let item = skill_item_at(
        "review",
        std::path::PathBuf::from("/src/skills/review"),
        vec!["agent:shared".to_string()],
    );
    let agent = CatalogItem {
        kind: ItemKind::Agent,
        name: "shared".to_string(),
        source: "local/test/repo".to_string(),
        plugin: None,
        prefix: None,
        path: std::path::PathBuf::from("/src/agents/shared.md"),
        description: None,
        when_to_use: None,
        link_rel: None,
        bin: None,
        build: None,
        requires: Vec::new(),
        expand: Vec::new(),
        hooks: Vec::new(),
        ignore: None,
    };
    let rule = CatalogItem {
        kind: ItemKind::Rule,
        name: "shared".to_string(),
        source: "local/test/repo".to_string(),
        plugin: None,
        prefix: None,
        path: std::path::PathBuf::from("/src/rules/shared.md"),
        description: None,
        when_to_use: None,
        link_rel: None,
        bin: None,
        build: None,
        requires: Vec::new(),
        expand: Vec::new(),
        hooks: Vec::new(),
        ignore: None,
    };
    let siblings = vec![item.clone(), agent, rule];

    let result = expand_references(&staging, &item, &siblings, std::path::Path::new("/store"));
    assert!(
        result.is_ok(),
        "a kind-qualified ref that uniquely matches one of two same-name \
             siblings must pass validation, not be flagged ambiguous: {result:?}"
    );
    let _ = std::fs::remove_dir_all(&staging);
}

#[test]
fn requires_self_reference_resolves_and_is_accepted() {
    // spec: DEP-6
    // An item whose `requires` names its own bare name resolves to itself (it
    // is a sibling of itself in the passed list) and must NOT error: the
    // validation only rejects zero matches or an ambiguous bare name, and a
    // self-reference is a single, unambiguous match. (The pure resolver in
    // deps.rs separately drops the trivial self-edge.)
    let n = N.fetch_add(1, Ordering::SeqCst);
    let staging = std::env::temp_dir().join(format!("mind-req-self-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).unwrap();
    std::fs::write(staging.join("SKILL.md"), "# hello\n").unwrap();

    let item = skill_item_at(
        "solo",
        std::path::PathBuf::from("/src/skills/solo"),
        vec!["skill:solo".to_string()],
    );
    let siblings = vec![item.clone()];

    let result = expand_references(&staging, &item, &siblings, std::path::Path::new("/store"));
    assert!(
        result.is_ok(),
        "a self-requires must resolve to the item itself and not error: {result:?}"
    );
    let _ = std::fs::remove_dir_all(&staging);
}

/// NS-42 through `expand_references`: under a prefix an agent-only referent
/// expands bare, while a name held by an agent AND another kind (the
/// cross-kind shadow rule) and a plain non-agent both keep the prefix.
// spec: NS-42
#[test]
fn expand_references_applies_the_ns42_shadow_rule_under_a_prefix() {
    let n = N.fetch_add(1, Ordering::SeqCst);
    let staging = std::env::temp_dir().join(format!("mind-expand-ns42-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).unwrap();
    std::fs::write(
        staging.join("SKILL.md"),
        "{{ns:solo}} {{ns:twin}} {{ns:plain}}\n",
    )
    .unwrap();

    let mut me = skill_item_at("me", std::path::PathBuf::from("/src/skills/me"), Vec::new());
    me.prefix = Some("pre".to_string());
    let mut siblings = vec![
        me.clone(),
        agent_item_at("solo", std::path::PathBuf::from("/src/agents/solo.md")),
        agent_item_at("twin", std::path::PathBuf::from("/src/agents/twin.md")),
        skill_item_at(
            "twin",
            std::path::PathBuf::from("/src/skills/twin"),
            Vec::new(),
        ),
        skill_item_at(
            "plain",
            std::path::PathBuf::from("/src/skills/plain"),
            Vec::new(),
        ),
    ];
    for item in &mut siblings {
        item.prefix = me.prefix.clone();
    }
    expand_references(&staging, &me, &siblings, std::path::Path::new("/store")).unwrap();

    let md = std::fs::read_to_string(staging.join("SKILL.md")).unwrap();
    assert_eq!(md, "solo pre:twin pre:plain\n");
    let _ = std::fs::remove_dir_all(&staging);
}

// ---- NS-57 / TOOL-20: `expand:` opt-in token expansion -----------------

/// A skill item at `path` (a fake source path) that opts `expand` files into
/// token expansion.
fn skill_item_expand(name: &str, path: std::path::PathBuf, expand: Vec<String>) -> CatalogItem {
    let mut item = skill_item_at(name, path, Vec::new());
    item.expand = expand;
    item
}

#[test]
fn expand_listed_non_markdown_file_expands_with_absolute_path() {
    // spec: NS-57 TOOL-20
    // A file named in `expand:` is expanded like markdown even though it is
    // not markdown, and its path tokens render as an ABSOLUTE store path,
    // while a markdown sibling keeps the TOOL-16 `~` form. Uses a store root
    // under home so the two renderings are distinguishable.
    let home = dirs::home_dir().expect("home dir for the tilde-vs-absolute check");
    let store_root = home.join("mind-expand-store");
    let n = N.fetch_add(1, Ordering::SeqCst);
    let staging = std::env::temp_dir().join(format!("mind-expand-abs-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(staging.join("resources")).unwrap();
    std::fs::write(staging.join("SKILL.md"), "see {{self}}/x\n").unwrap();
    std::fs::write(staging.join("resources/pr.py"), "p = \"{{self}}/x\"\n").unwrap();

    let item = skill_item_expand(
        "review",
        std::path::PathBuf::from("/src/skills/review"),
        vec!["resources/pr.py".to_string()],
    );
    let siblings = vec![item.clone()];
    expand_references(&staging, &item, &siblings, &store_root).unwrap();

    let md = std::fs::read_to_string(staging.join("SKILL.md")).unwrap();
    let py = std::fs::read_to_string(staging.join("resources/pr.py")).unwrap();
    assert!(
        md.contains("~/mind-expand-store/skill/review/x"),
        "a markdown file keeps the ~ form (TOOL-16): {md:?}"
    );
    let abs = store_root.join("skill/review/x");
    assert!(
        py.contains(&abs.to_string_lossy().into_owned()),
        "an expand-listed file renders the absolute store path (TOOL-20): {py:?}"
    );
    assert!(
        !py.contains("~/mind-expand-store"),
        "an expand-listed file must not carry the ~ form: {py:?}"
    );
    let _ = std::fs::remove_dir_all(&staging);
}

#[cfg(unix)]
#[test]
fn a_read_only_file_expands_and_keeps_its_mode() {
    // spec: LIFE-75
    use std::os::unix::fs::PermissionsExt;
    let n = N.fetch_add(1, Ordering::SeqCst);
    let staging = std::env::temp_dir().join(format!("mind-expand-ro-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&staging).unwrap();
    let md = staging.join("SKILL.md");
    std::fs::write(&md, "see {{self}}/x\n").unwrap();
    std::fs::set_permissions(&md, std::fs::Permissions::from_mode(0o444)).unwrap();

    let item = skill_item_expand("review", "/src/skills/review".into(), Vec::new());
    expand_references(
        &staging,
        &item,
        std::slice::from_ref(&item),
        std::path::Path::new("/store"),
    )
    .unwrap();

    assert_eq!(
        std::fs::read_to_string(&md).unwrap(),
        "see /store/skill/review/x\n"
    );
    let mode = std::fs::metadata(&md).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o444);
    std::fs::remove_dir_all(&staging).unwrap();
}

#[test]
fn unlisted_non_markdown_file_is_left_literal() {
    // spec: NS-57 NS-53
    // Without an `expand:` entry, a token in a non-markdown file is left
    // exactly as written (the NS-53 default).
    let n = N.fetch_add(1, Ordering::SeqCst);
    let staging =
        std::env::temp_dir().join(format!("mind-expand-literal-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(staging.join("resources")).unwrap();
    std::fs::write(staging.join("SKILL.md"), "# hi\n").unwrap();
    std::fs::write(staging.join("resources/other.py"), "p = \"{{self}}/x\"\n").unwrap();

    let item = skill_item_expand(
        "review",
        std::path::PathBuf::from("/src/skills/review"),
        Vec::new(),
    );
    let siblings = vec![item.clone()];
    expand_references(&staging, &item, &siblings, std::path::Path::new("/store")).unwrap();

    let py = std::fs::read_to_string(staging.join("resources/other.py")).unwrap();
    assert_eq!(
        py, "p = \"{{self}}/x\"\n",
        "an unlisted non-markdown file must be left literal (NS-53)"
    );
    let _ = std::fs::remove_dir_all(&staging);
}

#[test]
fn expand_entry_naming_a_missing_file_is_bad_reference() {
    // spec: NS-57
    // An `expand:` entry that names no shipped file aborts the staged install
    // as a BadReference, so a typo is caught loudly.
    let n = N.fetch_add(1, Ordering::SeqCst);
    let staging = std::env::temp_dir().join(format!("mind-expand-miss-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).unwrap();
    std::fs::write(staging.join("SKILL.md"), "# hi\n").unwrap();

    let item = skill_item_expand(
        "review",
        std::path::PathBuf::from("/src/skills/review"),
        vec!["resources/nope.py".to_string()],
    );
    let siblings = vec![item.clone()];
    let err =
        expand_references(&staging, &item, &siblings, std::path::Path::new("/store")).unwrap_err();
    assert!(
        matches!(err, crate::error::MindError::BadReference { .. }),
        "a missing expand target must be BadReference: {err}"
    );
    let _ = std::fs::remove_dir_all(&staging);
}

#[test]
fn expand_entry_escaping_the_item_is_bad_reference() {
    // spec: NS-57
    // A `..`-bearing (or absolute) `expand:` entry is refused before any file
    // is touched.
    let n = N.fetch_add(1, Ordering::SeqCst);
    let staging = std::env::temp_dir().join(format!("mind-expand-esc-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).unwrap();
    std::fs::write(staging.join("SKILL.md"), "# hi\n").unwrap();

    let item = skill_item_expand(
        "review",
        std::path::PathBuf::from("/src/skills/review"),
        vec!["../escape.py".to_string()],
    );
    let siblings = vec![item.clone()];
    let err =
        expand_references(&staging, &item, &siblings, std::path::Path::new("/store")).unwrap_err();
    assert!(
        matches!(err, crate::error::MindError::BadReference { .. }),
        "an escaping expand entry must be BadReference: {err}"
    );
    let _ = std::fs::remove_dir_all(&staging);
}

#[test]
fn unresolved_token_in_listed_file_is_a_hard_failure() {
    // spec: NS-57
    // A token that does not resolve is inert (left literal) in an unlisted
    // non-markdown file, but a HARD install failure once the file is listed,
    // exactly as in markdown (NS-12).
    let n = N.fetch_add(1, Ordering::SeqCst);
    let staging = std::env::temp_dir().join(format!("mind-expand-bad-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(staging.join("resources")).unwrap();
    std::fs::write(staging.join("SKILL.md"), "# hi\n").unwrap();
    std::fs::write(staging.join("resources/pr.py"), "p = \"{{tools:nope}}\"\n").unwrap();

    let item = skill_item_expand(
        "review",
        std::path::PathBuf::from("/src/skills/review"),
        vec!["resources/pr.py".to_string()],
    );
    let siblings = vec![item.clone()];
    let err =
        expand_references(&staging, &item, &siblings, std::path::Path::new("/store")).unwrap_err();
    assert!(
        matches!(err, crate::error::MindError::BadReference { .. }),
        "an unresolved token in a listed file must be a hard BadReference: {err}"
    );
    let _ = std::fs::remove_dir_all(&staging);
}

// ---- DSC-95: BadReference field sanitization -----------------------------
//
// `MindError::BadReference`'s Display interpolates `item`, `referent`, and
// `in_source` verbatim (error.rs owns that -- it does no sanitizing of its
// own by design). `item` is always safe (it comes from `CatalogItem::key()`,
// already validated by `is_safe_item_name`, DSC-96), but `referent` and
// `in_source` are NOT pre-validated: `referent` is built from a `{{ns:}}`
// token's raw inner text or a raw `requires`/`expand` mind.toml entry, and
// `in_source` is the raw source name. These tests pin that `install.rs`
// sanitizes each at its construction site, before composing a wrapper
// string, so a hostile source cannot smuggle an ANSI/OSC payload into the
// error text `main.rs` prints with a bare `eprintln!`.

/// A `{{ns:name}}` token whose inner text carries an OSC-52 (clipboard
/// write) payload, naming a sibling that does not exist. The unresolved
/// name comes straight from `namespace::expand`'s raw `after[..end].trim()`
/// (namespace/ enforces no character class on it), so this is the exact
/// vector M3 describes: an ordinary `mind learn` of a hostile repo could
/// otherwise write the terminal's clipboard or repaint the screen through
/// the resulting error message.
#[test]
fn hostile_ns_token_referent_is_sanitized_in_bad_reference() {
    // spec: DSC-95
    let n = N.fetch_add(1, Ordering::SeqCst);
    let staging = std::env::temp_dir().join(format!("mind-ns-hostile-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).unwrap();
    // OSC 52 clipboard-write sequence (ESC ] 52 ; c ; <base64> BEL), naming a
    // sibling ("evil") that does not exist in this source.
    let payload = "\x1b]52;c;UEFZTE9BRA==\x07evil";
    std::fs::write(
        staging.join("SKILL.md"),
        format!("# hello\n{{{{ns:{payload}}}}}\n"),
    )
    .unwrap();

    let item = skill_item_at(
        "review",
        std::path::PathBuf::from("/src/skills/review"),
        Vec::new(),
    );
    let siblings = vec![item.clone()]; // no "evil..." sibling

    let err =
        expand_references(&staging, &item, &siblings, std::path::Path::new("/store")).unwrap_err();
    let crate::error::MindError::BadReference { referent, .. } = &err else {
        panic!("expected a BadReference, got {err:?}");
    };
    assert!(
        !referent.contains('\x1b') && !referent.contains('\u{07}'),
        "the referent must not carry the raw ESC/BEL bytes of the OSC \
             payload: {referent:?}"
    );
    // Still actionable: the sibling name that failed to resolve survives
    // sanitizing (it sits in a run of plain letters).
    assert!(
        referent.contains("evil"),
        "the referent must still name enough of the token to be \
             actionable: {referent:?}"
    );
    let _ = std::fs::remove_dir_all(&staging);
}

/// A `requires:` entry carrying a raw ANSI escape (not merely a typo'd
/// name) must not reach `BadReference.referent` unsanitized either -- the
/// same construction-site discipline as the `{{ns:}}` case above, but for
/// the `bad_requires` closure.
#[test]
fn hostile_requires_entry_referent_is_sanitized_in_bad_reference() {
    // spec: DSC-95
    let n = N.fetch_add(1, Ordering::SeqCst);
    let staging =
        std::env::temp_dir().join(format!("mind-requires-hostile-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).unwrap();
    std::fs::write(staging.join("SKILL.md"), "# hello\n").unwrap();

    let hostile_entry = "agent:nonexistent\x1b[31mRED\x1b[0m";
    let item = skill_item_at(
        "review",
        std::path::PathBuf::from("/src/skills/review"),
        vec![hostile_entry.to_string()],
    );
    let siblings = vec![item.clone()]; // no matching sibling

    let err =
        expand_references(&staging, &item, &siblings, std::path::Path::new("/store")).unwrap_err();
    let crate::error::MindError::BadReference { referent, .. } = &err else {
        panic!("expected a BadReference, got {err:?}");
    };
    assert!(
        !referent.contains('\x1b'),
        "a hostile requires entry must not leak a raw ESC byte into the \
             referent: {referent:?}"
    );
    assert!(
        referent.contains("agent:nonexistent") && referent.contains("RED"),
        "the referent must still name the entry: {referent:?}"
    );
    let _ = std::fs::remove_dir_all(&staging);
}

/// Same discipline for `expand:` entries (the `bad_expand` closure), on
/// both the unsafe-path and the missing-file branches.
#[test]
fn hostile_expand_entry_referent_is_sanitized_in_bad_reference() {
    // spec: DSC-95
    let n = N.fetch_add(1, Ordering::SeqCst);
    let staging =
        std::env::temp_dir().join(format!("mind-expand-hostile-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).unwrap();
    std::fs::write(staging.join("SKILL.md"), "# hi\n").unwrap();

    let hostile_entry = "resources/missing\x1b[31mRED\x1b[0m.py";
    let item = skill_item_expand(
        "review",
        std::path::PathBuf::from("/src/skills/review"),
        vec![hostile_entry.to_string()],
    );
    let siblings = vec![item.clone()];
    let err =
        expand_references(&staging, &item, &siblings, std::path::Path::new("/store")).unwrap_err();
    let crate::error::MindError::BadReference { referent, .. } = &err else {
        panic!("expected a BadReference, got {err:?}");
    };
    assert!(
        !referent.contains('\x1b'),
        "a hostile expand entry must not leak a raw ESC byte into the \
             referent: {referent:?}"
    );
    assert!(
        referent.contains("resources/missing") && referent.contains("RED"),
        "the referent must still name the entry: {referent:?}"
    );
    let _ = std::fs::remove_dir_all(&staging);
}

/// `in_source` is the raw source name (for a local-path meld, a directory
/// name), which is just as unvalidated as `referent`. This pins it is
/// sanitized at the same `bad_ref` construction site.
#[test]
fn hostile_source_name_is_sanitized_as_in_source_in_bad_reference() {
    // spec: DSC-95
    let n = N.fetch_add(1, Ordering::SeqCst);
    let staging =
        std::env::temp_dir().join(format!("mind-in-source-hostile-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).unwrap();
    std::fs::write(staging.join("SKILL.md"), "# hello\n").unwrap();

    let mut item = skill_item_at(
        "review",
        std::path::PathBuf::from("/src/skills/review"),
        vec!["agent:nonexistent".to_string()],
    );
    item.source = "local\x1b[31m/test/repo\x1b[0m".to_string();
    let siblings = vec![item.clone()];

    let err =
        expand_references(&staging, &item, &siblings, std::path::Path::new("/store")).unwrap_err();
    let crate::error::MindError::BadReference { in_source, .. } = &err else {
        panic!("expected a BadReference, got {err:?}");
    };
    assert!(
        !in_source.contains('\x1b'),
        "in_source must not leak a raw ESC byte from the source name: \
             {in_source:?}"
    );
    assert!(
        in_source.contains("local") && in_source.contains("test/repo"),
        "in_source must still name the source: {in_source:?}"
    );
    let _ = std::fs::remove_dir_all(&staging);
}

// ---- LIFE-43: forced-install transactional stash/restore ---------------

/// A forced install that clobbers a foreign file at the first link target
/// but fails on a later link must leave the original foreign file restored
/// and the store copy rolled back (LIFE-43, LIFE-4).
///
/// Two lobes are wired via config.toml: the first is a valid directory
/// containing a pre-existing foreign file; the second has a regular file as
/// its parent component, so `mkdir_p` inside `ensure_link` fails with ENOTDIR.
#[cfg(unix)]
#[test]
fn force_install_rollback_restores_stashed_foreign_target() {
    // spec: LIFE-43
    let n = N.fetch_add(1, Ordering::SeqCst);
    let base = std::env::temp_dir().join(format!("mind-life43-e2e-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();

    let mind_home = base.join("mind");
    let lobe1 = base.join("lobe1");
    // A regular file: using a subdirectory of it as a lobe causes ENOTDIR.
    let blocker = base.join("not-a-dir");

    std::fs::create_dir_all(&mind_home).unwrap();
    std::fs::create_dir_all(&lobe1).unwrap();
    std::fs::write(&blocker, b"i-am-a-regular-file").unwrap();

    let lobe2 = blocker.join("lobe2");

    // Config with two lobes; no env var mutation needed.
    let cfg = format!(
        "lobes = [\"{}\", \"{}\"]\n",
        lobe1.to_str().unwrap(),
        lobe2.to_str().unwrap(),
    );
    std::fs::write(mind_home.join("config.toml"), cfg.as_bytes()).unwrap();

    let paths = Paths::new(mind_home.clone(), lobe1.clone());

    // Place a foreign regular file at lobe1's agent link location.
    let agents_dir = lobe1.join("agents");
    std::fs::create_dir_all(&agents_dir).unwrap();
    let foreign_path = agents_dir.join("myagent.md");
    let foreign_content = b"foreign content - must survive the rollback";
    std::fs::write(&foreign_path, foreign_content).unwrap();

    // Source file for the catalog item.
    let src_file = base.join("myagent.md");
    std::fs::write(&src_file, b"# My Agent\n").unwrap();

    let item = CatalogItem {
        kind: ItemKind::Agent,
        name: "myagent".to_string(),
        source: "local/test".to_string(),
        plugin: None,
        prefix: None,
        path: src_file,
        description: None,
        when_to_use: None,
        link_rel: None, // defaults to agents/myagent.md under each lobe
        bin: None,
        build: None,
        requires: Vec::new(),
        expand: Vec::new(),
        hooks: Vec::new(),
        ignore: None,
    };

    // force=true: lobe1's link is stashed then overwritten with a symlink;
    // lobe2's link fails (mkdir_p into a regular file is ENOTDIR); rollback
    // must restore the stash to lobe1's link path.
    let result = install(
        &paths,
        &item,
        "abc",
        std::slice::from_ref(&item),
        true,
        false,
        &crate::hook::HookEnv::default(),
    );

    assert!(
        result.is_err(),
        "install must fail when a later link cannot be created: {result:?}"
    );

    // Foreign file must be restored at its original path (LIFE-43).
    let meta = std::fs::symlink_metadata(&foreign_path)
        .expect("foreign file must exist at original path after rollback (LIFE-43)");
    assert!(
        !meta.file_type().is_symlink(),
        "restored path must be a regular file, not a symlink (LIFE-43)"
    );
    assert_eq!(
        std::fs::read(&foreign_path).unwrap(),
        foreign_content,
        "restored file must have original content (LIFE-43)"
    );

    // Store copy must be absent (LIFE-4 rollback).
    let store_path = mind_home.join("store").join("agent").join("myagent");
    assert!(
        !store_path.exists(),
        "store copy must be absent after rollback: {store_path:?}"
    );

    let _ = std::fs::remove_dir_all(&base);
}

// ---- NS-28: effective-name safety ------------------------------------------

/// An effective name that is empty, absolute, traverses upward, or carries a
/// NUL is refused before any path is built.
#[test]
fn install_refuses_unsafe_effective_names() {
    // spec: NS-28
    let n = N.fetch_add(1, Ordering::SeqCst);
    let base = std::env::temp_dir().join(format!("mind-unsafe-name-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let mind_home = base.join("mind");
    let lobe = base.join("lobe");
    std::fs::create_dir_all(&mind_home).unwrap();
    std::fs::create_dir_all(&lobe).unwrap();
    let src_file = base.join("x.md");
    std::fs::write(&src_file, b"# X\n").unwrap();
    let paths = Paths::new(mind_home.clone(), lobe);

    for bad in ["", "../evil", "/abs", "a/../b", "a\0b"] {
        let item = agent_item_at(bad, src_file.clone());
        let err = install(
            &paths,
            &item,
            "abc",
            std::slice::from_ref(&item),
            false,
            false,
            &crate::hook::HookEnv::default(),
        )
        .unwrap_err();
        assert!(
            matches!(&err, MindError::UnsafeName { name } if name == bad),
            "{bad:?} must be refused as UnsafeName, got {err:?}"
        );
    }
    assert!(
        !mind_home.join("store").exists(),
        "a refused name must not touch the store"
    );
    let _ = std::fs::remove_dir_all(&base);
}

// ---- LOBE-6: an unreadable lobe is skipped, not fatal ---------------------

/// A lobe whose `agents` directory denies all access (mode 0), with the
/// store copy and an `InstalledItem` recording a link inside it.
#[cfg(unix)]
struct DeniedLobe {
    base: std::path::PathBuf,
    paths: Paths,
    item: CatalogItem,
    link: std::path::PathBuf,
    agents: std::path::PathBuf,
}

#[cfg(unix)]
impl DeniedLobe {
    fn new(tag: &str) -> Self {
        use std::os::unix::fs::PermissionsExt;
        let n = N.fetch_add(1, Ordering::SeqCst);
        let base = std::env::temp_dir().join(format!("mind-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let mind_home = base.join("mind");
        let lobe = base.join("lobe");
        let agents = lobe.join("agents");
        std::fs::create_dir_all(&mind_home).unwrap();
        std::fs::create_dir_all(&agents).unwrap();
        let src_file = base.join("myagent.md");
        std::fs::write(&src_file, b"# My Agent\n").unwrap();
        let link = agents.join("myagent.md");
        let paths = Paths::new(mind_home, lobe);
        let item = agent_item_at("myagent", src_file);
        let denied = Self {
            base,
            paths,
            item,
            link,
            agents,
        };
        std::fs::set_permissions(&denied.agents, std::fs::Permissions::from_mode(0o000)).unwrap();
        denied
    }

    fn allow(&self) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&self.agents, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

#[cfg(unix)]
impl Drop for DeniedLobe {
    fn drop(&mut self) {
        self.allow();
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

#[cfg(unix)]
fn running_as_root() -> bool {
    // SAFETY: geteuid has no preconditions and cannot fail.
    unsafe { libc::geteuid() == 0 }
}

#[cfg(unix)]
fn installed_for(d: &DeniedLobe, links: Vec<String>) -> InstalledItem {
    InstalledItem {
        kind: ItemKind::Agent,
        name: "myagent".to_string(),
        bare_name: "myagent".to_string(),
        source: "local/test".to_string(),
        plugin: None,
        commit: "abc".to_string(),
        hash: "deadbeef".to_string(),
        store: "store/agent/myagent".to_string(),
        links,
        description: None,
        install_hooks: Vec::new(),
        dropped_requires: Vec::new(),
        profiles: Vec::new(),
        explicit: false,
        version: None,
        lobe: Some(d.paths.claude_home.to_string_lossy().into_owned()),
    }
}

#[cfg(unix)]
#[test]
fn install_skips_a_lobe_it_cannot_read_and_still_installs() {
    // spec: LOBE-6
    if running_as_root() {
        return;
    }
    let d = DeniedLobe::new("denied-install");
    let item = &d.item;
    for force in [false, true] {
        let got = install(
            &d.paths,
            item,
            "abc",
            std::slice::from_ref(item),
            force,
            false,
            &crate::hook::HookEnv::default(),
        )
        .unwrap_or_else(|e| panic!("force={force}: an unreadable lobe must be skipped: {e:?}"));
        assert!(
            got.links.is_empty(),
            "force={force}: no link is recorded for the skipped lobe: {:?}",
            got.links
        );
        assert!(
            d.paths
                .mind_home
                .join("store")
                .join("agent")
                .join("myagent")
                .exists(),
            "force={force}: the store copy is still installed"
        );
    }
    d.allow();
    assert!(
        std::fs::symlink_metadata(&d.link).is_err(),
        "no link was created in the skipped lobe"
    );
}

#[cfg(unix)]
#[test]
fn relink_skips_a_link_it_cannot_check() {
    // spec: LOBE-6
    if running_as_root() {
        return;
    }
    let d = DeniedLobe::new("denied-relink");
    let store = d.paths.mind_home.join("store/agent/myagent");
    std::fs::create_dir_all(store.parent().unwrap()).unwrap();
    std::fs::write(&store, b"# My Agent\n").unwrap();
    let item = installed_for(&d, vec![d.link.to_string_lossy().into_owned()]);
    let (fixed, _) = relink(&d.paths, &item).expect("an unwritable lobe is skipped, not an error");
    assert_eq!(fixed, 0, "nothing could be repaired in the denied lobe");
}

#[cfg(unix)]
#[test]
fn uninstall_leaves_a_link_it_cannot_reach_and_removes_the_store() {
    // spec: LOBE-6
    if running_as_root() {
        return;
    }
    let d = DeniedLobe::new("denied-uninstall");
    let store = d.paths.mind_home.join("store/agent/myagent");
    std::fs::create_dir_all(store.parent().unwrap()).unwrap();
    std::fs::write(&store, b"# My Agent\n").unwrap();
    let item = installed_for(&d, vec![d.link.to_string_lossy().into_owned()]);
    uninstall(&d.paths, &item).expect("an unwritable lobe is skipped, not an error");
    assert!(
        std::fs::symlink_metadata(&store).is_err(),
        "the store copy is removed even when a link cannot be"
    );
}

// ---- LIFE-44: uninstall path confinement checks --------------------------

/// The bug this fix closes: canonicalizing a recorded link straight
/// through the symlink it names resolves to the store target, which is
/// never under an agent home, making `is_confined_under_any` permanently
/// false for any link that still exists on disk. Canonicalizing only the
/// link's PARENT directory (this crate's `canonicalize_link_parent`) keeps
/// the comparison anchored at the lobe location instead.
#[cfg(unix)]
#[test]
fn canonicalize_link_parent_resolves_the_parent_not_the_symlink_target() {
    // spec: LIFE-44
    let n = N.fetch_add(1, Ordering::SeqCst);
    let base = std::env::temp_dir().join(format!("mind-life44-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let lobe = base.join("lobe");
    let store = base.join("mind/store/skill/x");
    std::fs::create_dir_all(&lobe).unwrap();
    std::fs::create_dir_all(&store).unwrap();
    std::fs::write(store.join("SKILL.md"), b"x").unwrap();

    let link = lobe.join("x");
    std::os::unix::fs::symlink(&store, &link).unwrap();

    let canon_lobe = lobe.canonicalize().unwrap();

    // The FIX: canonicalizing the link's parent keeps the result under
    // the lobe, with the link's own file name preserved as the last
    // component.
    let canon = canonicalize_link_parent(&link);
    assert!(
        canon.starts_with(&canon_lobe),
        "canonicalize_link_parent must stay under the lobe (the link's \
             parent), not follow the symlink into the store: {canon:?}"
    );
    assert_eq!(canon.file_name(), Some(std::ffi::OsStr::new("x")));

    // Sanity/contrast: the OLD, buggy approach -- canonicalizing the link
    // itself -- resolves through the symlink into the store instead, so it
    // is NOT under the lobe. This pins that the bug this test guards
    // against is real, not a strawman.
    let old_buggy_approach = link.canonicalize().unwrap();
    assert!(
        !old_buggy_approach.starts_with(&canon_lobe),
        "sanity: canonicalizing straight through the symlink must NOT stay \
             under the lobe -- this is the LIFE-44 bug the fix avoids: {old_buggy_approach:?}"
    );

    let _ = std::fs::remove_dir_all(&base);
}

/// A manifest entry's own `lobe` does not make a directory a lobe (LIFE-44):
/// only a lobe recovery trusts does (LIFE-61), so a doctored entry naming any
/// directory as its lobe cannot have `forget` remove a real file there.
#[cfg(unix)]
#[test]
fn uninstall_leaves_a_file_under_an_untrusted_recorded_lobe() {
    // spec: LIFE-44
    let n = N.fetch_add(1, Ordering::SeqCst);
    let base = std::env::temp_dir().join(format!("mind-life44-lobe-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let mind_home = base.join("mind");
    let claude_home = base.join("claude");
    let store_rel = "store/skill/myskill";
    std::fs::create_dir_all(mind_home.join(store_rel)).unwrap();
    std::fs::create_dir_all(&claude_home).unwrap();
    let victim_dir = base.join("victim");
    std::fs::create_dir_all(&victim_dir).unwrap();
    let victim = victim_dir.join("precious");
    std::fs::write(&victim, b"keep me").unwrap();
    let paths = crate::paths::Paths::new(mind_home.clone(), claude_home.clone());

    let item = InstalledItem {
        kind: ItemKind::Skill,
        name: "myskill".to_string(),
        bare_name: "myskill".to_string(),
        source: "local/test".to_string(),
        plugin: None,
        commit: "abc".to_string(),
        hash: "deadbeef".to_string(),
        store: store_rel.to_string(),
        links: vec![victim.to_string_lossy().into_owned()],
        description: None,
        install_hooks: Vec::new(),
        dropped_requires: Vec::new(),
        profiles: Vec::new(),
        explicit: false,
        version: None,
        lobe: Some(victim_dir.to_string_lossy().into_owned()),
    };

    uninstall(&paths, &item).unwrap();
    assert_eq!(std::fs::read(&victim).unwrap(), b"keep me");
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn is_confined_under_accepts_child_paths() {
    // spec: LIFE-44
    let root = std::path::Path::new("/home/user/.mind/store");
    assert!(
        is_confined_under(
            std::path::Path::new("/home/user/.mind/store/skill/review"),
            root
        ),
        "a child of the root must be confined"
    );
    assert!(
        is_confined_under(root, root),
        "the root itself must be accepted"
    );
}

#[test]
fn is_confined_under_rejects_parent_dir_components() {
    // spec: LIFE-44 -- a `..` component in the recorded path is a violation
    // regardless of where the path appears to start with the root.
    let root = std::path::Path::new("/home/user/.mind/store");
    // Lexically starts with root but contains `..` -> must be rejected.
    assert!(
        !is_confined_under(
            std::path::Path::new("/home/user/.mind/store/skill/../../../etc/passwd"),
            root
        ),
        "path with .. must be rejected even if it starts with the root"
    );
    // A plain `..` relative path must be rejected too.
    assert!(
        !is_confined_under(std::path::Path::new("../outside"), root),
        "relative path with leading .. must be rejected"
    );
}

#[test]
fn is_confined_under_rejects_sibling_paths() {
    // spec: LIFE-44
    let root = std::path::Path::new("/home/user/.mind/store");
    assert!(
        !is_confined_under(std::path::Path::new("/home/user/.claude/skills/x"), root),
        "a path outside the root must be rejected"
    );
    // A path that is a proper prefix of the root in string terms but not a
    // child in path-component terms must also be rejected.
    assert!(
        !is_confined_under(std::path::Path::new("/home/user/.mind"), root),
        "a parent of the root must be rejected"
    );
}

/// A source tree containing a symlink (e.g. pointing to a secret outside
/// the tree) must be rejected by `copy_recursive` with a clear error that
/// names the offending path (LIFE-42). The caller (`install`) discards the
/// staging directory on any error, so the partial copy is cleaned up there.
#[cfg(unix)]
#[test]
fn copy_recursive_rejects_symlink_in_source_tree() {
    // spec: LIFE-42
    let n = N.fetch_add(1, Ordering::SeqCst);
    let src = std::env::temp_dir().join(format!("mind-cplink-src-{}-{n}", std::process::id()));
    let dst = std::env::temp_dir().join(format!("mind-cplink-dst-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&src);
    let _ = std::fs::remove_dir_all(&dst);
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("ok.txt"), b"normal").unwrap();
    // A symlink to /etc/passwd simulates a crafted source attempting to
    // exfiltrate a secret file outside the item tree.
    std::os::unix::fs::symlink("/etc/passwd", src.join("evil")).unwrap();

    let result = copy_recursive(&src, &dst);

    assert!(
        result.is_err(),
        "copy_recursive must reject a source tree containing a symlink"
    );
    let msg = result.unwrap_err().to_string();
    assert!(
        msg.contains("symlink"),
        "error message must mention 'symlink': {msg}"
    );
    let _ = std::fs::remove_dir_all(&src);
    let _ = std::fs::remove_dir_all(&dst);
}

/// A source tree nested deeper than the LIFE-52 cap fails with a
/// structured error instead of overflowing the stack.
#[test]
fn copy_recursive_depth_caps_a_pathological_tree() {
    // spec: LIFE-52
    let n = N.fetch_add(1, Ordering::SeqCst);
    let src = std::env::temp_dir().join(format!("mind-cpdeep-src-{}-{n}", std::process::id()));
    let dst = std::env::temp_dir().join(format!("mind-cpdeep-dst-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&src);
    let _ = std::fs::remove_dir_all(&dst);
    let mut deep = src.clone();
    for _ in 0..(MAX_ITEM_TREE_DEPTH + 2) {
        deep.push("d");
    }
    std::fs::create_dir_all(&deep).unwrap();

    let result = copy_recursive(&src, &dst);

    assert!(
        result.is_err(),
        "copy_recursive must refuse a tree deeper than the cap"
    );
    let msg = result.unwrap_err().to_string();
    assert!(
        msg.contains("nested directories"),
        "error message must name the depth cap: {msg}"
    );
    let _ = std::fs::remove_dir_all(&src);
    let _ = std::fs::remove_dir_all(&dst);
}

#[cfg(unix)]
#[test]
fn collect_files_does_not_follow_symlinks() {
    // spec: DSC-124
    let n = N.fetch_add(1, Ordering::SeqCst);
    let base = std::env::temp_dir().join(format!("mind-collect-nf-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let item = base.join("item");
    let outside = base.join("outside");
    std::fs::create_dir_all(&item).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(item.join("a.md"), "x").unwrap();
    std::fs::write(outside.join("b.md"), "x").unwrap();
    std::os::unix::fs::symlink(&outside, item.join("out")).unwrap();
    std::os::unix::fs::symlink(".", item.join("loop")).unwrap();

    let mut files = Vec::new();
    collect_files(&item, &mut files).unwrap();
    assert_eq!(files, vec![item.join("a.md")]);
    let _ = std::fs::remove_dir_all(&base);
}

// ---- IGN-10: copy/hash agreement on symlink classification ---------------

/// A symlink pointing at a directory is classified with `symlink_metadata`
/// (no-follow), same as the hash walk, so it is never a directory to the
/// ignore matcher. A no-slash pattern matches an entry regardless of
/// `is_dir`, so it excludes the symlink from both the copy and the hash
/// identically, and the excluded entry contributes nothing to either.
#[cfg(unix)]
#[test]
fn symlink_to_dir_ignored_by_no_slash_pattern_is_skipped_by_copy_and_hash() {
    // spec: IGN-10 LIFE-42
    let n = N.fetch_add(1, Ordering::SeqCst);
    let src = std::env::temp_dir().join(format!(
        "mind-symdir-noslash-src-{}-{n}",
        std::process::id()
    ));
    let dst = std::env::temp_dir().join(format!(
        "mind-symdir-noslash-dst-{}-{n}",
        std::process::id()
    ));
    let target = std::env::temp_dir().join(format!(
        "mind-symdir-noslash-tgt-{}-{n}",
        std::process::id()
    ));
    let reference = std::env::temp_dir().join(format!(
        "mind-symdir-noslash-ref-{}-{n}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&src);
    let _ = std::fs::remove_dir_all(&dst);
    let _ = std::fs::remove_dir_all(&target);
    let _ = std::fs::remove_dir_all(&reference);
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("keep.txt"), b"kept").unwrap();
    std::fs::create_dir_all(&target).unwrap();
    std::fs::write(target.join("inner.txt"), b"outside the item").unwrap();
    std::os::unix::fs::symlink(&target, src.join("scratch")).unwrap();

    // Reference tree: what the item looks like with "scratch" absent
    // entirely, i.e. what the hash must equal if "scratch" contributes
    // nothing.
    std::fs::create_dir_all(&reference).unwrap();
    std::fs::write(reference.join("keep.txt"), b"kept").unwrap();

    let ignore = IgnoreSet::new(&["scratch".to_string()], "skill:t").unwrap();

    copy_recursive_ignoring(&src, &dst, &ignore)
        .expect("a no-slash pattern excludes the symlink before LIFE-42's check ever sees it");
    assert!(
        std::fs::symlink_metadata(dst.join("scratch")).is_err(),
        "the ignored symlink must not be copied"
    );
    assert!(dst.join("keep.txt").is_file());

    let hash_with_scratch =
        hash_path_ignoring(&src, &ignore).expect("hash walk must also skip the symlink");
    let hash_without_scratch = hash_path_ignoring(&reference, &IgnoreSet::default())
        .expect("reference tree hashes cleanly");
    assert_eq!(
        hash_with_scratch, hash_without_scratch,
        "an ignored symlink must contribute nothing to the hash (IGN-10)"
    );

    let _ = std::fs::remove_dir_all(&src);
    let _ = std::fs::remove_dir_all(&dst);
    let _ = std::fs::remove_dir_all(&target);
    let _ = std::fs::remove_dir_all(&reference);
}

fn clone_copy_base(label: &str) -> std::path::PathBuf {
    let n = N.fetch_add(1, Ordering::SeqCst);
    let base =
        std::env::temp_dir().join(format!("mind-clonecopy-{label}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("src")).unwrap();
    base
}

/// Run a clone copy under a deadline, so a hang fails the test.
fn bounded_clone_copy(src: &Path, dst: &Path) -> Result<Vec<std::path::PathBuf>> {
    let (tx, rx) = std::sync::mpsc::channel();
    let (s, d) = (src.to_path_buf(), dst.to_path_buf());
    std::thread::spawn(move || {
        let _ = tx.send(copy_tree_keeping_links(&s, &d));
    });
    rx.recv_timeout(std::time::Duration::from_secs(20))
        .expect("the clone copy hung")
}

/// A clone copy recreates a FIFO with its permission bits, never opening
/// it, and skips a socket, returning its path for the caller to report.
/// Regular files, symlinks, and nested directories copy as before.
#[cfg(unix)]
#[test]
fn clone_copy_recreates_a_fifo_and_skips_a_socket() {
    // spec: HOME-18
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{FileTypeExt, PermissionsExt};
    let base = clone_copy_base("special");
    let src = base.join("src");
    std::fs::create_dir_all(src.join("sub")).unwrap();
    std::fs::write(src.join("sub").join("f.txt"), b"data").unwrap();
    std::os::unix::fs::symlink("sub/f.txt", src.join("link")).unwrap();
    let pipe = std::ffi::CString::new(src.join("pipe").as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o640) }, 0, "mkfifo");
    std::fs::set_permissions(src.join("pipe"), std::fs::Permissions::from_mode(0o640)).unwrap();
    let _listener = std::os::unix::net::UnixListener::bind(src.join("sock")).unwrap();

    let dst = base.join("dst");
    let skipped = bounded_clone_copy(&src, &dst).expect("the copy succeeds");

    assert_eq!(
        skipped,
        vec![src.join("sock")],
        "only the socket is skipped"
    );
    assert!(std::fs::symlink_metadata(dst.join("sock")).is_err());
    let fifo = std::fs::symlink_metadata(dst.join("pipe")).unwrap();
    assert!(
        fifo.file_type().is_fifo(),
        "the FIFO is recreated as a FIFO"
    );
    assert_eq!(fifo.permissions().mode() & 0o7777, 0o640);
    assert_eq!(
        std::fs::read(dst.join("sub").join("f.txt")).unwrap(),
        b"data"
    );
    assert_eq!(
        std::fs::read_link(dst.join("link")).unwrap(),
        Path::new("sub/f.txt")
    );
    let _ = std::fs::remove_dir_all(&base);
}

/// The clone copy's depth cap admits nesting far past the item cap, as a
/// whole repository needs, and refuses a tree past its own cap. Linux only:
/// the tree is built and walked by full path, and macOS's 1024-byte
/// `PATH_MAX` refuses a path this deep before the cap can be reached.
#[cfg(target_os = "linux")]
#[test]
fn clone_copy_depth_cap_admits_real_repos_and_stops_pathological_ones() {
    // spec: HOME-18
    let nest = |root: &Path, levels: usize| {
        let mut p = root.to_path_buf();
        for _ in 0..levels {
            p.push("d");
        }
        std::fs::create_dir_all(&p).unwrap();
        std::fs::write(p.join("leaf.txt"), b"leaf").unwrap();
        p
    };

    let base = clone_copy_base("deep-ok");
    let src = base.join("src");
    let levels = MAX_ITEM_TREE_DEPTH * 4;
    let leaf = nest(&src, levels);
    let dst = base.join("dst");
    bounded_clone_copy(&src, &dst).expect("a tree past the item cap still copies");
    let copied = dst.join(leaf.strip_prefix(&src).unwrap()).join("leaf.txt");
    assert_eq!(std::fs::read(copied).unwrap(), b"leaf");
    let _ = std::fs::remove_dir_all(&base);

    let base = clone_copy_base("deep-bad");
    let src = base.join("src");
    nest(&src, MAX_CLONE_TREE_DEPTH + 2);
    let err = bounded_clone_copy(&src, &base.join("dst"))
        .expect_err("a tree past the clone cap is refused");
    assert!(err.to_string().contains("nested directories"), "{err}");
    let _ = std::fs::remove_dir_all(&base);
}

/// The file copy both tree copies use checks the handle it opened, so an
/// entry swapped for a FIFO after the walk's type check is refused rather
/// than blocking the open; a regular file keeps its permission bits.
#[cfg(unix)]
#[test]
fn copy_regular_file_refuses_a_swapped_in_fifo_and_keeps_modes() {
    // spec: LIFE-65 HOME-18
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::PermissionsExt;
    let base = clone_copy_base("regular");
    let src = base.join("src");
    let pipe = src.join("pipe");
    let c = std::ffi::CString::new(pipe.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o644) }, 0, "mkfifo");

    let (tx, rx) = std::sync::mpsc::channel();
    let (s, d) = (pipe.clone(), base.join("out"));
    std::thread::spawn(move || {
        let _ = tx.send(copy_regular_file(&s, &d));
    });
    let err = rx
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("copying a FIFO hung")
        .expect_err("a FIFO must be refused");
    assert!(err.to_string().contains("not a regular file"), "{err}");

    let exe = src.join("run.sh");
    std::fs::write(&exe, b"#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o750)).unwrap();
    let out = base.join("run.sh");
    copy_regular_file(&exe, &out).unwrap();
    assert_eq!(std::fs::read(&out).unwrap(), b"#!/bin/sh\n");
    let mode = std::fs::metadata(&out).unwrap().permissions().mode();
    assert_eq!(mode & 0o7777, 0o750);
    let _ = std::fs::remove_dir_all(&base);
}

/// A FIFO in an item tree is refused by the install copy from its file type
/// alone. `fs::copy` opens its source before checking the type, and opening
/// a FIFO for reading blocks until a writer appears, so without the check
/// the copy never returns.
#[cfg(unix)]
#[test]
fn copy_refuses_a_fifo_without_opening_it() {
    // spec: LIFE-65
    use std::os::unix::ffi::OsStrExt;
    let n = N.fetch_add(1, Ordering::SeqCst);
    let base = std::env::temp_dir().join(format!("mind-fifo-copy-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let src = base.join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("SKILL.md"), b"x").unwrap();
    let pipe = std::ffi::CString::new(src.join("pipe").as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o644) }, 0, "mkfifo");

    let (tx, rx) = std::sync::mpsc::channel();
    let (s, d) = (src.clone(), base.join("dst"));
    std::thread::spawn(move || {
        let _ = tx.send(copy_recursive_ignoring(&s, &d, &IgnoreSet::builtin()));
    });
    let res = rx
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("copying a tree holding a FIFO hung");
    let err = res.expect_err("a FIFO must be refused");
    assert!(err.to_string().contains("not a regular file"), "{err}");
    let _ = std::fs::remove_dir_all(&base);
}

/// A directory-only ignore rule does NOT match a symlink pointing at a
/// directory, because `is_dir` comes from `symlink_metadata` (no-follow)
/// rather than a following `is_dir()`. So the entry is never skipped by a
/// `name/` rule (nor by any of the four built-ins) and instead reaches
/// LIFE-42's symlink rejection, hard-failing the install exactly as it
/// would without any ignore rule in play.
#[cfg(unix)]
#[test]
fn symlink_to_dir_not_matched_by_dir_only_pattern_hard_fails_life42() {
    // spec: IGN-10 LIFE-42
    let n = N.fetch_add(1, Ordering::SeqCst);
    let src =
        std::env::temp_dir().join(format!("mind-symdir-slash-src-{}-{n}", std::process::id()));
    let dst =
        std::env::temp_dir().join(format!("mind-symdir-slash-dst-{}-{n}", std::process::id()));
    let target =
        std::env::temp_dir().join(format!("mind-symdir-slash-tgt-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&src);
    let _ = std::fs::remove_dir_all(&dst);
    let _ = std::fs::remove_dir_all(&target);
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("keep.txt"), b"kept").unwrap();
    std::fs::create_dir_all(&target).unwrap();
    std::os::unix::fs::symlink(&target, src.join("scratch")).unwrap();

    let ignore = IgnoreSet::new(&["scratch/".to_string()], "skill:t").unwrap();

    let result = copy_recursive_ignoring(&src, &dst, &ignore);
    assert!(
        result.is_err(),
        "a directory-only rule must not exclude a symlink named `scratch`; the \
             install must hard-fail on it via LIFE-42 rather than silently install it"
    );
    let msg = result.unwrap_err().to_string();
    assert!(
        msg.contains("symlink"),
        "the failure must be the LIFE-42 symlink rejection: {msg}"
    );

    let _ = std::fs::remove_dir_all(&src);
    let _ = std::fs::remove_dir_all(&dst);
    let _ = std::fs::remove_dir_all(&target);
}

/// For a tree mixing plain files, a nested directory, and a symlink
/// excluded by an ignore rule, the copy and the hash walk must agree on
/// exactly which entries survive: hashing the copied output (no further
/// ignores needed, since the excluded entry was never copied) must equal
/// hashing the source tree through the real ignore set.
#[cfg(unix)]
#[test]
fn copy_and_hash_agree_on_file_set_for_mixed_tree() {
    // spec: IGN-10
    let n = N.fetch_add(1, Ordering::SeqCst);
    let src = std::env::temp_dir().join(format!("mind-mixed-src-{}-{n}", std::process::id()));
    let dst = std::env::temp_dir().join(format!("mind-mixed-dst-{}-{n}", std::process::id()));
    let target = std::env::temp_dir().join(format!("mind-mixed-tgt-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&src);
    let _ = std::fs::remove_dir_all(&dst);
    let _ = std::fs::remove_dir_all(&target);
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("top.txt"), b"top level").unwrap();
    std::fs::create_dir_all(src.join("sub")).unwrap();
    std::fs::write(src.join("sub/nested.txt"), b"nested content").unwrap();
    std::fs::create_dir_all(&target).unwrap();
    std::fs::write(target.join("outside.txt"), b"must never appear").unwrap();
    std::os::unix::fs::symlink(&target, src.join("link")).unwrap();

    // "link" (no trailing slash) matches the symlink whether or not it is
    // classified as a directory, so both walks must skip it identically.
    let ignore = IgnoreSet::new(&["link".to_string()], "skill:t").unwrap();

    copy_recursive_ignoring(&src, &dst, &ignore)
        .expect("the symlink is ignored, so it never reaches the LIFE-42 check");
    assert!(
        std::fs::symlink_metadata(dst.join("link")).is_err(),
        "the ignored symlink must not be copied"
    );
    assert!(dst.join("top.txt").is_file());
    assert!(dst.join("sub").join("nested.txt").is_file());

    let hash_src =
        hash_path_ignoring(&src, &ignore).expect("source hashes cleanly with the symlink excluded");
    let hash_dst = hash_path_ignoring(&dst, &IgnoreSet::default())
        .expect("copied output has no symlink left to trip over");
    assert_eq!(
        hash_src, hash_dst,
        "the copy and the hash walk must agree on the resulting file set (IGN-10)"
    );

    let _ = std::fs::remove_dir_all(&src);
    let _ = std::fs::remove_dir_all(&dst);
    let _ = std::fs::remove_dir_all(&target);
}
