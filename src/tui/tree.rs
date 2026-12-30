//! Tree data model for the TUI browse view.
//!
//! Builds the Installed/Available hierarchy from a data snapshot, flattens it
//! to a visible list given expansion state and filters. Search uses
//! `catalog::matches_query` consistent with CLI-85 (TUI-14).
//!
//! Pure: no I/O, no ratatui, no lock.

use std::collections::HashSet;

use crate::discovery::catalog;
use crate::kind::ItemKind;
use crate::resolve::source_matches_glob;
use crate::tui::app::FlatNode;
use crate::tui::data::{Held, Snapshot};

/// A node in the logical tree (before flattening to display rows).
#[derive(Debug, Clone)]
pub enum TreeNode {
    /// The "Installed" group header.
    InstalledGroup,
    /// The "Available" group header.
    AvailableGroup,
    /// A source node under Installed.
    Source(SourceInfo),
    /// A kind-bucket node under a source (e.g. "skills").
    KindBucket { source: String, kind: ItemKind },
    /// A single installed item.
    InstalledItem(InstalledInfo),
    /// A single available (not installed) item.
    AvailableItem(AvailableInfo),
    /// A not-yet-melded source suggested by the registry (TUI-31).
    /// Expanding this node triggers a preview.
    SuggestedSource(SuggestedSourceInfo),
    /// The synthetic "unmanaged" group header (UNM-6): lobe items mind did not
    /// install, distinct from any source.
    UnmanagedGroup,
    /// A single unmanaged lobe item under the unmanaged group (UNM-6).
    UnmanagedItem(UnmanagedInfo),
    /// A dependency child node shown under an expanded item node (TUI-50).
    /// This is a VIEW of the graph, not the item's canonical line.
    // spec: TUI-50
    DepChild(DepChildInfo),
    /// A synthetic call-to-action row shown in place of an empty group (no
    /// sources melded at all, or a search that matched nothing): a leaf with a
    /// message, not selectable for any action (TUI-68).
    // spec: TUI-68
    EmptyState,
}

/// Info for a dependency child node under an expanded item node (TUI-50).
#[derive(Debug, Clone)]
pub struct DepChildInfo {
    /// The `kind:name` key of the dependency.
    pub key: String,
    /// True if this dependency would revisit an ancestor on the current path
    /// (DEP-22 cycle safety): shown with a marker and not expanded again.
    // spec: DEP-22
    pub is_cycle: bool,
}

#[derive(Debug, Clone)]
pub struct SourceInfo {
    pub name: String,
}

#[derive(Debug, Clone)]
pub struct InstalledInfo {
    /// Identity, NOT display: drives action dispatch (learn/forget refs). See
    /// `display_key` below and `SnapshotInstalled::key`'s doc (data.rs) for
    /// why the two are distinct (H1/TUI-75).
    pub key: String,
    /// The sanitized form of `key` (TUI-75): the only reading a confirm-modal
    /// description or dependents list may render.
    // spec: TUI-75
    pub display_key: String,
    pub name: String,
    pub source: String,
    pub kind: ItemKind,
    pub commit: String,
    pub description: Option<String>,
    /// Whether `upgrade` would act on this item (hash drift or rename); mirrors
    /// the CLI's CLI-75 outdated marker. Drives the drift glyph on the row and
    /// in the item details dialog (TUI-63).
    // spec: TUI-63
    pub stale: bool,
}

impl InstalledInfo {
    /// What the item's row starts with, before its description.
    pub fn heading(&self) -> String {
        format!("{} [{}]", self.name, crate::commands::short(&self.commit))
    }
}

#[derive(Debug, Clone)]
pub struct AvailableInfo {
    /// Identity, NOT display: see the identical note on `InstalledInfo::key`.
    pub key: String,
    /// The sanitized form of `key` (TUI-75); see `InstalledInfo::display_key`.
    // spec: TUI-75
    pub display_key: String,
    pub name: String,
    pub source: String,
    pub kind: ItemKind,
    pub description: Option<String>,
    /// The source of the item installed under this one's name, which keeps this
    /// one from being installed.
    // spec: TUI-94
    pub name_taken_by: Option<String>,
}

