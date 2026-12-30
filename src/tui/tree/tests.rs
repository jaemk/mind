#![cfg(test)]

use super::*;
use crate::kind::ItemKind;
use crate::tui::data::{Snapshot, SnapshotAvailable, SnapshotInstalled};
use std::collections::HashSet;

fn make_installed(key: &str, name: &str, source: &str, kind: ItemKind) -> SnapshotInstalled {
    SnapshotInstalled {
        key: key.to_string(),
        display_key: key.to_string(),
        name: name.to_string(),
        source: source.to_string(),
        kind,
        commit: "abc12345".to_string(),
        description: Some(format!("{name} description")),
        deps: vec![],
        stale: false,
        path: None,
        recorded_hash: String::new(),
        ignore: vec![],
        profiles: vec![],
        explicit: false,
    }
}

fn make_available(key: &str, name: &str, source: &str, kind: ItemKind) -> SnapshotAvailable {
    SnapshotAvailable {
        key: key.to_string(),
        display_key: key.to_string(),
        name: name.to_string(),
        source: source.to_string(),
        kind,
        description: Some(format!("{name} description")),
        path: std::path::PathBuf::from(format!("/fake/{name}")),
        deps: vec![],
        held: None,
    }
}

fn snap_with(installed: Vec<SnapshotInstalled>, available: Vec<SnapshotAvailable>) -> Snapshot {
    Snapshot {
        installed,
        available,
        unmanaged: vec![],
        source_names: vec!["src/a".to_string()],
        source_errors: Default::default(),
        suggestions: vec![],
        lobes: vec![],
        policy_lobes: vec![],
        lobes_locked: false,
        source_namespaces: std::collections::HashMap::new(),
        source_origins: std::collections::HashMap::new(),
        source_homes: std::collections::HashMap::new(),
        source_profiles: std::collections::HashMap::new(),
        hook_results: Vec::new(),
        recovered: Vec::new(),
    }
}

fn make_unmanaged(name: &str, kind: ItemKind) -> crate::tui::data::SnapshotUnmanaged {
    crate::tui::data::SnapshotUnmanaged {
        key: format!("{}:{}", kind.as_str(), name),
        display_key: format!("{}:{}", kind.as_str(), name),
        name: name.to_string(),
        kind,
        paths: vec![std::path::PathBuf::from(format!("/lobe/{name}"))],
    }
}

#[test]
fn empty_state_shows_no_sources_melded_when_registry_is_empty() {
    // spec: TUI-68 - with no sources melded at all, both empty groups get
    // the same call-to-action wording the CLI uses (CLI-187).
    let snap = Snapshot {
        installed: vec![],
        available: vec![],
        unmanaged: vec![],
        source_names: vec![], // no sources melded
        source_errors: Default::default(),
        suggestions: vec![],
        lobes: vec![],
        policy_lobes: vec![],
        lobes_locked: false,
        source_namespaces: std::collections::HashMap::new(),
        source_origins: std::collections::HashMap::new(),
        source_homes: std::collections::HashMap::new(),
        source_profiles: std::collections::HashMap::new(),
        hook_results: Vec::new(),
        recovered: Vec::new(),
    };
    let nodes = build_tree(&snap, "", None, None, false, false);
    let flat = flatten_tree(&nodes, &HashSet::new(), &HashSet::new());
    let cta_count = flat
        .iter()
        .filter(|n| matches!(&n.node, TreeNode::EmptyState))
        .count();
    assert_eq!(
        cta_count,
        2,
        "both Installed and Available must show the no-sources CTA: {:?}",
        flat.iter().map(|n| &n.label).collect::<Vec<_>>()
    );
    assert!(
        flat.iter().any(|n| n.label.contains("mind meld")),
        "the CTA must name the remedy verb: {:?}",
        flat.iter().map(|n| &n.label).collect::<Vec<_>>()
    );
}

#[test]
fn a_source_that_could_not_be_scanned_gets_a_row_with_its_error() {
    // spec: TUI-89
    let mut snap = snap_with(
        vec![],
        vec![make_available(
            "skill:build",
            "build",
            "src/a",
            ItemKind::Skill,
        )],
    );
    snap.source_errors
        .insert("src/b".to_string(), "invalid mind.toml at /x".to_string());
    let labels = |search: &str, kind: Option<ItemKind>, source: Option<&str>| -> Vec<String> {
        let nodes = build_tree(&snap, search, kind, source, false, false);
        flatten_tree(&nodes, &HashSet::new(), &HashSet::new())
            .iter()
            .map(|n| n.label.clone())
            .collect()
    };
    let row = "src/b [could not be scanned]";
    let all = labels("", None, None);
    let at = all.iter().position(|l| l == row).expect("a source row");
    assert_eq!(all[at + 1], "invalid mind.toml at /x", "{all:?}");
    assert!(labels("", None, Some("src/b")).iter().any(|l| l == row));
    for hidden in [
        labels("build", None, None),
        labels("", Some(ItemKind::Skill), None),
        labels("", None, Some("src/a")),
    ] {
        assert!(!hidden.iter().any(|l| l == row), "{hidden:?}");
    }
}

#[test]
fn empty_state_shows_no_items_match_for_a_failed_search() {
    // spec: TUI-68 - sources are melded (items exist) but the search
    // matches nothing: the CTA names the query, distinct from "no sources".
    let snap = snap_with(
        vec![make_installed(
            "skill:review",
            "review",
            "src/a",
            ItemKind::Skill,
        )],
        vec![],
    );
    let nodes = build_tree(&snap, "zzznomatch", None, None, false, false);
    let flat = flatten_tree(&nodes, &HashSet::new(), &HashSet::new());
    // The CTA is group-scoped so an empty Installed group does not claim a
    // global "no items match" while Available may hold matches (and vice
    // versa).
    assert!(
        flat.iter()
            .any(|n| n.label == "no installed items match 'zzznomatch'"),
        "a failed search must show the group-scoped no-items-match CTA: {:?}",
        flat.iter().map(|n| &n.label).collect::<Vec<_>>()
    );
    // Must NOT claim no sources are melded (they are; the search just
    // matched nothing).
    assert!(
        !flat.iter().any(|n| n.label.contains("no sources melded")),
        "a failed search must not be conflated with the no-sources case: {:?}",
        flat.iter().map(|n| &n.label).collect::<Vec<_>>()
    );
}

#[test]
fn empty_state_available_branch_and_mixed_installed_available_search() {
    // spec: TUI-68 - M-test8: only the "installed" branch of the
    // group-scoped wording was previously asserted; the "available" branch
    // (and the motivating mixed scenario the change exists for -- a search
    // that matches an Available item while Installed holds nothing at
    // all) went untested. A call site that passed the wrong group literal
    // would still pass the rest of the suite while showing the user an
    // "Available" group claiming nothing *installed* matched, or vice
    // versa.
    let snap = snap_with(
        vec![],
        vec![make_available(
            "skill:build",
            "build",
            "src/a",
            ItemKind::Skill,
        )],
    );
    let nodes = build_tree(&snap, "build", None, None, false, false);
    let flat = flatten_tree(&nodes, &HashSet::new(), &HashSet::new());

    // Installed is empty and the search matched nothing there: the
    // INSTALLED-scoped CTA, not a global or available-scoped one.
    assert!(
        flat.iter()
            .any(|n| n.label == "no installed items match 'build'"),
        "an empty Installed group during a search that matches Available \
             must show the installed-scoped CTA: {:?}",
        flat.iter().map(|n| &n.label).collect::<Vec<_>>()
    );
    // Available actually has the match: the real item shows, no CTA there.
    assert!(
        flat.iter().any(|n| n.label.starts_with("build")),
        "the matching Available item must still be shown: {:?}",
        flat.iter().map(|n| &n.label).collect::<Vec<_>>()
    );
    assert!(
        !flat
            .iter()
            .any(|n| n.label.contains("no available items match")),
        "Available is not empty, so it must not show its own empty-state \
             CTA: {:?}",
        flat.iter().map(|n| &n.label).collect::<Vec<_>>()
    );

    // Mirror scenario: pins the "available" branch directly -- Available
    // is empty (search matches nothing there) while Installed holds the
    // real match.
    let snap2 = snap_with(
        vec![make_installed(
            "skill:review",
            "review",
            "src/a",
            ItemKind::Skill,
        )],
        vec![make_available(
            "skill:build",
            "build",
            "src/a",
            ItemKind::Skill,
        )],
    );
    let nodes2 = build_tree(&snap2, "review", None, None, false, false);
    let flat2 = flatten_tree(&nodes2, &HashSet::new(), &HashSet::new());
    assert!(
        flat2
            .iter()
            .any(|n| n.label == "no available items match 'review'"),
        "an empty Available group during a search that matches Installed \
             must show the available-scoped CTA: {:?}",
        flat2.iter().map(|n| &n.label).collect::<Vec<_>>()
    );
}

#[test]
fn empty_state_absent_when_legitimately_empty_with_sources_melded() {
    // spec: TUI-68 - sources are melded but nothing is installed yet, and
    // there is no active search: this is a normal, self-explanatory empty
    // state (not a misconfiguration), so no synthetic CTA row is added.
    let snap = snap_with(vec![], vec![]); // snap_with seeds source_names non-empty
    let nodes = build_tree(&snap, "", None, None, false, false);
    let flat = flatten_tree(&nodes, &HashSet::new(), &HashSet::new());
    assert!(
        !flat.iter().any(|n| matches!(&n.node, TreeNode::EmptyState)),
        "a legitimately empty (but sourced) Installed group must show no CTA: {:?}",
        flat.iter().map(|n| &n.label).collect::<Vec<_>>()
    );
}

#[test]
fn tree_has_installed_and_available_groups() {
    // spec: TUI-10
    let snap = snap_with(
        vec![make_installed(
            "skill:review",
            "review",
            "src/a",
            ItemKind::Skill,
        )],
        vec![make_available("agent:dev", "dev", "src/a", ItemKind::Agent)],
    );
    let nodes = build_tree(&snap, "", None, None, false, false);
    assert_eq!(nodes.len(), 2);
    assert!(matches!(nodes[0].node, TreeNode::InstalledGroup));
    assert!(matches!(nodes[1].node, TreeNode::AvailableGroup));
}