/// Info about a single unmanaged lobe item (UNM-6). `key` is the `kind:name`
/// form so the forget action resolves it via the same ref path as a managed
/// item (UNM-4).
#[derive(Debug, Clone)]
pub struct UnmanagedInfo {
    /// Identity, NOT display: see the identical note on `InstalledInfo::key`.
    /// UNMANAGED names in particular carry NO validation gate equivalent to
    /// DSC-96's catalog-scan rejection (H1/TUI-75) -- they come straight off
    /// the filesystem.
    pub key: String,
    /// The sanitized form of `key` (TUI-75); see `InstalledInfo::display_key`.
    // spec: TUI-75
    pub display_key: String,
    pub name: String,
    pub kind: ItemKind,
}

/// Info about a not-yet-melded suggested source (TUI-31).
#[derive(Debug, Clone)]
pub struct SuggestedSourceInfo {
    /// The meld that registers it, which is also what a preview reads.
    pub meld: crate::cli::MeldArgs,
    /// Display name.
    pub name: String,
}

/// A node in the tree with its children.
#[derive(Debug, Clone)]
pub struct Node {
    pub id: String,
    pub label: String,
    pub node: TreeNode,
    pub children: Vec<Node>,
}

/// Build the dependency subtree children for an item node (TUI-50).
///
/// `parent_id` is the id of the row the children go under, and `item_key` the
/// `kind:name` key of the item it shows.
/// `dep_keys` is the item's list of direct dependency keys.
/// `all_deps` maps every known item key to its direct dep keys (from the snapshot).
/// `ancestors` is the set of keys on the current path from the tree root to this
/// item, used for DEP-22 cycle detection: a dep that appears in `ancestors` is
/// shown as a back-edge marker (`(cycle)`) and not expanded again.
///
/// `expanded` limits the build to what can be shown (TUI-88): a dependency row
/// whose id it lacks gets only its direct dependencies, as leaves. `None` builds
/// every level.
///
/// Returns a Vec of child Nodes representing the dependency subtree view.
// spec: TUI-50 TUI-88 DEP-22
fn build_dep_children(
    parent_id: &str,
    item_key: &str,
    dep_keys: &[String],
    all_deps: &std::collections::HashMap<String, Vec<String>>,
    ancestors: &mut Vec<String>,
    expanded: Option<&HashSet<String>>,
) -> Vec<Node> {
    ancestors.push(item_key.to_string());
    let mut children = Vec::new();
    for dep_key in dep_keys {
        let is_cycle = ancestors.contains(dep_key);
        let node_id = dep_node_id(parent_id, dep_key);
        // Build grandchildren only for non-cycle deps that have their own deps.
        let grandchildren = match all_deps.get(dep_key) {
            Some(grandchild_deps) if !is_cycle && !grandchild_deps.is_empty() => {
                if expanded.is_none_or(|e| e.contains(&node_id)) {
                    build_dep_children(
                        &node_id,
                        dep_key,
                        grandchild_deps,
                        all_deps,
                        ancestors,
                        expanded,
                    )
                } else {
                    dep_leaves(&node_id, dep_key, grandchild_deps, ancestors)
                }
            }
            _ => Vec::new(),
        };
        children.push(dep_node(node_id, dep_key, is_cycle, grandchildren));
    }
    ancestors.pop();
    children
}

/// An item's dependency children for its tree node: the full subtree when the
/// node is expanded (or `expanded` is `None`), else its direct dependencies as
/// leaves, which is enough to show it as expandable (TUI-88).
// spec: TUI-50 TUI-88
fn item_dep_children(
    node_id: &str,
    item_key: &str,
    dep_keys: &[String],
    all_deps: &std::collections::HashMap<String, Vec<String>>,
    expanded: Option<&HashSet<String>>,
) -> Vec<Node> {
    let mut ancestors = Vec::new();
    if dep_keys.is_empty() {
        Vec::new()
    } else if expanded.is_none_or(|e| e.contains(node_id)) {
        build_dep_children(
            node_id,
            item_key,
            dep_keys,
            all_deps,
            &mut ancestors,
            expanded,
        )
    } else {
        dep_leaves(node_id, item_key, dep_keys, &ancestors)
    }
}

/// `item_key`'s direct dependency rows with no children of their own, for a
/// row that is not expanded (TUI-88).
fn dep_leaves(
    parent_id: &str,
    item_key: &str,
    dep_keys: &[String],
    ancestors: &[String],
) -> Vec<Node> {
    dep_keys
        .iter()
        .map(|dep_key| {
            let is_cycle = dep_key == item_key || ancestors.contains(dep_key);
            let id = dep_node_id(parent_id, dep_key);
            dep_node(id, dep_key, is_cycle, Vec::new())
        })
        .collect()
}

/// The id of `dep_key`'s row under the row `parent_id`. It holds the whole path,
/// so a dependency that shows in several places has a row of its own in each,
/// to select and to expand.
fn dep_node_id(parent_id: &str, dep_key: &str) -> String {
    format!("{parent_id} > {dep_key}")
}

fn dep_node(id: String, dep_key: &str, is_cycle: bool, children: Vec<Node>) -> Node {
    let label = if is_cycle {
        format!("{} (cycle)", dep_key)
    } else {
        dep_key.to_string()
    };
    Node {
        id,
        label,
        node: TreeNode::DepChild(DepChildInfo {
            key: dep_key.to_string(),
            is_cycle,
        }),
        children,
    }
}

/// Build the full tree from a snapshot, applying kind/source filters and the
/// installed_collapsed / available_collapsed state.
///
/// The search filter is applied at the item level: a source or kind bucket is
/// included if at least one of its items matches. This mirrors how `probe` works:
/// the group headers are always visible, but their contents are filtered.
///
/// Every dependency subtree is built to its full depth, which is exponential in
/// the depth of shared dependency chains, so only tests use it; the TUI uses
/// [`build_tree_expanded`].
// spec: TUI-10 TUI-11 TUI-12 TUI-13 TUI-14
#[cfg(test)]
pub fn build_tree(
    snap: &Snapshot,
    search: &str,
    kind_filter: Option<ItemKind>,
    source_filter: Option<&str>,
    installed_collapsed: bool,
    available_collapsed: bool,
) -> Vec<Node> {
    build_tree_with(
        snap,
        search,
        kind_filter,
        source_filter,
        (installed_collapsed, available_collapsed),
        None,
    )
}

/// [`build_tree`], building dependency subtrees only below the nodes in
/// `expanded` (TUI-88).
// spec: TUI-10 TUI-11 TUI-12 TUI-13 TUI-14 TUI-88
pub fn build_tree_expanded(
    snap: &Snapshot,
    search: &str,
    kind_filter: Option<ItemKind>,
    source_filter: Option<&str>,
    (installed_collapsed, available_collapsed): (bool, bool),
    expanded: &HashSet<String>,
) -> Vec<Node> {
    build_tree_with(
        snap,
        search,
        kind_filter,
        source_filter,
        (installed_collapsed, available_collapsed),
        Some(expanded),
    )
}

fn build_tree_with(
    snap: &Snapshot,
    search: &str,
    kind_filter: Option<ItemKind>,
    source_filter: Option<&str>,
    (installed_collapsed, available_collapsed): (bool, bool),
    expanded: Option<&HashSet<String>>,
) -> Vec<Node> {
    // Build a combined dep-key map from all installed and available items so
    // dep children can recursively expand regardless of which group they live in.
    // An installed item is in both lists; its deps are taken once (TUI-88).
    // spec: TUI-50 TUI-88
    let mut all_deps: std::collections::HashMap<String, Vec<String>> =
        std::collections::HashMap::new();
    let installed_deps = snap.installed.iter().map(|it| (&it.key, &it.deps));
    let available_deps = snap.available.iter().map(|it| (&it.key, &it.deps));
    for (key, deps) in installed_deps.chain(available_deps) {
        let merged = all_deps.entry(key.clone()).or_default();
        for dep in deps {
            if !merged.contains(dep) {
                merged.push(dep.clone());
            }
        }
    }

    let mut roots = Vec::new();

    // --- Installed group ---
    // spec: TUI-10 TUI-12
    let installed_node = build_installed_group(
        snap,
        search,
        kind_filter,
        source_filter,
        &all_deps,
        expanded,
    );
    let installed_count = count_items(&installed_node.children);
    let installed_label = if installed_collapsed {
        "Installed (collapsed)".to_string()
    } else {
        format!("Installed ({installed_count})")
    };
    roots.push(Node {
        id: "group:installed".to_string(),
        label: installed_label,
        children: if installed_collapsed {
            vec![]
        } else {
            installed_node.children
        },
        node: TreeNode::InstalledGroup,
    });

    // --- Available group ---
    // spec: TUI-10 TUI-13
    let available_node = build_available_group(
        snap,
        search,
        kind_filter,
        source_filter,
        &all_deps,
        expanded,
    );
    let available_count = count_items(&available_node.children);
    let available_label = if available_collapsed {
        "Available (collapsed)".to_string()
    } else {
        format!("Available ({available_count})")
    };
    roots.push(Node {
        id: "group:available".to_string(),
        label: available_label,
        children: if available_collapsed {
            vec![]
        } else {
            available_node.children
        },
        node: TreeNode::AvailableGroup,
    });

    // --- Unmanaged group (UNM-6) ---
    // Built only when there are unmanaged items to show after filtering, so the
    // group is absent (not an empty header) on the common all-managed home. It
    // is auto-expanded and collapses via the `collapsed` set like a Source node.
    // spec: UNM-6
    let unmanaged_children = build_unmanaged_children(snap, search, kind_filter, source_filter);
    if !unmanaged_children.is_empty() {
        roots.push(Node {
            id: "group:unmanaged".to_string(),
            label: format!("Unmanaged ({})", unmanaged_children.len()),
            node: TreeNode::UnmanagedGroup,
            children: unmanaged_children,
        });
    }

    roots
}