#[test]
fn truncate_appends_ellipsis_only_when_actually_cut() {
    // spec: TUI-67 - a truncated description must carry a trailing marker
    // signaling more text exists, not a bare cut that looks like the text
    // just ends there. Untouched (short) input is returned byte-for-byte.
    let short = "a short description";
    assert_eq!(truncate(short, 50), short, "no cut, no ellipsis appended");

    let long = "x".repeat(80);
    let t = truncate(&long, 50);
    assert!(
        t.ends_with("..."),
        "a cut string must end with the ellipsis marker: {t:?}"
    );
    assert!(
        t.len() < long.len(),
        "truncated output must be shorter than the input"
    );
    // The ellipsis itself must be ASCII (tree.rs has no terminal-capability
    // context to gate a Unicode glyph on, TUI-65's concern; see truncate's
    // doc comment).
    assert!(t.is_ascii(), "ellipsis marker must be ASCII: {t:?}");
}

#[test]
fn installed_item_description_in_label_is_truncated_with_ellipsis() {
    // spec: TUI-67 - end-to-end through build_tree: a long installed-item
    // description shows up truncated with a trailing ellipsis in the row
    // label, not silently cut with no indication more text exists.
    let mut item = make_installed("skill:review", "review", "src/a", ItemKind::Skill);
    item.description = Some("y".repeat(80));
    let snap = snap_with(vec![item], vec![]);
    let nodes = build_tree(&snap, "", None, None, false, false);
    let flat = flatten_tree(&nodes, &HashSet::new(), &HashSet::new());
    let row = flat
        .iter()
        .find(|n| matches!(&n.node, TreeNode::InstalledItem(i) if i.name == "review"))
        .expect("the review item row must be present");
    assert!(
        row.label.contains("..."),
        "a long description must be shown truncated with an ellipsis: {:?}",
        row.label
    );
    assert!(
        !row.label.contains(&"y".repeat(80)),
        "the full 80-char description must not appear verbatim: {:?}",
        row.label
    );
}

#[test]
fn installed_group_contains_installed_items() {
    // spec: TUI-12
    let snap = snap_with(
        vec![make_installed(
            "skill:review",
            "review",
            "src/a",
            ItemKind::Skill,
        )],
        vec![],
    );
    let nodes = build_tree(&snap, "", None, None, false, false);
    // Flatten and look for InstalledItem
    let flat = flatten_tree(&nodes, &HashSet::new(), &HashSet::new());
    // Group headers are always expanded, so items appear even without expansion
    let has_review = flat
        .iter()
        .any(|n| matches!(&n.node, TreeNode::InstalledItem(i) if i.name == "review"));
    assert!(
        has_review,
        "installed item should appear in flat tree: {:?}",
        flat.iter().map(|n| &n.label).collect::<Vec<_>>()
    );
}

#[test]
fn available_group_excludes_installed_items() {
    // spec: TUI-13 - by what is installed, not by name: an item installed under
    // another name (its namespace changed) is not offered a second time.
    let installed = make_installed("skill:old:review", "old:review", "src/a", ItemKind::Skill);
    let also_avail = SnapshotAvailable {
        held: Some(Held::Installed),
        ..make_available("skill:review", "review", "src/a", ItemKind::Skill)
    };
    let snap = snap_with(vec![installed], vec![also_avail]);
    let nodes = build_tree(&snap, "", None, None, false, false);
    let flat = flatten_tree(&nodes, &HashSet::new(), &HashSet::new());
    // Should not appear under Available
    let avail_review = flat
        .iter()
        .any(|n| matches!(&n.node, TreeNode::AvailableItem(i) if i.name == "review"));
    assert!(
        !avail_review,
        "installed item must not appear in Available tree"
    );
}

#[test]
fn search_filters_available_items() {
    // spec: TUI-14
    let snap = snap_with(
        vec![],
        vec![
            make_available("agent:dev", "dev", "src/a", ItemKind::Agent),
            make_available("agent:plan", "plan", "src/a", ItemKind::Agent),
        ],
    );
    // Search for "dev" only
    let nodes = build_tree(&snap, "dev", None, None, false, false);
    let flat = flatten_tree(&nodes, &HashSet::new(), &HashSet::new());
    let has_dev = flat
        .iter()
        .any(|n| matches!(&n.node, TreeNode::AvailableItem(i) if i.name == "dev"));
    let has_plan = flat
        .iter()
        .any(|n| matches!(&n.node, TreeNode::AvailableItem(i) if i.name == "plan"));
    assert!(has_dev, "dev should match search 'dev'");
    assert!(!has_plan, "plan should not match search 'dev'");
}

#[test]
fn search_is_case_insensitive() {
    // spec: TUI-14
    let snap = snap_with(
        vec![],
        vec![make_available(
            "skill:Review",
            "Review",
            "src/a",
            ItemKind::Skill,
        )],
    );
    let nodes = build_tree(&snap, "review", None, None, false, false);
    let flat = flatten_tree(&nodes, &HashSet::new(), &HashSet::new());
    let found = flat
        .iter()
        .any(|n| matches!(&n.node, TreeNode::AvailableItem(i) if i.name == "Review"));
    assert!(found, "search should be case-insensitive");
}

#[test]
fn search_matches_description() {
    // spec: TUI-14
    let mut item = make_available("skill:x", "x", "src/a", ItemKind::Skill);
    item.description = Some("automated code formatter".to_string());
    let snap = snap_with(vec![], vec![item]);
    let nodes = build_tree(&snap, "formatter", None, None, false, false);
    let flat = flatten_tree(&nodes, &HashSet::new(), &HashSet::new());
    let found = flat
        .iter()
        .any(|n| matches!(&n.node, TreeNode::AvailableItem(i) if i.name == "x"));
    assert!(found, "search should match description text");
}

/// A workflow's `whenToUse` (WF-51) is not a separate field on
/// `SnapshotAvailable`: data.rs folds it into `description` as
/// `"<description> - <whenToUse>"` at load time. Search must still find a
/// query that only matches the `whenToUse` half of that composed string,
/// through the same `description` search path `search_matches_description`
/// exercises above -- this pins that the `when_to_use: None` in
/// `item_matches_search_available`'s fake `CatalogItem` (WF-51) does not
/// lose the phrase, since it is not lost at all: it already lives in
/// `description`.
#[test]
fn search_matches_a_workflows_when_to_use_phrase() {
    // spec: TUI-14 WF-51
    let mut item = make_available("workflow:review", "review", "src/a", ItemKind::Workflow);
    item.description = Some("Review changed files - before a PR".to_string());
    let snap = snap_with(vec![], vec![item]);
    // "before a PR" only appears in the whenToUse half of the pair.
    let nodes = build_tree(&snap, "before a pr", None, None, false, false);
    let flat = flatten_tree(&nodes, &HashSet::new(), &HashSet::new());
    let found = flat
        .iter()
        .any(|n| matches!(&n.node, TreeNode::AvailableItem(i) if i.name == "review"));
    assert!(
        found,
        "search should match a workflow's whenToUse phrase via the \
             composed description: {flat:?}"
    );
    // A control, so the positive above cannot be read as "search matches
    // everything": a phrase in neither half must still be filtered out.
    let nodes = build_tree(&snap, "after the merge", None, None, false, false);
    let flat = flatten_tree(&nodes, &HashSet::new(), &HashSet::new());
    assert!(
        !flat
            .iter()
            .any(|n| matches!(&n.node, TreeNode::AvailableItem(i) if i.name == "review")),
        "a phrase in neither the description nor the whenToUse half must \
             not match: {flat:?}"
    );
}

/// The composed description (WF-51) must be search input EXACTLY ONCE.
/// `item_matches_search_available` hands `matches_query` a fake
/// `CatalogItem` whose `description` is already the joined
/// `"<d> - <w>"` string, and `matches_query` calls
/// `display_description()` on it again -- so the `when_to_use: None` there
/// is load-bearing: plumbing `whenToUse` through as well would produce
/// `"<d> - <w> - <w>"` as the haystack. A doubled haystack still contains
/// every query the single one does, so no positive search test can see the
/// difference; the only observable consequence is a FALSE match on a query
/// that spans the join, which is what this pins.
#[test]
fn search_does_not_match_across_a_doubled_workflow_description() {
    // spec: TUI-14 WF-51
    let mut item = make_available("workflow:review", "review", "src/a", ItemKind::Workflow);
    item.description = Some("Review changed files - before a PR".to_string());
    let snap = snap_with(vec![], vec![item]);
    // Ground truth from a REAL catalog item carrying `when_to_use`: its
    // display form is the single join, and a query spanning a doubled
    // "... - before a PR - before a PR" join does not match it.
    let real = catalog::CatalogItem {
        kind: ItemKind::Workflow,
        name: "review".to_string(),
        source: "src/a".to_string(),
        plugin: None,
        prefix: None,
        path: std::path::PathBuf::new(),
        description: Some("Review changed files".to_string()),
        when_to_use: Some("before a PR".to_string()),
        link_rel: None,
        bin: None,
        build: None,
        requires: Vec::new(),
        ignore: None,
        expand: Vec::new(),
        hooks: Vec::new(),
    };
    assert_eq!(
        real.display_description().as_deref(),
        Some("Review changed files - before a PR")
    );
    assert!(
        !catalog::matches_query(&real, "pr - before"),
        "a query spanning the join of a DOUBLED \"desc - whenToUse - \
             whenToUse\" must not match, since the description is composed \
             once"
    );
    // The TUI row's fake item must agree with the real item on both.
    let nodes = build_tree(&snap, "pr - before", None, None, false, false);
    let flat = flatten_tree(&nodes, &HashSet::new(), &HashSet::new());
    assert!(
        !flat
            .iter()
            .any(|n| matches!(&n.node, TreeNode::AvailableItem(i) if i.name == "review")),
        "the TUI row must not match a doubled join either: {flat:?}"
    );
    // The same search path does match a span of the single composition,
    // so the negative above is a real discrimination, not a dead query.
    let nodes = build_tree(&snap, "files - before", None, None, false, false);
    let flat = flatten_tree(&nodes, &HashSet::new(), &HashSet::new());
    assert!(
        flat.iter()
            .any(|n| matches!(&n.node, TreeNode::AvailableItem(i) if i.name == "review")),
        "a query spanning the single composition's own join must match: {flat:?}"
    );
}