fn count_items(children: &[Node]) -> usize {
    let mut n = 0;
    for c in children {
        match &c.node {
            TreeNode::InstalledItem(_)
            | TreeNode::AvailableItem(_)
            | TreeNode::UnmanagedItem(_) => n += 1,
            _ => n += count_items(&c.children),
        }
    }
    n
}

/// Build the Installed subtree.
// spec: TUI-12
fn build_installed_group(
    snap: &Snapshot,
    search: &str,
    kind_filter: Option<ItemKind>,
    source_filter: Option<&str>,
    all_deps: &std::collections::HashMap<String, Vec<String>>,
    expanded: Option<&HashSet<String>>,
) -> Node {
    // Group installed items by source -> kind.
    let mut by_source: std::collections::BTreeMap<
        String,
        Vec<&crate::tui::data::SnapshotInstalled>,
    > = std::collections::BTreeMap::new();
    for item in &snap.installed {
        if kind_filter.is_some_and(|kf| item.kind != kf) {
            continue;
        }
        if source_filter.is_some_and(|sf| !source_matches_glob(&item.source, sf)) {
            continue;
        }
        if !item_matches_search_installed(item, search) {
            continue;
        }
        by_source.entry(item.source.clone()).or_default().push(item);
    }

    let mut source_nodes = Vec::new();
    for (src_name, items) in &by_source {
        let mut kind_map: std::collections::BTreeMap<
            ItemKind,
            Vec<&&crate::tui::data::SnapshotInstalled>,
        > = std::collections::BTreeMap::new();
        for item in items {
            kind_map.entry(item.kind).or_default().push(item);
        }

        let mut kind_nodes = Vec::new();
        for (kind, kind_items) in &kind_map {
            let item_nodes: Vec<Node> = kind_items
                .iter()
                .map(|it| {
                    // Build dep children for TUI-50 (cycle-safe via ancestors path).
                    // spec: TUI-50 TUI-88
                    let id = format!("installed:{}:{}", src_name, it.key);
                    let dep_children =
                        item_dep_children(&id, &it.key, &it.deps, all_deps, expanded);
                    let info = InstalledInfo {
                        key: it.key.clone(),
                        display_key: it.display_key.clone(),
                        name: it.name.clone(),
                        source: it.source.clone(),
                        kind: it.kind,
                        commit: it.commit.clone(),
                        description: it.description.clone(),
                        stale: it.stale,
                    };
                    let description = it
                        .description
                        .as_deref()
                        .map(|d| format!(" - {}", truncate(d, 50)));
                    Node {
                        id,
                        label: info.heading() + &description.unwrap_or_default(),
                        node: TreeNode::InstalledItem(info),
                        children: dep_children,
                    }
                })
                .collect();
            kind_nodes.push(Node {
                id: format!("installed-kind:{}:{}", src_name, kind.as_str()),
                label: format!("{} ({})", kind.as_str(), item_nodes.len()),
                node: TreeNode::KindBucket {
                    source: src_name.clone(),
                    kind: *kind,
                },
                children: item_nodes,
            });
        }

        source_nodes.push(Node {
            id: format!("installed-source:{}", src_name),
            label: src_name.clone(),
            node: TreeNode::Source(SourceInfo {
                name: src_name.clone(),
            }),
            children: kind_nodes,
        });
    }

    // spec: TUI-68 - an empty Installed group gets a call-to-action row instead
    // of a bare, unexplained blank list: the "no sources melded" case matches
    // the CLI's own wording (CLI-187); the search-miss case is deliberately
    // group-scoped (see `empty_state_row`'s doc), not CLI-187's global text.
    // A legitimately empty group (sources melded, nothing installed yet, no
    // active filter) gets no synthetic row: it is Available, not a
    // broken/misconfigured state.
    if source_nodes.is_empty()
        && let Some(node) = empty_state_row(
            "installed",
            search,
            filter_flags(kind_filter, source_filter),
            snap.source_names.is_empty(),
        )
    {
        source_nodes.push(node);
    }

    Node {
        id: "group:installed".to_string(),
        label: "Installed".to_string(),
        node: TreeNode::InstalledGroup,
        children: source_nodes,
    }
}

/// The `probe` flags that set the active filters, `None` without any.
// spec: TUI-96
pub fn filter_flags(kind: Option<ItemKind>, source: Option<&str>) -> Option<String> {
    let kind = kind.map(|k| format!("--kind {k}"));
    let source = source.map(|s| format!("--source {s}"));
    let flags: Vec<String> = kind.into_iter().chain(source).collect();
    (!flags.is_empty()).then(|| flags.join(" "))
}

/// Build the call-to-action row for an empty group (TUI-68), or `None` for a
/// legitimately empty group that needs no explanation (sources melded,
/// nothing matched by name because there's simply nothing there yet, no
/// active search). Shared by Installed and Available so the wording, the node
/// id, and the CLI-187 text the "no sources melded" case mirrors all stay in
/// exactly one place -- taking a single `group` value in rather than having
/// two separate helpers each independently derive their own string from it
/// (L19: those two could disagree if a call site passed a different literal
/// to each). `group` also scopes the search-miss wording ("no installed items
/// match ..." vs "no available items match ..."; TUI-68) so an empty
/// Installed group does not claim a global "no items match" while matches sit
/// in Available, and vice versa -- a deliberate divergence from CLI-187's
/// ungrouped `no items match '{q}'`, since the CLI's plain listing has no
/// separate groups to scope by.
fn empty_state_row(
    group: &str,
    search: &str,
    filters: Option<String>,
    no_sources_melded: bool,
) -> Option<Node> {
    let message = if !search.is_empty() {
        // spec: TUI-68 -- group-scoped, deliberately distinct from the CLI's
        // ungrouped `no items match '{q}'` (CLI-187).
        let with = filters.map(|f| format!(" with {f}")).unwrap_or_default();
        format!("no {group} items match '{search}'{with}")
    } else if no_sources_melded {
        // spec: CLI-187 (commands/ `no sources melded; run ...`)
        "no sources melded; run `mind meld <owner/repo>` to add one".to_string()
    } else {
        // spec: TUI-96
        format!("no {group} items match {}", filters?)
    };
    Some(Node {
        // Non-expandable, carries no actions (`node_actions` has no arm for
        // `EmptyState`, so it returns none via its default case), and never
        // collides with a real node id (`empty:<group>` is not a namespace
        // any item/source/kind id uses).
        id: format!("empty:{group}"),
        label: message,
        node: TreeNode::EmptyState,
        children: vec![],
    })
}

/// The items the Available group shows under this search and these filters.
// spec: TUI-13 TUI-14 TUI-20
pub fn shown_available<'a>(
    snap: &'a Snapshot,
    search: &'a str,
    kind_filter: Option<ItemKind>,
    source_filter: Option<&'a str>,
) -> impl Iterator<Item = &'a crate::tui::data::SnapshotAvailable> {
    snap.available.iter().filter(move |item| {
        item.held != Some(Held::Installed)
            && kind_filter.is_none_or(|kf| item.kind == kf)
            && source_filter.is_none_or(|sf| source_matches_glob(&item.source, sf))
            && item_matches_search_available(item, search)
    })
}