/// The installed twin of the WF-51 search path: an installed workflow's
/// description is manifest-derived and therefore bare (see
/// `an_installed_workflow_row_is_bare_where_the_available_row_composes` in
/// data.rs), so `item_matches_search_installed`'s `when_to_use: None` has
/// nothing to lose -- but the row must still be searchable by that bare
/// description, and a `Workflow` kind must not be treated specially on the
/// way through (the kind reaches `matches_query` on the fake item).
#[test]
fn installed_workflow_search_matches_its_bare_description() {
    // spec: TUI-14 WF-51
    let mut wf = make_installed("workflow:review", "review", "src/a", ItemKind::Workflow);
    wf.description = Some("Review changed files".to_string());
    let other = make_installed("workflow:ship", "ship", "src/a", ItemKind::Workflow);
    let snap = snap_with(vec![wf, other], vec![]);
    let nodes = build_tree(&snap, "changed files", None, None, false, false);
    let flat = flatten_tree(&nodes, &HashSet::new(), &HashSet::new());
    assert!(
        flat.iter()
            .any(|n| matches!(&n.node, TreeNode::InstalledItem(i) if i.name == "review")),
        "an installed workflow must be matched by its bare description: {flat:?}"
    );
    assert!(
        !flat
            .iter()
            .any(|n| matches!(&n.node, TreeNode::InstalledItem(i) if i.name == "ship")),
        "an installed workflow matching neither name nor description must \
             be filtered out: {flat:?}"
    );
}

#[test]
fn kind_filter_narrows_available() {
    // spec: TUI-14
    let snap = snap_with(
        vec![],
        vec![
            make_available("skill:s", "s", "src/a", ItemKind::Skill),
            make_available("agent:a", "a", "src/a", ItemKind::Agent),
        ],
    );
    let nodes = build_tree(&snap, "", Some(ItemKind::Skill), None, false, false);
    let flat = flatten_tree(&nodes, &HashSet::new(), &HashSet::new());
    let has_skill = flat
        .iter()
        .any(|n| matches!(&n.node, TreeNode::AvailableItem(i) if i.name == "s"));
    let has_agent = flat
        .iter()
        .any(|n| matches!(&n.node, TreeNode::AvailableItem(i) if i.name == "a"));
    assert!(has_skill, "skill should survive kind=Skill filter");
    assert!(!has_agent, "agent should be filtered out by kind=Skill");
}

#[test]
fn flatten_shows_items_by_default() {
    // spec: TUI-11
    // Source nodes and kind-buckets are auto-expanded so items are visible
    // immediately without any explicit expansion. This gives the user a
    // usable default view.
    let snap = snap_with(
        vec![make_installed(
            "skill:review",
            "review",
            "src/a",
            ItemKind::Skill,
        )],
        vec![],
    );
    let nodes = build_tree(&snap, "", None, None, false, false);
    let flat = flatten_tree(&nodes, &HashSet::new(), &HashSet::new());
    let group_visible = flat
        .iter()
        .any(|n| matches!(&n.node, TreeNode::InstalledGroup));
    assert!(group_visible, "group header should always be visible");
    // With auto-expansion, items should be visible too.
    let item_visible = flat
        .iter()
        .any(|n| matches!(&n.node, TreeNode::InstalledItem(_)));
    assert!(
        item_visible,
        "items should be visible by default (auto-expand): {:?}",
        flat.iter().map(|n| &n.label).collect::<Vec<_>>()
    );
}

#[test]
fn search_and_kind_filter_compose() {
    // spec: TUI-13 TUI-14 - a search query and a kind filter applied at the
    // SAME time must both constrain the result (composition, not either/or).
    let snap = snap_with(
        vec![],
        vec![
            // matches search "re" AND kind=Skill -> survives
            make_available("skill:review", "review", "src/a", ItemKind::Skill),
            // matches kind=Skill but NOT search "re" -> filtered by search
            make_available("skill:build", "build", "src/a", ItemKind::Skill),
            // matches search "re" but NOT kind=Skill -> filtered by kind
            make_available("agent:render", "render", "src/a", ItemKind::Agent),
        ],
    );
    let nodes = build_tree(&snap, "re", Some(ItemKind::Skill), None, false, false);
    let flat = flatten_tree(&nodes, &HashSet::new(), &HashSet::new());
    let names: Vec<&str> = flat
        .iter()
        .filter_map(|n| match &n.node {
            TreeNode::AvailableItem(i) => Some(i.name.as_str()),
            _ => None,
        })
        .collect();
    assert!(
        names.contains(&"review"),
        "review matches both axes: {names:?}"
    );
    assert!(
        !names.contains(&"build"),
        "build fails the search axis: {names:?}"
    );
    assert!(
        !names.contains(&"render"),
        "render fails the kind axis: {names:?}"
    );
}

#[test]
fn search_and_source_filter_compose() {
    // spec: TUI-13 TUI-14 - search composes with the source filter too.
    let snap = snap_with(
        vec![],
        vec![
            make_available("skill:review", "review", "a/agents", ItemKind::Skill),
            // same name, different source -> excluded by source filter
            make_available("skill:review", "review", "b/agents", ItemKind::Skill),
            // right source, wrong search -> excluded by search
            make_available("skill:build", "build", "a/agents", ItemKind::Skill),
        ],
    );
    let nodes = build_tree(&snap, "review", None, Some("a/agents"), false, false);
    let flat = flatten_tree(&nodes, &HashSet::new(), &HashSet::new());
    // Only the a/agents review survives both filters.
    let from_a = flat
        .iter()
        .any(|n| matches!(&n.node, TreeNode::Source(s) if s.name == "a/agents"));
    let from_b = flat
        .iter()
        .any(|n| matches!(&n.node, TreeNode::Source(s) if s.name == "b/agents"));
    assert!(
        from_a,
        "a/agents source should remain after composed filters"
    );
    assert!(
        !from_b,
        "b/agents source must be excluded by the source filter"
    );
    let has_build = flat
        .iter()
        .any(|n| matches!(&n.node, TreeNode::AvailableItem(i) if i.name == "build"));
    assert!(!has_build, "build must be excluded by the search filter");
}

#[test]
fn clearing_search_restores_full_tree() {
    // spec: TUI-14 - "Clearing the search restores the full tree." Build with a
    // narrowing search, then with an empty search, and confirm the empty-search
    // tree is a strict superset.
    let snap = snap_with(
        vec![],
        vec![
            make_available("skill:review", "review", "src/a", ItemKind::Skill),
            make_available("agent:dev", "dev", "src/a", ItemKind::Agent),
            make_available("rule:style", "style", "src/a", ItemKind::Rule),
        ],
    );
    let filtered = flatten_tree(
        &build_tree(&snap, "review", None, None, false, false),
        &HashSet::new(),
        &HashSet::new(),
    );
    let restored = flatten_tree(
        &build_tree(&snap, "", None, None, false, false),
        &HashSet::new(),
        &HashSet::new(),
    );

    let filtered_items = filtered
        .iter()
        .filter(|n| matches!(&n.node, TreeNode::AvailableItem(_)))
        .count();
    let restored_items = restored
        .iter()
        .filter(|n| matches!(&n.node, TreeNode::AvailableItem(_)))
        .count();
    assert_eq!(
        filtered_items, 1,
        "search 'review' should match exactly one item"
    );
    assert_eq!(
        restored_items, 3,
        "clearing the search restores all three items"
    );
    // The previously hidden items are back.
    for want in ["dev", "style", "review"] {
        assert!(
            restored
                .iter()
                .any(|n| matches!(&n.node, TreeNode::AvailableItem(i) if i.name == want)),
            "{want} should reappear after clearing search"
        );
    }
}

#[test]
fn search_surfaces_description_only_match_with_filter_active() {
    // spec: TUI-13 TUI-14 - a query that matches the DESCRIPTION but not the
    // NAME still surfaces the item (consistent with CLI-85 via
    // catalog::matches_query), even while a kind filter is also active.
    let mut item = make_available("skill:fmt", "fmt", "src/a", ItemKind::Skill);
    item.description = Some("automated code formatter".to_string());
    let other = make_available("agent:fmt", "fmt", "src/a", ItemKind::Agent);
    let snap = snap_with(vec![], vec![item, other]);
    // "formatter" appears only in the skill's description; kind=Skill is active.
    let nodes = build_tree(
        &snap,
        "formatter",
        Some(ItemKind::Skill),
        None,
        false,
        false,
    );
    let flat = flatten_tree(&nodes, &HashSet::new(), &HashSet::new());
    let has_skill = flat.iter().any(|n| {
        matches!(&n.node, TreeNode::AvailableItem(i)
            if i.name == "fmt" && i.kind == ItemKind::Skill)
    });
    let has_agent = flat.iter().any(|n| {
        matches!(&n.node, TreeNode::AvailableItem(i)
            if i.kind == ItemKind::Agent)
    });
    assert!(
        has_skill,
        "description-only match must surface the skill: {:?}",
        flat.iter().map(|n| &n.label).collect::<Vec<_>>()
    );
    assert!(
        !has_agent,
        "the agent (wrong kind, no desc match) must be filtered out"
    );
}

#[test]
fn two_uninstalled_sources_same_name_both_appear() {
    // spec: TUI-13 - de-dup removes only items that are INSTALLED. Two distinct
    // (uninstalled) sources that each ship a same-bare-name item must BOTH appear
    // in Available, each under its own source node. (Contrast with
    // available_dedup_across_two_sources, where the item IS installed.)
    let from_a = make_available("skill:review", "review", "a/agents", ItemKind::Skill);
    let from_b = make_available("skill:review", "review", "b/agents", ItemKind::Skill);
    let snap = snap_with(vec![], vec![from_a, from_b]); // nothing installed
    let nodes = build_tree(&snap, "", None, None, false, false);
    let flat = flatten_tree(&nodes, &HashSet::new(), &HashSet::new());
    let review_count = flat
        .iter()
        .filter(|n| matches!(&n.node, TreeNode::AvailableItem(i) if i.name == "review"))
        .count();
    assert_eq!(
        review_count,
        2,
        "both uninstalled same-name items should appear (one per source): {:?}",
        flat.iter().map(|n| &n.label).collect::<Vec<_>>()
    );
    let source_a = flat
        .iter()
        .any(|n| matches!(&n.node, TreeNode::Source(s) if s.name == "a/agents"));
    let source_b = flat
        .iter()
        .any(|n| matches!(&n.node, TreeNode::Source(s) if s.name == "b/agents"));
    assert!(source_a && source_b, "both source nodes should be present");
}