/// Build the Available subtree, without the items that are installed.
/// Also appends TUI-31 suggested sources as collapsed leaf nodes.
// spec: TUI-13 TUI-14 TUI-31
fn build_available_group(
    snap: &Snapshot,
    search: &str,
    kind_filter: Option<ItemKind>,
    source_filter: Option<&str>,
    all_deps: &std::collections::HashMap<String, Vec<String>>,
    expanded: Option<&HashSet<String>>,
) -> Node {
    let mut by_source: std::collections::BTreeMap<
        String,
        Vec<&crate::tui::data::SnapshotAvailable>,
    > = std::collections::BTreeMap::new();

    for item in shown_available(snap, search, kind_filter, source_filter) {
        by_source.entry(item.source.clone()).or_default().push(item);
    }

    let mut source_nodes = Vec::new();
    for (src_name, items) in &by_source {
        let mut kind_map: std::collections::BTreeMap<
            ItemKind,
            Vec<&&crate::tui::data::SnapshotAvailable>,
        > = std::collections::BTreeMap::new();
        for item in items {
            kind_map.entry(item.kind).or_default().push(item);
        }

        let mut kind_nodes = Vec::new();
        for (kind, kind_items) in &kind_map {
            let item_nodes: Vec<Node> = kind_items
                .iter()
                .map(|it| {
                    // Build dep children for TUI-50.
                    // spec: TUI-50 TUI-88
                    let id = format!("available:{}:{}", src_name, it.key);
                    let dep_children =
                        item_dep_children(&id, &it.key, &it.deps, all_deps, expanded);
                    // spec: TUI-94
                    let name_taken_by = match &it.held {
                        Some(Held::NameTaken(holder)) => Some(holder.clone()),
                        _ => None,
                    };
                    let taken = name_taken_by
                        .as_ref()
                        .map(|holder| format!(" [name taken by {holder}]"));
                    Node {
                        id,
                        label: format!(
                            "{}{}{}",
                            it.name,
                            taken.unwrap_or_default(),
                            it.description
                                .as_deref()
                                .map(|d| format!(" - {}", truncate(d, 50)))
                                .unwrap_or_default()
                        ),
                        node: TreeNode::AvailableItem(AvailableInfo {
                            key: it.key.clone(),
                            display_key: it.display_key.clone(),
                            name: it.name.clone(),
                            source: it.source.clone(),
                            kind: it.kind,
                            description: it.description.clone(),
                            name_taken_by,
                        }),
                        children: dep_children,
                    }
                })
                .collect();
            kind_nodes.push(Node {
                id: format!("available-kind:{}:{}", src_name, kind.as_str()),
                label: format!("{} ({})", kind.as_str(), item_nodes.len()),
                node: TreeNode::KindBucket {
                    source: src_name.clone(),
                    kind: *kind,
                },
                children: item_nodes,
            });
        }

        source_nodes.push(Node {
            id: format!("available-source:{}", src_name),
            label: src_name.clone(),
            node: TreeNode::Source(SourceInfo {
                name: src_name.clone(),
            }),
            children: kind_nodes,
        });
    }

    // spec: TUI-89 - a source that could not be scanned offers nothing to match
    // a search or a kind; its row says why, and carries the source's actions.
    for (src_name, error) in &snap.source_errors {
        if !search.is_empty()
            || kind_filter.is_some()
            || source_filter.is_some_and(|sf| !source_matches_glob(src_name, sf))
        {
            continue;
        }
        source_nodes.push(Node {
            id: format!("available-source:{src_name}"),
            label: format!("{src_name} [could not be scanned]"),
            node: TreeNode::Source(SourceInfo {
                name: src_name.clone(),
            }),
            children: vec![Node {
                id: format!("scan-error:{src_name}"),
                label: error.clone(),
                node: TreeNode::EmptyState,
                children: vec![],
            }],
        });
    }

    // Append suggested not-yet-melded sources (TUI-31). The search and the
    // source filter apply to the suggestion's name. The kind filter does not,
    // since only a preview says what kinds it has.
    // spec: TUI-31
    for sug in &snap.suggestions {
        if !search.is_empty() && !sug.name.to_lowercase().contains(&search.to_lowercase()) {
            continue;
        }
        if source_filter.is_some_and(|sf| !source_matches_glob(&sug.name, sf)) {
            continue;
        }
        source_nodes.push(Node {
            id: format!("suggested:{}", sug.name),
            label: format!("{} [suggested]", sug.name),
            node: TreeNode::SuggestedSource(SuggestedSourceInfo {
                meld: sug.meld.clone(),
                name: sug.name.clone(),
            }),
            // No children yet: expanding triggers a preview (handled in event loop).
            children: vec![],
        });
    }

    // spec: TUI-68 - same call-to-action treatment as Installed, applied after
    // suggested sources are appended (an empty group means no catalog items AND
    // no suggestions matched/exist).
    if source_nodes.is_empty()
        && let Some(node) = empty_state_row(
            "available",
            search,
            filter_flags(kind_filter, source_filter),
            snap.source_names.is_empty(),
        )
    {
        source_nodes.push(node);
    }

    Node {
        id: "group:available".to_string(),
        label: "Available".to_string(),
        node: TreeNode::AvailableGroup,
        children: source_nodes,
    }
}

/// Build the leaf nodes under the unmanaged group (UNM-6): one row per
/// unmanaged lobe item, sorted by `(kind, name)` as the snapshot already is.
/// `--kind` filters; a `--source` filter excludes every unmanaged item (they
/// have no source, per UNM-3); search matches the item name (CLI-85: unmanaged
/// items carry no description, so name is all there is to match).
// spec: UNM-6
fn build_unmanaged_children(
    snap: &Snapshot,
    search: &str,
    kind_filter: Option<ItemKind>,
    source_filter: Option<&str>,
) -> Vec<Node> {
    // A source filter excludes unmanaged items entirely (UNM-3).
    if source_filter.is_some() {
        return Vec::new();
    }
    let needle = search.to_lowercase();
    snap.unmanaged
        .iter()
        .filter(|it| kind_filter.is_none_or(|kf| it.kind == kf))
        .filter(|it| needle.is_empty() || it.name.to_lowercase().contains(&needle))
        .map(|it| Node {
            id: format!("unmanaged:{}", it.key),
            label: format!("{} [{}] (unmanaged)", it.name, it.kind.as_str()),
            node: TreeNode::UnmanagedItem(UnmanagedInfo {
                key: it.key.clone(),
                display_key: it.display_key.clone(),
                name: it.name.clone(),
                kind: it.kind,
            }),
            children: vec![],
        })
        .collect()
}

/// True if an installed item matches the search query.
/// Delegates to `catalog::matches_query` (CLI-85 / TUI-14) so both installed
/// and available search share one source of truth.
// spec: TUI-14 CLI-85
fn item_matches_search_installed(item: &crate::tui::data::SnapshotInstalled, search: &str) -> bool {
    if search.is_empty() {
        return true;
    }
    // Build a temporary CatalogItem to reuse catalog::matches_query exactly,
    // mirroring item_matches_search_available. The installed name is already the
    // effective (possibly prefixed) name, so prefix is None to avoid
    // double-prefixing via effective_name().
    let fake = catalog::CatalogItem {
        kind: item.kind,
        name: item.name.clone(),
        source: item.source.clone(),
        plugin: None,
        prefix: None,
        path: std::path::PathBuf::new(),
        description: item.description.clone(),
        // spec: WF-51 -- `None` because there is nothing to carry: an
        // installed row is MANIFEST-derived, and the manifest never records
        // `whenToUse` (`install/` stores `item.description`), so
        // `item.description` here is the bare description and an installed
        // workflow is searchable by that alone. (The `available` twin below
        // is catalog-derived and differs -- see its note.)
        when_to_use: None,
        link_rel: None,
        bin: None,
        build: None,
        requires: Vec::new(),
        ignore: None,
        expand: Vec::new(),
        hooks: Vec::new(),
    };
    catalog::matches_query(&fake, search)
}