#[test]
fn suggested_source_with_melded_url_excluded_at_data_layer() {
    // spec: TUI-31 - a SuggestedSource is only built from snap.suggestions, which
    // the data layer (preview::suggested_registry) has already filtered to exclude
    // already-melded URLs. Here we verify the tree faithfully renders whatever
    // suggestions it is given (the exclusion itself is tested in preview.rs).
    // An empty suggestions list must yield no SuggestedSource nodes.
    let snap = snap_with(vec![], vec![]); // no suggestions
    let nodes = build_tree(&snap, "", None, None, false, false);
    let flat = flatten_tree(&nodes, &HashSet::new(), &HashSet::new());
    let any_suggested = flat
        .iter()
        .any(|n| matches!(&n.node, TreeNode::SuggestedSource(_)));
    assert!(!any_suggested, "no suggestions -> no SuggestedSource nodes");
}

#[test]
fn installed_search_matches_description_not_just_name() {
    // spec: CLI-85
    // An installed item whose NAME does not contain the query but whose
    // DESCRIPTION does must still be matched. This proves item_matches_search_installed
    // delegates to catalog::matches_query (same logic as available search),
    // rather than reimplementing an inline name-only check.
    let mut item = make_installed("skill:fmt", "fmt", "src/a", ItemKind::Skill);
    item.description = Some("automated code formatter".to_string());
    // A second installed item with neither name nor description matching.
    let other = make_installed("skill:lint", "lint", "src/a", ItemKind::Skill);

    let snap = snap_with(vec![item, other], vec![]);
    // "formatter" appears only in the first item's description.
    let nodes = build_tree(&snap, "formatter", None, None, false, false);
    let flat = flatten_tree(&nodes, &HashSet::new(), &HashSet::new());

    let has_fmt = flat
        .iter()
        .any(|n| matches!(&n.node, TreeNode::InstalledItem(i) if i.name == "fmt"));
    let has_lint = flat
        .iter()
        .any(|n| matches!(&n.node, TreeNode::InstalledItem(i) if i.name == "lint"));

    assert!(
        has_fmt,
        "installed item should be matched by description: {:?}",
        flat.iter().map(|n| &n.label).collect::<Vec<_>>()
    );
    assert!(
        !has_lint,
        "installed item with no name/desc match must be filtered out"
    );
}

#[test]
fn an_item_whose_name_is_taken_says_by_which_source() {
    // spec: TUI-13 TUI-94 - it is not installed, so it is available, and its row
    // says why it cannot be installed as it is.
    let installed = make_installed("skill:review", "review", "src/a", ItemKind::Skill);
    let also_from_b = SnapshotAvailable {
        held: Some(Held::NameTaken("src/a".to_string())),
        ..make_available("skill:review", "review", "src/b", ItemKind::Skill)
    };
    let snap = snap_with(vec![installed], vec![also_from_b]);
    let nodes = build_tree(&snap, "", None, None, false, false);
    let flat = flatten_tree(&nodes, &HashSet::new(), &HashSet::new());
    let rows: Vec<&FlatNode> = flat
        .iter()
        .filter(|n| matches!(&n.node, TreeNode::AvailableItem(_)))
        .collect();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(
        rows[0].label,
        "review [name taken by src/a] - review description"
    );
    assert!(
        matches!(&rows[0].node, TreeNode::AvailableItem(i) if i.name_taken_by.as_deref() == Some("src/a"))
    );
}

#[test]
fn a_source_filter_is_a_glob_over_source_names() {
    // spec: TUI-96 - for the items, the sources that could not be scanned, and
    // the suggestions.
    let mut snap = snap_with(
        vec![
            make_installed("skill:one", "one", "host/me/a", ItemKind::Skill),
            make_installed("skill:two", "two", "host/you/a", ItemKind::Skill),
        ],
        vec![
            make_available("skill:three", "three", "host/me/b", ItemKind::Skill),
            make_available("skill:four", "four", "host/you/b", ItemKind::Skill),
        ],
    );
    for name in ["host/me/broken", "host/you/broken"] {
        let error = "invalid mind.toml".to_string();
        snap.source_errors.insert(name.to_string(), error);
    }
    let shown = |filter: &str| -> Vec<String> {
        let nodes = build_tree(&snap, "", None, Some(filter), false, false);
        flatten_tree(&nodes, &HashSet::new(), &HashSet::new())
            .iter()
            .filter_map(|n| match &n.node {
                TreeNode::Source(s) => Some(s.name.clone()),
                _ => None,
            })
            .collect()
    };
    let mine = ["host/me/a", "host/me/b", "host/me/broken"];
    for filter in ["host/me/*", "me/*", "*/me/*"] {
        assert_eq!(shown(filter), mine, "{filter}");
    }
    assert_eq!(shown("me/a"), ["host/me/a"]);
    assert!(shown("me").is_empty());
}

#[test]
fn an_empty_group_names_the_filters_that_empty_it() {
    // spec: TUI-68 TUI-96
    let item = make_installed("skill:review", "review", "src/a", ItemKind::Skill);
    let snap = snap_with(vec![item], vec![]);
    let messages = |search: &str, kind: Option<ItemKind>, source: Option<&str>| -> Vec<String> {
        let nodes = build_tree(&snap, search, kind, source, false, false);
        flatten_tree(&nodes, &HashSet::new(), &HashSet::new())
            .into_iter()
            .filter(|n| matches!(&n.node, TreeNode::EmptyState))
            .map(|n| n.label)
            .collect()
    };
    assert_eq!(
        messages("", Some(ItemKind::Agent), None),
        [
            "no installed items match --kind agent",
            "no available items match --kind agent"
        ]
    );
    assert_eq!(
        messages("lint", Some(ItemKind::Skill), Some("src/*")),
        [
            "no installed items match 'lint' with --kind skill --source src/*",
            "no available items match 'lint' with --kind skill --source src/*"
        ]
    );
    assert!(messages("", None, None).is_empty());
}

// --- TUI-11: collapsed set governs Source/KindBucket visibility ---

#[test]
fn source_id_in_collapsed_hides_its_children() {
    // spec: TUI-11 - when a Source node's id is in the `collapsed` set, its
    // children (KindBucket and item nodes) must be absent from the flat output.
    let snap = snap_with(
        vec![make_installed(
            "skill:review",
            "review",
            "src/a",
            ItemKind::Skill,
        )],
        vec![],
    );
    let nodes = build_tree(&snap, "", None, None, false, false);

    // Find the Source node id.
    let flat_default = flatten_tree(&nodes, &HashSet::new(), &HashSet::new());
    let source_id = flat_default
        .iter()
        .find(|n| matches!(&n.node, TreeNode::Source(_)))
        .map(|n| n.id.clone())
        .expect("a Source node must be present");

    // Children are present when not collapsed.
    let has_item = flat_default
        .iter()
        .any(|n| matches!(&n.node, TreeNode::InstalledItem(_)));
    assert!(
        has_item,
        "item should be visible when source is not collapsed"
    );

    // Put the source id in collapsed: children must disappear.
    let mut collapsed = HashSet::new();
    collapsed.insert(source_id.clone());
    let flat_collapsed = flatten_tree(&nodes, &HashSet::new(), &collapsed);
    let has_item_after = flat_collapsed
        .iter()
        .any(|n| matches!(&n.node, TreeNode::InstalledItem(_)));
    let has_bucket_after = flat_collapsed
        .iter()
        .any(|n| matches!(&n.node, TreeNode::KindBucket { .. }));
    assert!(
        !has_item_after,
        "item must be absent when source is in the collapsed set"
    );
    assert!(
        !has_bucket_after,
        "KindBucket must also be absent when source is in the collapsed set"
    );

    // Source node itself must still be visible.
    let source_visible = flat_collapsed.iter().any(|n| n.id == source_id);
    assert!(source_visible, "the Source node itself must remain visible");
}

#[test]
fn kind_bucket_id_in_collapsed_hides_its_items() {
    // spec: TUI-11 - when a KindBucket node's id is in the `collapsed` set,
    // its item children must be absent while the bucket node itself stays visible.
    let snap = snap_with(
        vec![make_installed(
            "skill:review",
            "review",
            "src/a",
            ItemKind::Skill,
        )],
        vec![],
    );
    let nodes = build_tree(&snap, "", None, None, false, false);

    let flat_default = flatten_tree(&nodes, &HashSet::new(), &HashSet::new());
    let bucket_id = flat_default
        .iter()
        .find(|n| matches!(&n.node, TreeNode::KindBucket { .. }))
        .map(|n| n.id.clone())
        .expect("a KindBucket node must be present");

    // Items visible without collapsed.
    let has_item = flat_default
        .iter()
        .any(|n| matches!(&n.node, TreeNode::InstalledItem(_)));
    assert!(
        has_item,
        "item should be visible when bucket is not collapsed"
    );

    // Collapse the bucket: items disappear, bucket stays.
    let mut collapsed = HashSet::new();
    collapsed.insert(bucket_id.clone());
    let flat_collapsed = flatten_tree(&nodes, &HashSet::new(), &collapsed);
    let has_item_after = flat_collapsed
        .iter()
        .any(|n| matches!(&n.node, TreeNode::InstalledItem(_)));
    assert!(
        !has_item_after,
        "item must be absent when KindBucket is in the collapsed set"
    );
    let bucket_visible = flat_collapsed.iter().any(|n| n.id == bucket_id);
    assert!(
        bucket_visible,
        "the KindBucket node itself must stay visible"
    );
}

#[test]
fn removing_source_from_collapsed_restores_children() {
    // spec: TUI-11 - removing a Source id from the collapsed set (expand
    // action) must restore its children in the next flatten call.
    let snap = snap_with(
        vec![make_installed(
            "skill:review",
            "review",
            "src/a",
            ItemKind::Skill,
        )],
        vec![],
    );
    let nodes = build_tree(&snap, "", None, None, false, false);
    let flat_default = flatten_tree(&nodes, &HashSet::new(), &HashSet::new());
    let source_id = flat_default
        .iter()
        .find(|n| matches!(&n.node, TreeNode::Source(_)))
        .map(|n| n.id.clone())
        .expect("a Source node must be present");

    // Collapse then expand.
    let mut collapsed = HashSet::new();
    collapsed.insert(source_id.clone());
    let flat_collapsed = flatten_tree(&nodes, &HashSet::new(), &collapsed);
    let hidden = flat_collapsed
        .iter()
        .any(|n| matches!(&n.node, TreeNode::InstalledItem(_)));
    assert!(!hidden, "items hidden after collapse");

    collapsed.remove(&source_id);
    let flat_restored = flatten_tree(&nodes, &HashSet::new(), &collapsed);
    let restored = flat_restored
        .iter()
        .any(|n| matches!(&n.node, TreeNode::InstalledItem(_)));
    assert!(
        restored,
        "items restored after removing source from collapsed set"
    );
}