/// True if an available item matches the search query.
/// Mirrors `catalog::matches_query` (CLI-85 / TUI-14).
// spec: TUI-14
fn item_matches_search_available(item: &crate::tui::data::SnapshotAvailable, search: &str) -> bool {
    if search.is_empty() {
        return true;
    }
    // Build a temporary CatalogItem to reuse catalog::matches_query exactly.
    // This ensures TUI-14's "consistent with CLI-85" requirement by literally
    // calling the same function (avoiding duplicated logic).
    let fake = catalog::CatalogItem {
        kind: item.kind,
        name: item.name.clone(),
        source: item.source.clone(),
        plugin: None,
        prefix: None,
        path: item.path.clone(),
        description: item.description.clone(),
        // spec: WF-51 -- `None`, not a dropped field: `item.description`
        // already holds `SnapshotAvailable`'s composed "desc - whenToUse"
        // string for a workflow (data.rs reads it via
        // `CatalogItem::display_description`), so carrying `whenToUse` here
        // too would make `matches_query`'s own `display_description()` call
        // below join it a second time. See
        // `search_does_not_match_across_a_doubled_workflow_description`.
        when_to_use: None,
        link_rel: None,
        bin: None,
        build: None,
        requires: Vec::new(),
        ignore: None,
        expand: Vec::new(),
        hooks: Vec::new(),
    };
    catalog::matches_query(&fake, search)
}

/// Returns true for structural nodes that are auto-expanded by default
/// (InstalledGroup, AvailableGroup, Source, KindBucket). These nodes use the
/// `collapsed` set to opt-out of expansion, rather than requiring an explicit
/// `expanded` entry to opt-in.
// spec: TUI-11
pub fn is_auto_expanded(node: &TreeNode) -> bool {
    matches!(
        node,
        TreeNode::InstalledGroup
            | TreeNode::AvailableGroup
            | TreeNode::UnmanagedGroup
            | TreeNode::Source(_)
            | TreeNode::KindBucket { .. }
    )
}

/// Flatten the tree into a displayable list, respecting expansion state.
/// A group header is always shown. A node's children are shown only if the
/// node is expanded. Auto-expanded nodes (Source, KindBucket, group headers)
/// use the `collapsed` set to track user-initiated collapses; non-auto nodes
/// (InstalledItem, AvailableItem, SuggestedSource children) require explicit
/// membership in `expanded` to show children.
// spec: TUI-10 TUI-11
pub fn flatten_tree(
    nodes: &[Node],
    expanded: &HashSet<String>,
    collapsed: &HashSet<String>,
) -> Vec<FlatNode> {
    let mut out = Vec::new();
    for node in nodes {
        flatten_node(node, 0, expanded, collapsed, &mut out);
    }
    out
}

fn flatten_node(
    node: &Node,
    depth: usize,
    expanded: &HashSet<String>,
    collapsed: &HashSet<String>,
    out: &mut Vec<FlatNode>,
) {
    // Auto-expanded nodes (group headers, source nodes, kind-buckets) are
    // visible by default and collapsed only when their ID is in `collapsed`.
    // Item-detail nodes (InstalledItem / AvailableItem) require explicit
    // membership in `expanded` to reveal children.
    let is_exp = if is_auto_expanded(&node.node) {
        !collapsed.contains(&node.id)
    } else {
        expanded.contains(&node.id)
    };
    let expandable = !node.children.is_empty();
    out.push(FlatNode {
        id: node.id.clone(),
        label: node.label.clone(),
        depth,
        expandable,
        expanded: is_exp,
        node: node.node.clone(),
    });
    if is_exp {
        for child in &node.children {
            flatten_node(child, depth + 1, expanded, collapsed, out);
        }
    }
}

/// Truncate `s` to at most `max` chars, appending an ASCII `...` ellipsis when
/// it was cut (TUI-67): a bare cut with no marker looks like the description
/// just ends there, rather than signaling more text exists. Untruncated input
/// is returned unchanged (no ellipsis added when nothing was cut). ASCII, not
/// the Unicode "..." character: this module builds the tree independent of
/// any I/O or terminal-capability context (it stays pure and testable without
/// a Frame), so it cannot consult TUI-65's unicode-capability gate the way
/// render.rs's own glyphs do -- ASCII is always safe here.
// spec: TUI-67
fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        // Find the byte offset of the max-th char, leaving room for the
        // ellipsis itself when max is small enough that it would otherwise
        // dominate the budget.
        let budget = max.saturating_sub(3).max(1);
        let idx = s
            .char_indices()
            .nth(budget)
            .map(|(i, _)| i)
            .unwrap_or(s.len());
        format!("{}...", &s[..idx])
    }
}

#[cfg(test)]
mod tests;