#[test]
fn normal_item_node_still_requires_expanded_membership() {
    // spec: TUI-11 - non-auto-expanded nodes (InstalledItem, AvailableItem)
    // use the `expanded` set, not `collapsed`. A node with children is only
    // shown expanded when its id is in `expanded`; the `collapsed` set has
    // no effect on it.
    //
    // Build a synthetic Node tree with a parent InstalledItem that has a
    // child InstalledItem (not possible from the default snapshot but valid
    // for exercising flatten_node's branching).
    let parent = Node {
        id: "item-parent".to_string(),
        label: "parent".to_string(),
        node: TreeNode::InstalledItem(InstalledInfo {
            key: "skill:parent".to_string(),
            display_key: "skill:parent".to_string(),
            name: "parent".to_string(),
            source: "src/a".to_string(),
            kind: ItemKind::Skill,
            commit: "abc".to_string(),
            description: None,
            stale: false,
        }),
        children: vec![Node {
            id: "item-child".to_string(),
            label: "child".to_string(),
            node: TreeNode::InstalledItem(InstalledInfo {
                key: "skill:child".to_string(),
                display_key: "skill:child".to_string(),
                name: "child".to_string(),
                source: "src/a".to_string(),
                kind: ItemKind::Skill,
                commit: "abc".to_string(),
                description: None,
                stale: false,
            }),
            children: vec![],
        }],
    };

    let nodes = vec![parent];

    // Neither collapsed nor expanded: child must NOT be visible.
    let flat_empty = flatten_tree(&nodes, &HashSet::new(), &HashSet::new());
    let child_visible = flat_empty.iter().any(|n| n.id == "item-child");
    assert!(
        !child_visible,
        "InstalledItem child must be hidden without expanded membership"
    );

    // Collapsed contains the parent: still hidden (collapsed has no effect on non-auto nodes).
    let mut collapsed = HashSet::new();
    collapsed.insert("item-parent".to_string());
    let flat_only_collapsed = flatten_tree(&nodes, &HashSet::new(), &collapsed);
    let child_visible2 = flat_only_collapsed.iter().any(|n| n.id == "item-child");
    assert!(
        !child_visible2,
        "collapsed set must not expand non-auto nodes (they need `expanded` membership)"
    );

    // Expanded contains the parent: child appears.
    let mut expanded = HashSet::new();
    expanded.insert("item-parent".to_string());
    let flat_expanded = flatten_tree(&nodes, &expanded, &HashSet::new());
    let child_visible3 = flat_expanded.iter().any(|n| n.id == "item-child");
    assert!(
        child_visible3,
        "InstalledItem child must appear when parent is in `expanded`"
    );
}

// --- UNM-6: the unmanaged group node ---

fn snap_with_unmanaged(unmanaged: Vec<crate::tui::data::SnapshotUnmanaged>) -> Snapshot {
    let mut snap = snap_with(vec![], vec![]);
    snap.unmanaged = unmanaged;
    snap
}

#[test]
fn unmanaged_group_appears_with_items() {
    // spec: UNM-6 - unmanaged items appear under a dedicated group node,
    // distinct from any source, browsable (auto-expanded) like a source.
    let snap = snap_with_unmanaged(vec![
        make_unmanaged("hand-written", ItemKind::Skill),
        make_unmanaged("foreign", ItemKind::Agent),
    ]);
    let nodes = build_tree(&snap, "", None, None, false, false);
    // A third root group beyond Installed/Available.
    let group = nodes
        .iter()
        .find(|n| matches!(n.node, TreeNode::UnmanagedGroup))
        .expect("an unmanaged group node must be present");
    assert_eq!(group.label, "Unmanaged (2)");
    // Items are visible by default (the group auto-expands).
    let flat = flatten_tree(&nodes, &HashSet::new(), &HashSet::new());
    let names: Vec<&str> = flat
        .iter()
        .filter_map(|n| match &n.node {
            TreeNode::UnmanagedItem(i) => Some(i.name.as_str()),
            _ => None,
        })
        .collect();
    assert!(names.contains(&"hand-written") && names.contains(&"foreign"));
}

#[test]
fn no_unmanaged_group_when_none() {
    // spec: UNM-6 - with no unmanaged items the group is absent entirely (not
    // an empty header), keeping the common all-managed home uncluttered.
    let snap = snap_with_unmanaged(vec![]);
    let nodes = build_tree(&snap, "", None, None, false, false);
    assert!(
        !nodes
            .iter()
            .any(|n| matches!(n.node, TreeNode::UnmanagedGroup)),
        "no unmanaged items -> no unmanaged group"
    );
}

#[test]
fn unmanaged_search_filters_by_name() {
    // spec: UNM-6 - the unmanaged group is searchable like a source's items.
    let snap = snap_with_unmanaged(vec![
        make_unmanaged("review", ItemKind::Skill),
        make_unmanaged("deploy", ItemKind::Skill),
    ]);
    let nodes = build_tree(&snap, "rev", None, None, false, false);
    let flat = flatten_tree(&nodes, &HashSet::new(), &HashSet::new());
    let names: Vec<&str> = flat
        .iter()
        .filter_map(|n| match &n.node {
            TreeNode::UnmanagedItem(i) => Some(i.name.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(names, vec!["review"], "search 'rev' keeps only review");
}

#[test]
fn unmanaged_kind_filter_applies() {
    // spec: UNM-6 - `--kind` filters unmanaged items as it does managed ones.
    let snap = snap_with_unmanaged(vec![
        make_unmanaged("s", ItemKind::Skill),
        make_unmanaged("a", ItemKind::Agent),
    ]);
    let nodes = build_tree(&snap, "", Some(ItemKind::Skill), None, false, false);
    let flat = flatten_tree(&nodes, &HashSet::new(), &HashSet::new());
    let kinds: Vec<ItemKind> = flat
        .iter()
        .filter_map(|n| match &n.node {
            TreeNode::UnmanagedItem(i) => Some(i.kind),
            _ => None,
        })
        .collect();
    assert_eq!(kinds, vec![ItemKind::Skill], "kind=Skill drops the agent");
}

#[test]
fn unmanaged_source_filter_excludes_them() {
    // spec: UNM-6 - a `--source` filter excludes unmanaged items (they have no
    // source, per UNM-3), so the group is absent under any source filter.
    let snap = snap_with_unmanaged(vec![make_unmanaged("x", ItemKind::Skill)]);
    let nodes = build_tree(&snap, "", None, Some("some/source"), false, false);
    assert!(
        !nodes
            .iter()
            .any(|n| matches!(n.node, TreeNode::UnmanagedGroup)),
        "a source filter must exclude the unmanaged group"
    );
}

#[test]
fn unmanaged_group_label_count_reflects_filtered_visible_items() {
    // spec: UNM-6 - the "Unmanaged (N)" label must report the number of items
    // VISIBLE after filtering, not the raw snapshot size. With three items and
    // a kind filter that keeps one, the label must read "Unmanaged (1)" and
    // exactly one item node must be present (count and contents agree).
    let snap = snap_with_unmanaged(vec![
        make_unmanaged("a", ItemKind::Skill),
        make_unmanaged("b", ItemKind::Agent),
        make_unmanaged("c", ItemKind::Agent),
    ]);
    let nodes = build_tree(&snap, "", Some(ItemKind::Skill), None, false, false);
    let group = nodes
        .iter()
        .find(|n| matches!(n.node, TreeNode::UnmanagedGroup))
        .expect("an unmanaged group node must be present");
    assert_eq!(
        group.label, "Unmanaged (1)",
        "label count must reflect items surviving the kind filter"
    );
    let item_count = group
        .children
        .iter()
        .filter(|n| matches!(&n.node, TreeNode::UnmanagedItem(_)))
        .count();
    assert_eq!(
        item_count, 1,
        "the visible item count must equal the label count"
    );
}

#[test]
fn unmanaged_search_composes_with_kind_filter() {
    // spec: UNM-6 - a search query and a kind filter applied at the same time
    // must BOTH constrain the unmanaged items (composition, not either/or),
    // mirroring how the managed axes compose.
    let snap = snap_with_unmanaged(vec![
        // matches search "re" AND kind=Skill -> survives
        make_unmanaged("review", ItemKind::Skill),
        // matches kind=Skill but NOT search "re" -> dropped by search
        make_unmanaged("build", ItemKind::Skill),
        // matches search "re" but NOT kind=Skill -> dropped by kind
        make_unmanaged("render", ItemKind::Agent),
    ]);
    let nodes = build_tree(&snap, "re", Some(ItemKind::Skill), None, false, false);
    let flat = flatten_tree(&nodes, &HashSet::new(), &HashSet::new());
    let names: Vec<&str> = flat
        .iter()
        .filter_map(|n| match &n.node {
            TreeNode::UnmanagedItem(i) => Some(i.name.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        names,
        vec!["review"],
        "only the item matching BOTH search and kind survives: {names:?}"
    );
}

#[test]
fn unmanaged_items_preserve_snapshot_kind_name_order() {
    // spec: UNM-6 - the unmanaged children are emitted in the snapshot's order
    // (the scanner sorts by (kind, name), UNM-1), with no reordering by
    // build_unmanaged_children. Feed an already-sorted snapshot and assert the
    // emitted node order matches it exactly.
    let snap = snap_with_unmanaged(vec![
        make_unmanaged("alpha", ItemKind::Skill),
        make_unmanaged("zeta", ItemKind::Skill),
        make_unmanaged("beta", ItemKind::Agent),
    ]);
    let nodes = build_tree(&snap, "", None, None, false, false);
    let group = nodes
        .iter()
        .find(|n| matches!(n.node, TreeNode::UnmanagedGroup))
        .expect("an unmanaged group node must be present");
    let order: Vec<&str> = group
        .children
        .iter()
        .filter_map(|n| match &n.node {
            TreeNode::UnmanagedItem(i) => Some(i.name.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        order,
        vec!["alpha", "zeta", "beta"],
        "node order must follow the snapshot order verbatim"
    );
}

#[test]
fn unmanaged_group_sorts_after_installed_and_available() {
    // spec: UNM-6 - the synthetic unmanaged group is appended after the
    // Installed and Available group roots, so it is the last top-level group.
    let mut snap = snap_with(
        vec![make_installed(
            "skill:review",
            "review",
            "src/a",
            ItemKind::Skill,
        )],
        vec![make_available("agent:dev", "dev", "src/a", ItemKind::Agent)],
    );
    snap.unmanaged = vec![make_unmanaged("x", ItemKind::Skill)];
    let nodes = build_tree(&snap, "", None, None, false, false);
    assert!(matches!(nodes[0].node, TreeNode::InstalledGroup));
    assert!(matches!(nodes[1].node, TreeNode::AvailableGroup));
    assert!(
        matches!(nodes[2].node, TreeNode::UnmanagedGroup),
        "unmanaged group must be the last root group"
    );
    assert_eq!(nodes.len(), 3);
}

#[test]
fn unmanaged_item_distinct_node_id_from_managed_same_name() {
    // spec: UNM-6 - an unmanaged item whose kind:name collides with a managed
    // installed item must still produce a DISTINCT tree node (its own id under
    // "unmanaged:") so the two are independently selectable. The unmanaged
    // item's key remains its kind:name, matching the managed key by value but
    // carried on a separate node (UNM-4 ambiguity is resolved at forget time).
    let mut snap = snap_with(
        vec![make_installed(
            "skill:review",
            "review",
            "src/a",
            ItemKind::Skill,
        )],
        vec![],
    );
    snap.unmanaged = vec![make_unmanaged("review", ItemKind::Skill)];
    let nodes = build_tree(&snap, "", None, None, false, false);
    let flat = flatten_tree(&nodes, &HashSet::new(), &HashSet::new());

    let installed_id = flat
        .iter()
        .find(|n| matches!(&n.node, TreeNode::InstalledItem(i) if i.name == "review"))
        .map(|n| n.id.clone())
        .expect("managed review must be present");
    let unmanaged_node = flat
        .iter()
        .find(|n| matches!(&n.node, TreeNode::UnmanagedItem(i) if i.name == "review"))
        .expect("unmanaged review must be present");
    assert_ne!(
        installed_id, unmanaged_node.id,
        "the colliding-name items must have distinct node ids"
    );
    assert_eq!(
        unmanaged_node.id, "unmanaged:skill:review",
        "the unmanaged node id is namespaced under 'unmanaged:'"
    );
    // Both keys equal kind:name by value, but the nodes are independent.
    if let TreeNode::UnmanagedItem(i) = &unmanaged_node.node {
        assert_eq!(i.key, "skill:review");
    } else {
        unreachable!();
    }
}

#[test]
fn unmanaged_group_collapse_hides_items() {
    // spec: UNM-6 - the group is collapsible: with its id in `collapsed`, its
    // items disappear while the group header itself stays visible.
    let snap = snap_with_unmanaged(vec![make_unmanaged("x", ItemKind::Skill)]);
    let nodes = build_tree(&snap, "", None, None, false, false);
    let mut collapsed = HashSet::new();
    collapsed.insert("group:unmanaged".to_string());
    let flat = flatten_tree(&nodes, &HashSet::new(), &collapsed);
    let item_visible = flat
        .iter()
        .any(|n| matches!(&n.node, TreeNode::UnmanagedItem(_)));
    let group_visible = flat
        .iter()
        .any(|n| matches!(&n.node, TreeNode::UnmanagedGroup));
    assert!(!item_visible, "collapsed group hides its items");
    assert!(
        group_visible,
        "the group header stays visible when collapsed"
    );
}

// --- TUI-50: item node expands to its dependency subtree ---

/// Make an installed item with known direct dep keys.
fn make_installed_with_deps(
    key: &str,
    name: &str,
    source: &str,
    kind: ItemKind,
    deps: Vec<&str>,
) -> SnapshotInstalled {
    SnapshotInstalled {
        key: key.to_string(),
        display_key: key.to_string(),
        name: name.to_string(),
        source: source.to_string(),
        kind,
        commit: "abc12345".to_string(),
        description: None,
        deps: deps.into_iter().map(|s| s.to_string()).collect(),
        stale: false,
        path: None,
        recorded_hash: String::new(),
        ignore: vec![],
        profiles: vec![],
        explicit: false,
    }
}

#[test]
fn item_node_with_deps_has_dep_children_in_tree() {
    // spec: TUI-50 - an item that has dependencies gets DepChild nodes as
    // children in the built tree. The children are the dep subtree VIEW, not
    // canonical item lines.
    let review = make_installed_with_deps(
        "skill:review",
        "review",
        "src/a",
        ItemKind::Skill,
        vec!["agent:dev"],
    );
    let dev = make_installed("agent:dev", "dev", "src/a", ItemKind::Agent);
    let snap = snap_with(vec![review, dev], vec![]);
    let nodes = build_tree(&snap, "", None, None, false, false);

    // Find the InstalledItem node for "review".
    let flat = flatten_tree(&nodes, &HashSet::new(), &HashSet::new());
    let review_node = flat
        .iter()
        .find(|n| matches!(&n.node, TreeNode::InstalledItem(i) if i.name == "review"))
        .expect("review item must be in the flat tree");

    // The review node must be marked expandable (it has dep children).
    assert!(
        review_node.expandable,
        "an item with dependencies must be marked expandable: {:?}",
        review_node
    );

    // When expanded, its dep child must appear.
    let mut expanded = HashSet::new();
    expanded.insert(review_node.id.clone());
    let flat_exp = flatten_tree(&nodes, &expanded, &HashSet::new());
    let dep_child = flat_exp
        .iter()
        .find(|n| matches!(&n.node, TreeNode::DepChild(d) if d.key == "agent:dev"));
    assert!(
        dep_child.is_some(),
        "expanding review must show agent:dev as a DepChild: {:?}",
        flat_exp.iter().map(|n| &n.label).collect::<Vec<_>>()
    );
}

#[test]
fn dep_child_is_itself_expandable_for_transitive_deps() {
    // spec: TUI-50 - a dependency child is itself expandable so the user can
    // walk the graph transitively. When the dep child node is in the `expanded`
    // set, its own deps appear as grandchild DepChild nodes.
    // Chain: skill:review -> agent:dev -> skill:build
    let review = make_installed_with_deps(
        "skill:review",
        "review",
        "src/a",
        ItemKind::Skill,
        vec!["agent:dev"],
    );
    let dev = make_installed_with_deps(
        "agent:dev",
        "dev",
        "src/a",
        ItemKind::Agent,
        vec!["skill:build"],
    );
    let build = make_installed("skill:build", "build", "src/a", ItemKind::Skill);
    let snap = snap_with(vec![review, dev, build], vec![]);
    let nodes = build_tree(&snap, "", None, None, false, false);

    // Expand review to see agent:dev dep child.
    let flat = flatten_tree(&nodes, &HashSet::new(), &HashSet::new());
    let review_id = flat
        .iter()
        .find(|n| matches!(&n.node, TreeNode::InstalledItem(i) if i.name == "review"))
        .map(|n| n.id.clone())
        .expect("review must be in the tree");

    let mut expanded = HashSet::new();
    expanded.insert(review_id.clone());
    let flat_one = flatten_tree(&nodes, &expanded, &HashSet::new());

    let dev_child_id = flat_one
        .iter()
        .find(|n| matches!(&n.node, TreeNode::DepChild(d) if d.key == "agent:dev"))
        .map(|n| n.id.clone())
        .expect("agent:dev dep child must appear when review is expanded");

    // The dep child for agent:dev must be expandable (it has its own dep).
    let dev_child_node = flat_one
        .iter()
        .find(|n| n.id == dev_child_id)
        .expect("dep child must be in flat tree");
    assert!(
        dev_child_node.expandable,
        "agent:dev dep child must be expandable (it has skill:build as a dep)"
    );

    // Expand the dep child for agent:dev to see skill:build as grandchild.
    expanded.insert(dev_child_id.clone());
    let flat_two = flatten_tree(&nodes, &expanded, &HashSet::new());
    let build_grandchild = flat_two
        .iter()
        .find(|n| matches!(&n.node, TreeNode::DepChild(d) if d.key == "skill:build"));
    assert!(
        build_grandchild.is_some(),
        "expanding agent:dev dep child must show skill:build as grandchild: {:?}",
        flat_two.iter().map(|n| &n.label).collect::<Vec<_>>()
    );
}

#[test]
fn dep_child_cycle_is_marked_and_not_expanded() {
    // spec: TUI-50 DEP-22 - a dependency that would revisit an ancestor on
    // the current path is shown as a marked back-edge (`is_cycle = true`) and
    // does NOT expand infinitely (no grandchildren for the cycle node).
    // Cycle: skill:a -> skill:b -> skill:a (self-referential through b).
    let item_a =
        make_installed_with_deps("skill:a", "a", "src/a", ItemKind::Skill, vec!["skill:b"]);
    let item_b =
        make_installed_with_deps("skill:b", "b", "src/a", ItemKind::Skill, vec!["skill:a"]);
    let snap = snap_with(vec![item_a, item_b], vec![]);
    let nodes = build_tree(&snap, "", None, None, false, false);

    // Expand item_a.
    let flat = flatten_tree(&nodes, &HashSet::new(), &HashSet::new());
    let a_id = flat
        .iter()
        .find(|n| matches!(&n.node, TreeNode::InstalledItem(i) if i.name == "a"))
        .map(|n| n.id.clone())
        .expect("skill:a must be in the tree");

    let mut expanded = HashSet::new();
    expanded.insert(a_id.clone());
    let flat_one = flatten_tree(&nodes, &expanded, &HashSet::new());

    // skill:b appears as a dep child of skill:a.
    let b_child_id = flat_one
        .iter()
        .find(|n| matches!(&n.node, TreeNode::DepChild(d) if d.key == "skill:b" && !d.is_cycle))
        .map(|n| n.id.clone())
        .expect("skill:b must appear as a non-cycle dep child under skill:a");

    // Expand skill:b dep child: skill:a would be its dep, but skill:a is an
    // ancestor -> it must appear as a CYCLE back-edge, not a normal child.
    expanded.insert(b_child_id.clone());
    let flat_two = flatten_tree(&nodes, &expanded, &HashSet::new());

    let cycle_node = flat_two
        .iter()
        .find(|n| matches!(&n.node, TreeNode::DepChild(d) if d.key == "skill:a"));
    assert!(
        cycle_node.is_some(),
        "skill:a must appear under skill:b's dep children: {:?}",
        flat_two.iter().map(|n| &n.label).collect::<Vec<_>>()
    );
    let cycle_node = cycle_node.unwrap();
    assert!(
        matches!(&cycle_node.node, TreeNode::DepChild(d) if d.is_cycle),
        "skill:a dep under skill:b must be marked as a cycle: {:?}",
        cycle_node.node
    );
    assert!(
        cycle_node.label.contains("cycle"),
        "cycle dep label must contain '(cycle)': {:?}",
        cycle_node.label
    );
    // The cycle node must NOT be expandable (no grandchildren).
    assert!(
        !cycle_node.expandable,
        "cycle dep child must not be expandable (prevents infinite expansion): {:?}",
        cycle_node
    );
}

#[test]
fn dep_child_is_distinct_from_canonical_item_line() {
    // spec: TUI-50 - a DepChild node is a VIEW of the graph, distinct from the
    // canonical InstalledItem/AvailableItem line of the same item. Both must
    // appear in the flat tree when the parent is expanded: the canonical line
    // under its own source->kind bucket, and the dep child under its parent.
    let review = make_installed_with_deps(
        "skill:review",
        "review",
        "src/a",
        ItemKind::Skill,
        vec!["agent:dev"],
    );
    let dev = make_installed("agent:dev", "dev", "src/a", ItemKind::Agent);
    let snap = snap_with(vec![review, dev], vec![]);
    let nodes = build_tree(&snap, "", None, None, false, false);

    let flat = flatten_tree(&nodes, &HashSet::new(), &HashSet::new());
    // Canonical agent:dev InstalledItem must be present.
    let canonical_dev = flat
        .iter()
        .find(|n| matches!(&n.node, TreeNode::InstalledItem(i) if i.name == "dev"))
        .expect("canonical dev InstalledItem must be present in the flat tree");

    // Expand review so its dep child becomes visible.
    let review_id = flat
        .iter()
        .find(|n| matches!(&n.node, TreeNode::InstalledItem(i) if i.name == "review"))
        .map(|n| n.id.clone())
        .expect("review item must be in the tree");
    let mut expanded = HashSet::new();
    expanded.insert(review_id);
    let flat_exp = flatten_tree(&nodes, &expanded, &HashSet::new());

    // The canonical line is still an InstalledItem (not DepChild).
    assert!(
        matches!(&canonical_dev.node, TreeNode::InstalledItem(_)),
        "canonical dev node must be InstalledItem, not DepChild"
    );

    // The dep child under review is a DepChild with the same key.
    let dep_child_dev = flat_exp
        .iter()
        .find(|n| matches!(&n.node, TreeNode::DepChild(d) if d.key == "agent:dev"))
        .expect("dep child for agent:dev must appear under review when expanded");
    assert!(
        matches!(&dep_child_dev.node, TreeNode::DepChild(_)),
        "the dep child must be a DepChild node, not InstalledItem"
    );
    // Their node IDs must differ (they are distinct tree nodes).
    let canonical_dev_id = flat_exp
        .iter()
        .find(|n| matches!(&n.node, TreeNode::InstalledItem(i) if i.name == "dev"))
        .map(|n| n.id.clone())
        .expect("canonical dev InstalledItem must still be present after expand");
    assert_ne!(
        canonical_dev_id, dep_child_dev.id,
        "canonical InstalledItem and DepChild must have distinct node IDs"
    );
}

#[test]
fn item_without_deps_has_no_dep_children_and_is_not_expandable_for_deps() {
    // spec: TUI-50 - an item with no dependencies has no DepChild nodes and
    // must not be marked expandable in the flat tree from deps (though the
    // expanded set has no effect if children is empty).
    let solo = make_installed("skill:solo", "solo", "src/a", ItemKind::Skill);
    let snap = snap_with(vec![solo], vec![]);
    let nodes = build_tree(&snap, "", None, None, false, false);
    let flat = flatten_tree(&nodes, &HashSet::new(), &HashSet::new());

    let solo_node = flat
        .iter()
        .find(|n| matches!(&n.node, TreeNode::InstalledItem(i) if i.name == "solo"))
        .expect("solo item must be in the flat tree");
    assert!(
        !solo_node.expandable,
        "an item with no deps must not be expandable: {:?}",
        solo_node
    );
    // No DepChild nodes in the whole flat tree.
    assert!(
        !flat
            .iter()
            .any(|n| matches!(&n.node, TreeNode::DepChild(_))),
        "no DepChild nodes should appear when no item has deps"
    );
}

/// Make an available item with known direct dep keys.
fn make_available_with_deps(
    key: &str,
    name: &str,
    source: &str,
    kind: ItemKind,
    deps: Vec<&str>,
) -> SnapshotAvailable {
    SnapshotAvailable {
        key: key.to_string(),
        display_key: key.to_string(),
        name: name.to_string(),
        source: source.to_string(),
        kind,
        description: None,
        path: std::path::PathBuf::from(format!("/fake/{name}")),
        deps: deps.into_iter().map(|s| s.to_string()).collect(),
        held: None,
    }
}

#[test]
fn available_item_with_deps_has_dep_children_in_tree() {
    // spec: TUI-50 - the dep-subtree view is built for AVAILABLE items too,
    // not just installed ones: an available item with deps is expandable and
    // shows its dependency as a DepChild when expanded.
    let review = make_available_with_deps(
        "skill:review",
        "review",
        "src/a",
        ItemKind::Skill,
        vec!["agent:dev"],
    );
    let dev = make_available("agent:dev", "dev", "src/a", ItemKind::Agent);
    let snap = snap_with(vec![], vec![review, dev]);
    let nodes = build_tree(&snap, "", None, None, false, false);

    let flat = flatten_tree(&nodes, &HashSet::new(), &HashSet::new());
    let review_node = flat
        .iter()
        .find(|n| matches!(&n.node, TreeNode::AvailableItem(i) if i.name == "review"))
        .expect("available review item must be in the flat tree");
    assert!(
        review_node.expandable,
        "an available item with deps must be marked expandable: {:?}",
        review_node
    );

    let mut expanded = HashSet::new();
    expanded.insert(review_node.id.clone());
    let flat_exp = flatten_tree(&nodes, &expanded, &HashSet::new());
    let dep_child = flat_exp
        .iter()
        .find(|n| matches!(&n.node, TreeNode::DepChild(d) if d.key == "agent:dev"));
    assert!(
        dep_child.is_some(),
        "expanding an available item must show its dep as a DepChild: {:?}",
        flat_exp.iter().map(|n| &n.label).collect::<Vec<_>>()
    );
}

#[test]
fn available_item_dep_child_id_distinct_from_installed_parent_dep_child() {
    // spec: TUI-50 - the dep child node id encodes the parent path, so the
    // same dependency reached from an installed parent and from an available
    // parent gets two independently-expandable nodes (no id collision that
    // would let one parent's expansion leak into the other).
    let installed_parent = make_installed_with_deps(
        "skill:a",
        "a",
        "src/a",
        ItemKind::Skill,
        vec!["agent:shared"],
    );
    let available_parent = make_available_with_deps(
        "skill:b",
        "b",
        "src/a",
        ItemKind::Skill,
        vec!["agent:shared"],
    );
    // The shared dep itself is installed; both parents reference it.
    let shared = make_installed("agent:shared", "shared", "src/a", ItemKind::Agent);
    let snap = snap_with(vec![installed_parent, shared], vec![available_parent]);
    let nodes = build_tree(&snap, "", None, None, false, false);

    let flat = flatten_tree(&nodes, &HashSet::new(), &HashSet::new());
    let installed_a_id = flat
        .iter()
        .find(|n| matches!(&n.node, TreeNode::InstalledItem(i) if i.name == "a"))
        .map(|n| n.id.clone())
        .expect("installed parent a must be present");
    let available_b_id = flat
        .iter()
        .find(|n| matches!(&n.node, TreeNode::AvailableItem(i) if i.name == "b"))
        .map(|n| n.id.clone())
        .expect("available parent b must be present");

    // Expand BOTH parents.
    let mut expanded = HashSet::new();
    expanded.insert(installed_a_id);
    expanded.insert(available_b_id);
    let flat_exp = flatten_tree(&nodes, &expanded, &HashSet::new());

    let dep_child_ids: Vec<String> = flat_exp
        .iter()
        .filter(|n| matches!(&n.node, TreeNode::DepChild(d) if d.key == "agent:shared"))
        .map(|n| n.id.clone())
        .collect();
    assert_eq!(
        dep_child_ids.len(),
        2,
        "the shared dep must appear once under each parent: {:?}",
        flat_exp.iter().map(|n| &n.label).collect::<Vec<_>>()
    );
    assert_ne!(
        dep_child_ids[0], dep_child_ids[1],
        "dep child ids must differ per parent so expansion does not leak between them"
    );
}

#[test]
fn three_node_cycle_terminates_and_marks_only_the_back_edge() {
    // spec: TUI-50 DEP-22 - a 3-node cycle a -> b -> c -> a terminates with a
    // single (cycle) back-edge at the node that revisits an ancestor, and the
    // forward edges (a->b, b->c) are NOT marked as cycles. No infinite flatten.
    let a = make_installed_with_deps("skill:a", "a", "src/a", ItemKind::Skill, vec!["skill:b"]);
    let b = make_installed_with_deps("skill:b", "b", "src/a", ItemKind::Skill, vec!["skill:c"]);
    let c = make_installed_with_deps("skill:c", "c", "src/a", ItemKind::Skill, vec!["skill:a"]);
    let snap = snap_with(vec![a, b, c], vec![]);
    let nodes = build_tree(&snap, "", None, None, false, false);

    // Walk a -> b -> c by expanding each non-cycle dep child in turn.
    let flat0 = flatten_tree(&nodes, &HashSet::new(), &HashSet::new());
    let a_id = flat0
        .iter()
        .find(|n| matches!(&n.node, TreeNode::InstalledItem(i) if i.name == "a"))
        .map(|n| n.id.clone())
        .expect("skill:a must be in the tree");

    let mut expanded = HashSet::new();
    expanded.insert(a_id);
    let flat1 = flatten_tree(&nodes, &expanded, &HashSet::new());
    let b_child_id = flat1
        .iter()
        .find(|n| matches!(&n.node, TreeNode::DepChild(d) if d.key == "skill:b" && !d.is_cycle))
        .map(|n| n.id.clone())
        .expect("skill:b non-cycle dep child under a");
    expanded.insert(b_child_id);

    let flat2 = flatten_tree(&nodes, &expanded, &HashSet::new());
    let c_child_id = flat2
        .iter()
        .find(|n| matches!(&n.node, TreeNode::DepChild(d) if d.key == "skill:c" && !d.is_cycle))
        .map(|n| n.id.clone())
        .expect("skill:c non-cycle dep child under b");
    expanded.insert(c_child_id);

    let flat3 = flatten_tree(&nodes, &expanded, &HashSet::new());
    // The back-edge: skill:a under c must be the only cycle-marked DepChild.
    let cycle_nodes: Vec<&FlatNode> = flat3
        .iter()
        .filter(|n| matches!(&n.node, TreeNode::DepChild(d) if d.is_cycle))
        .collect();
    assert_eq!(
        cycle_nodes.len(),
        1,
        "exactly one back-edge must be cycle-marked in a 3-node cycle: {:?}",
        flat3.iter().map(|n| &n.label).collect::<Vec<_>>()
    );
    assert!(
        matches!(&cycle_nodes[0].node, TreeNode::DepChild(d) if d.key == "skill:a"),
        "the back-edge must be skill:a (the ancestor revisited): {:?}",
        cycle_nodes[0].node
    );
    assert!(
        !cycle_nodes[0].expandable,
        "the cycle back-edge must not be expandable (no infinite flatten)"
    );
    // The forward edges must NOT be cycle-marked.
    for key in ["skill:b", "skill:c"] {
        let forward = flat3
            .iter()
            .find(|n| matches!(&n.node, TreeNode::DepChild(d) if d.key == key))
            .expect("forward dep child must exist");
        assert!(
            matches!(&forward.node, TreeNode::DepChild(d) if !d.is_cycle),
            "forward edge {key} must not be marked as a cycle"
        );
    }
}

#[test]
fn item_dep_expansion_does_not_clobber_structural_collapse() {
    // spec: TUI-50 TUI-11 - the dep-subtree expansion (tracked in `expanded`)
    // and structural collapse of buckets (tracked in `collapsed`) are
    // independent sets and must not interfere: an item's dep child can be
    // shown while a sibling source/kind bucket is collapsed, each honoring its
    // own state.
    let review = make_installed_with_deps(
        "skill:review",
        "review",
        "src/a",
        ItemKind::Skill,
        vec!["agent:dev"],
    );
    let dev = make_installed("agent:dev", "dev", "src/a", ItemKind::Agent);
    // A second, unrelated installed item in its own kind bucket to collapse.
    let other = make_installed("rule:style", "style", "src/a", ItemKind::Rule);
    let snap = snap_with(vec![review, dev, other], vec![]);
    let nodes = build_tree(&snap, "", None, None, false, false);

    let flat = flatten_tree(&nodes, &HashSet::new(), &HashSet::new());
    let review_id = flat
        .iter()
        .find(|n| matches!(&n.node, TreeNode::InstalledItem(i) if i.name == "review"))
        .map(|n| n.id.clone())
        .expect("review must be present");
    // Identify the rules kind bucket id to collapse it structurally.
    let rules_bucket_id = flat
        .iter()
        .find(|n| matches!(&n.node, TreeNode::KindBucket { kind, .. } if *kind == ItemKind::Rule))
        .map(|n| n.id.clone())
        .expect("rules bucket must be present");

    let mut expanded = HashSet::new();
    expanded.insert(review_id); // dep-subtree expansion
    let mut collapsed = HashSet::new();
    collapsed.insert(rules_bucket_id); // structural collapse

    let flat_both = flatten_tree(&nodes, &expanded, &collapsed);

    // The dep child appears (expanded honored).
    assert!(
        flat_both
            .iter()
            .any(|n| matches!(&n.node, TreeNode::DepChild(d) if d.key == "agent:dev")),
        "dep child must show even while another bucket is collapsed: {:?}",
        flat_both.iter().map(|n| &n.label).collect::<Vec<_>>()
    );
    // The collapsed rules bucket hides its item (collapsed honored).
    assert!(
        !flat_both
            .iter()
            .any(|n| matches!(&n.node, TreeNode::InstalledItem(i) if i.name == "style")),
        "collapsed rules bucket must hide rule:style: {:?}",
        flat_both.iter().map(|n| &n.label).collect::<Vec<_>>()
    );
    // The rules bucket header itself stays visible.
    assert!(
        flat_both.iter().any(
            |n| matches!(&n.node, TreeNode::KindBucket { kind, .. } if *kind == ItemKind::Rule)
        ),
        "the collapsed bucket header must remain visible"
    );
}

/// A snapshot of skills `c0 .. c{n-1}` where each `c{i}` depends on every
/// earlier one that is at most two steps back, so the number of dependency
/// paths from the last skill grows like Fibonacci. Each is installed and also
/// listed as available, as the real snapshot does.
fn chain_snapshot(n: usize) -> Snapshot {
    let deps = |i: usize| -> Vec<String> {
        (i.saturating_sub(2)..i)
            .map(|j| format!("skill:c{j}"))
            .collect()
    };
    let installed = (0..n)
        .map(|i| SnapshotInstalled {
            deps: deps(i),
            ..make_installed(
                &format!("skill:c{i}"),
                &format!("c{i}"),
                "src/a",
                ItemKind::Skill,
            )
        })
        .collect();
    let available = (0..n)
        .map(|i| SnapshotAvailable {
            deps: deps(i),
            held: Some(Held::Installed),
            ..make_available(
                &format!("skill:c{i}"),
                &format!("c{i}"),
                "src/a",
                ItemKind::Skill,
            )
        })
        .collect();
    snap_with(installed, available)
}

fn count_nodes(nodes: &[Node]) -> usize {
    nodes.iter().map(|n| 1 + count_nodes(&n.children)).sum()
}

fn rows(flat: &[FlatNode]) -> Vec<(String, String, usize, bool, bool)> {
    flat.iter()
        .map(|n| {
            (
                n.id.clone(),
                n.label.clone(),
                n.depth,
                n.expandable,
                n.expanded,
            )
        })
        .collect()
}

#[test]
fn a_long_shared_dependency_chain_builds_only_what_is_expanded() {
    // spec: TUI-88 -- with nothing expanded, each item carries only its
    // direct deps, so the tree is linear in the item count. The full build
    // of the same snapshot has millions of paths.
    let snap = chain_snapshot(40);
    let nodes = build_tree_expanded(&snap, "", None, None, (false, false), &HashSet::new());
    let total = count_nodes(&nodes);
    assert!(
        total < 200,
        "40 items and their direct deps, got {total} nodes"
    );
    let flat = flatten_tree(&nodes, &HashSet::new(), &HashSet::new());
    let last = flat
        .iter()
        .find(|n| n.id == "installed:src/a:skill:c39")
        .expect("the last item is shown");
    assert!(
        last.expandable,
        "a collapsed item with deps stays expandable"
    );
}

#[test]
fn the_expanded_rows_match_a_full_build() {
    // spec: TUI-88 TUI-50 -- building only below expanded nodes shows
    // exactly the rows the full build shows, at every expansion depth.
    let snap = chain_snapshot(8);
    let full = build_tree(&snap, "", None, None, false, false);
    let mut expanded = HashSet::new();
    // Walk down the chain from the last installed item: c7 -> c6 -> c5.
    let mut id = "installed:src/a:skill:c7".to_string();
    // The last one is a shared dependency, which other paths reach as well.
    for next in ["", " > skill:c6", " > skill:c5", " > skill:c3"] {
        id.push_str(next);
        expanded.insert(id.clone());
        let lazy = build_tree_expanded(&snap, "", None, None, (false, false), &expanded);
        assert_eq!(
            rows(&flatten_tree(&lazy, &expanded, &HashSet::new())),
            rows(&flatten_tree(&full, &expanded, &HashSet::new())),
            "rows differ with {expanded:?} expanded"
        );
        assert!(
            flatten_tree(&lazy, &expanded, &HashSet::new())
                .iter()
                .any(|n| n.id == id && n.expanded),
            "no expanded row {id}"
        );
    }
}

#[test]
fn a_dependency_shown_in_several_places_has_a_row_of_its_own_in_each() {
    // spec: TUI-50 - so the cursor stays on the one it is on, and expanding one
    // does not expand the others.
    let snap = chain_snapshot(4);
    let full = build_tree(&snap, "", None, None, false, false);
    let mut every = Vec::new();
    let mut stack: Vec<&Node> = full.iter().collect();
    while let Some(node) = stack.pop() {
        every.push(node.id.clone());
        stack.extend(&node.children);
    }
    let unique: HashSet<&String> = every.iter().collect();
    assert_eq!(unique.len(), every.len(), "{every:?}");

    // c1 is under c3 and under c2 below it; only the first is expanded.
    let top = "installed:src/a:skill:c3";
    let expanded: HashSet<String> = [
        top.to_string(),
        format!("{top} > skill:c2"),
        format!("{top} > skill:c1"),
    ]
    .into();
    let flat = flatten_tree(&full, &expanded, &HashSet::new());
    let c1: Vec<bool> = flat
        .iter()
        .filter(|n| matches!(&n.node, TreeNode::DepChild(d) if d.key == "skill:c1"))
        .map(|n| n.expanded)
        .collect();
    assert_eq!(c1.len(), 2);
    assert_eq!(c1.iter().filter(|e| **e).count(), 1, "{flat:?}");
}

#[test]
fn an_item_in_both_lists_lists_its_deps_once() {
    // spec: TUI-88 -- the installed and available entries of one item must
    // not each contribute its deps, which doubled every level of the tree.
    let snap = chain_snapshot(3);
    let nodes = build_tree(&snap, "", None, None, false, false);
    let mut expanded = HashSet::new();
    expanded.insert("installed:src/a:skill:c2".to_string());
    let flat = flatten_tree(&nodes, &expanded, &HashSet::new());
    let deps: Vec<&str> = flat
        .iter()
        .filter(|n| matches!(n.node, TreeNode::DepChild(_)))
        .map(|n| n.label.as_str())
        .collect();
    assert_eq!(deps, vec!["skill:c0", "skill:c1"]);
}

#[test]
fn a_collapsed_self_dependency_is_marked_as_a_cycle() {
    // spec: TUI-88 DEP-22 -- the direct-dep leaves of a collapsed row mark a
    // back-edge to the row itself, as the full build does.
    let mut item = make_installed("skill:loop", "loop", "src/a", ItemKind::Skill);
    item.deps = vec!["skill:loop".to_string()];
    let snap = snap_with(vec![item], vec![]);
    let lazy = build_tree_expanded(&snap, "", None, None, (false, false), &HashSet::new());
    let full = build_tree(&snap, "", None, None, false, false);
    let mut expanded = HashSet::new();
    expanded.insert("installed:src/a:skill:loop".to_string());
    assert_eq!(
        rows(&flatten_tree(&lazy, &expanded, &HashSet::new())),
        rows(&flatten_tree(&full, &expanded, &HashSet::new())),
    );
}
