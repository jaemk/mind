//! Within-source dependency resolution (DEP-1..50) and installed-item
//! dependency graph (DEP-60/61/62/63).
//!
//! An item's dependencies are the siblings it names with `{{ns:name}}` tokens
//! (DEP-1, via [`crate::namespace::referenced_names`]). For a *partial* selection
//! of a source's items, [`resolve`] computes the transitive closure of those
//! references so a partial `learn` installs a working set rather than a dangling
//! one. The result is stored once (DEP-21) and exposed two ways: a display tree
//! ([`Resolution::render_tree`]) and a dependency-first install order
//! ([`Resolution::install_order`]).
//!
//! [`InstalledGraph`] provides the graph over **installed** items only (no
//! DEP-10 gating): it powers `forget`'s dependent-warning (DEP-60), `recall
//! --tree` (DEP-61), `probe --json`'s adjacency field (DEP-62), and `recall
//! --tree --json` structured output (DEP-63). Build it with [`installed_graph`]
//! and query it via [`InstalledGraph::dependents`], [`InstalledGraph::render_forest`],
//! [`InstalledGraph::render_subtree`], [`InstalledGraph::forest_nodes`], and
//! [`InstalledGraph::subtree_node`].
//!
//! This module is pure: it reads each item's text through an injected closure so
//! it can be unit-tested with synthetic content (no filesystem).
//!

use std::collections::{HashMap, HashSet};

use serde::Serialize;

use crate::discovery::catalog::CatalogItem;
use crate::namespace;

// ---------------------------------------------------------------------------
// Shared edge primitive
// ---------------------------------------------------------------------------

/// Build a `(source, bare_name) -> [indices]` lookup over `items`.
fn make_by_name(items: &[CatalogItem]) -> HashMap<(&str, &str), Vec<usize>> {
    let mut by_name: HashMap<(&str, &str), Vec<usize>> = HashMap::new();
    for (i, item) in items.iter().enumerate() {
        by_name
            .entry((item.source.as_str(), item.name.as_str()))
            .or_default()
            .push(i);
    }
    by_name
}

/// Compute the direct dependency node indices of `items[node]` within its own
/// source. The result is the union of:
///
/// - indices referenced by `{{ns:name}}` tokens in `text` (DEP-1),
/// - indices from the item's `requires` frontmatter entries (DEP-4), with
///   source-qualified entries skipped and kind narrowed when specified (DEP-5).
///
/// Self-edges are always skipped. The returned slice is in stable discovery
/// order, deduped.
///
/// `by_name` must have been built by [`make_by_name`] over the same `items`.
fn item_edges(
    node: usize,
    items: &[CatalogItem],
    by_name: &HashMap<(&str, &str), Vec<usize>>,
    text: &str,
) -> Vec<usize> {
    let item = &items[node];
    let mut out: Vec<usize> = Vec::new();

    // DEP-1: edges from {{ns:name}} tokens in the item's text.
    for name in namespace::referenced_names(text) {
        if let Some(matches) = by_name.get(&(item.source.as_str(), name.as_str())) {
            for &m in matches {
                // DEP-2: intra-source guaranteed by the (source, name) key.
                // Skip self-reference so it never forms a trivial loop.
                if m != node && !out.contains(&m) {
                    out.push(m);
                }
            }
        }
    }

    // DEP-8: edges from path tokens. Each narrows to one kind
    // (`{{tools:}}`, `{{resources:}}`, a qualified `{{path:kind:name}}`) or,
    // for a bare `{{path:name}}`, names whichever single sibling matches. A
    // bare name matching several kinds forms no edge: install rejects it as
    // ambiguous (TOOL-18), so it can never reach the installed graph.
    // `{{ns:}}` tokens are skipped here; they fan out across kinds above.
    for r in namespace::sibling_reference_tokens(text) {
        if r.token.starts_with("{{ns:") {
            continue;
        }
        let Some(matches) = by_name.get(&(item.source.as_str(), r.name.as_str())) else {
            continue;
        };
        let hits: Vec<usize> = matches
            .iter()
            .copied()
            .filter(|&m| r.kind.is_none_or(|k| items[m].kind == k))
            .collect();
        if r.kind.is_none() && hits.len() > 1 {
            continue;
        }
        for m in hits {
            if m != node && !out.contains(&m) {
                out.push(m);
            }
        }
    }

    // DEP-4: union with explicit `requires` frontmatter entries. Source-
    // qualified entries (`owner/repo#name`) are skipped here; they are
    // rejected at install/review (DEP-5/6) but do not contribute edges in
    // the pure resolver.
    //
    // DEP-6: a bare `requires` name that matches more than one kind is
    // ambiguous and is rejected as `BadReference` at install time (see
    // install.rs `matches.len() > 1 && r.kind.is_none()`). The resolver
    // must not fan out to all matching kinds for requires entries: an
    // ambiguous bare name emits NO edge here, consistent with the install
    // guard that prevents such an item from ever reaching the installed
    // graph. Only `{{ns:name}}` tokens legitimately match all kinds (DEP-3).
    for entry in &item.requires {
        let Ok(r) = crate::resolve::parse_item_ref(entry) else {
            continue;
        };
        if r.source.is_some() {
            // Source-qualified: reject per DEP-5 (no cross-source edges).
            continue;
        }
        // Resolve against siblings in the same source, narrowing by kind
        // when a kind prefix was supplied (DEP-5).
        if let Some(matches) = by_name.get(&(item.source.as_str(), r.name.as_str())) {
            // DEP-6: a bare name (no kind prefix) matching more than one
            // sibling is ambiguous -- skip it entirely. Install would have
            // already rejected such an item, so this branch is dead for
            // any item that actually reached the installed graph; emitting
            // phantom multi-kind edges here would be incorrect.
            if r.kind.is_none() && matches.len() > 1 {
                continue;
            }
            for &m in matches {
                let candidate = &items[m];
                // Narrow by kind if the ref specifies one (DEP-5).
                if r.kind.is_some_and(|k| candidate.kind != k) {
                    continue;
                }
                if m != node && !out.contains(&m) {
                    out.push(m);
                }
            }
        }
    }

    out
}

/// Every node reachable from `roots` along dependency edges (DEP-1, DEP-4,
/// DEP-8), excluding a root unless another reached node depends on it.
///
/// This is the RES-3 test of whether a convention resource is referenced: the
/// catalog passes every item that is not a convention resource as a root, so
/// a resource is kept when some item depends on it, directly or through
/// another kept resource. Only reached nodes are expanded, so a resource that
/// nothing references contributes no edges of its own.
///
/// `read` returns an item's token-expanding text, as for [`resolve`].
pub(crate) fn reachable(
    items: &[CatalogItem],
    roots: &[usize],
    read: impl Fn(&CatalogItem) -> String,
) -> HashSet<usize> {
    let by_name = make_by_name(items);
    let mut reached: HashSet<usize> = HashSet::new();
    let mut expanded: HashSet<usize> = HashSet::new();
    let mut work: Vec<usize> = roots.to_vec();
    while let Some(node) = work.pop() {
        if !expanded.insert(node) {
            continue;
        }
        for dep in item_edges(node, items, &by_name, &read(&items[node])) {
            if reached.insert(dep) {
                work.push(dep);
            }
        }
    }
    reached
}

/// Return the `kind:effective_name` keys of `item`'s direct dependencies
/// (within its own source), in stable discovery order, deduped.
///
/// The dependency set is the union of `{{ns:name}}` token references (DEP-1)
/// and `requires` frontmatter entries (DEP-4), with source-qualified entries
/// skipped and kind narrowed when the entry is `kind:name` (DEP-5).
///
/// `items` is the full catalog slice (for index-based sibling lookup).
/// `read` is injected so callers and tests can supply synthetic content.
///
/// This is the primitive the DEP-62 `probe --json` adjacency field uses and
/// TUI-50 uses to list an item's children.
///
/// L10: the returned `String`s are raw, source-derived identity keys (not an
/// `ItemKey`, and not sanitized). A caller MUST sanitize (`strip_ansi` /
/// `.display()`) before putting any of them on a display surface (terminal,
/// JSON meant for a terminal, etc.) -- the same discipline every current
/// caller (`commands/`, `tui/data.rs`'s `sanitize_dep_keys`) already
/// applies. This function does not do it for you.
///
/// A sibling-lookup index over one catalog slice, built once and reused for
/// every row (L10).
///
/// Both production callers (`probe --json`'s DEP-62 adjacency field and the
/// TUI's snapshot load) walk every catalog item, so they build one `DepIndex`
/// up front and call [`direct_keys`](Self::direct_keys) with the row's index.
/// Rebuilding the index per row -- and rescanning the slice to recover each
/// item's position -- made those loops quadratic in the catalog size.
pub struct DepIndex<'a> {
    items: &'a [CatalogItem],
    by_name: HashMap<(&'a str, &'a str), Vec<usize>>,
}

impl<'a> DepIndex<'a> {
    /// Build the index. O(items), done once per catalog.
    pub fn new(items: &'a [CatalogItem]) -> Self {
        Self {
            by_name: make_by_name(items),
            items,
        }
    }

    /// The direct dependency keys of the item at `node` (its index in the
    /// slice this index was built over).
    ///
    /// L10: the returned `String`s are raw, source-derived identity keys (not
    /// an `ItemKey`, and not sanitized). A caller MUST sanitize (`strip_ansi`
    /// / `.display()`) before putting any of them on a display surface. This
    /// does not do it for you.
    pub fn direct_keys(&self, node: usize, read: &impl Fn(&CatalogItem) -> String) -> Vec<String> {
        let Some(item) = self.items.get(node) else {
            return Vec::new();
        };
        let text = read(item);
        item_edges(node, self.items, &self.by_name, &text)
            .into_iter()
            .map(|i| self.items[i].key().as_str().to_string())
            .collect()
    }

    /// Same, for a caller holding a reference rather than an index. Costs an
    /// O(items) scan to recover the position, so prefer
    /// [`direct_keys`](Self::direct_keys) when the index is already in hand.
    ///
    /// Test-only: every production caller iterates the catalog and already has
    /// the index. Kept because the test fixtures read more clearly by
    /// reference, and because pointer identity (not value equality) is the
    /// property a foreign item must fail on.
    #[cfg(test)]
    pub fn direct_keys_for(
        &self,
        item: &CatalogItem,
        read: &impl Fn(&CatalogItem) -> String,
    ) -> Vec<String> {
        match self.items.iter().position(|it| std::ptr::eq(it, item)) {
            Some(node) => self.direct_keys(node, read),
            // Not an element of this catalog: no siblings to resolve against.
            None => Vec::new(),
        }
    }
}

// ---------------------------------------------------------------------------
// resolve() -- unchanged in behavior; routes through item_edges
// ---------------------------------------------------------------------------

/// The computed dependency graph for one selection, stored so that both the
/// display tree and the install order come from it without re-analyzing
/// references (DEP-21).
pub struct Resolution {
    /// The explicitly selected roots (indices into `items`), in input order.
    roots: Vec<usize>,
    /// Adjacency: for each node index, its dependency node indices (edges
    /// item -> dep), in stable discovery order. Only populated for nodes whose
    /// source was expanded (DEP-10); a non-expanded node has no edges here.
    deps: HashMap<usize, Vec<usize>>,
    /// Indices that are dependencies pulled in beyond the explicit selection.
    pulled: HashSet<usize>,
    /// Indices already installed (present in the manifest); shown but not
    /// installed (DEP-23).
    installed: HashSet<usize>,
    /// Dependency-first install order, excluding already-installed items.
    order: Vec<usize>,
}

/// Resolve the dependency closure of `selected` over `items`.
///
/// - `items`: the full catalog (each is a unique `(source, kind, bare_name)`).
/// - `selected`: indices into `items` the user explicitly chose (the roots).
/// - `installed`: manifest keys already installed (`CatalogItem::key()` form,
///   `kind:effective_name`).
/// - `read`: returns the concatenated text of an item's files; references are
///   read from this (tests pass synthetic strings).
pub fn resolve(
    items: &[CatalogItem],
    selected: &[usize],
    installed: &HashSet<String>,
    read: impl Fn(&CatalogItem) -> String,
) -> Resolution {
    let installed_idx: HashSet<usize> = (0..items.len())
        .filter(|&i| installed.contains(items[i].key().as_str()))
        .collect();

    // DEP-10: per source, decide whether to expand. A source is expanded only
    // when the selection is a *proper* subset of that source's items. When the
    // selection already covers every item of a source, expansion is a no-op.
    let mut source_items: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, item) in items.iter().enumerate() {
        source_items.entry(&item.source).or_default().push(i);
    }
    let selected_set: HashSet<usize> = selected.iter().copied().collect();
    let mut expand_source: HashMap<&str, bool> = HashMap::new();
    for (src, idxs) in &source_items {
        let all_selected = idxs.iter().all(|i| selected_set.contains(i));
        expand_source.insert(src, !all_selected);
    }

    // Index sibling lookup by (source, bare_name) -> node indices (DEP-2, DEP-3).
    let by_name = make_by_name(items);

    // Resolve and cache each expanded node's dependency edges, in discovery
    // order. Memoized so the closure walk visits each node's refs once (DEP-22).
    let mut deps: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut edges_of = |node: usize| -> Vec<usize> {
        if let Some(d) = deps.get(&node) {
            return d.clone();
        }
        let item = &items[node];
        let edges = if *expand_source.get(item.source.as_str()).unwrap_or(&true) {
            let text = read(item);
            item_edges(node, items, &by_name, &text)
        } else {
            Vec::new()
        };
        deps.insert(node, edges.clone());
        edges
    };

    // DFS from each root in input order. `visited` makes every node's edges
    // expand once so cycles terminate (DEP-22); `order` records dependency-first
    // discovery order (post-order: a dep is emitted before its dependent).
    let mut visited: HashSet<usize> = HashSet::new();
    let mut order: Vec<usize> = Vec::new();
    let mut closure: HashSet<usize> = HashSet::new();

    // Iterative post-order DFS preserving stable child order.
    enum Frame {
        Enter(usize),
        Exit(usize),
    }
    for &root in selected {
        if visited.contains(&root) {
            continue;
        }
        let mut stack = vec![Frame::Enter(root)];
        while let Some(frame) = stack.pop() {
            match frame {
                Frame::Enter(node) => {
                    if !visited.insert(node) {
                        continue;
                    }
                    closure.insert(node);
                    stack.push(Frame::Exit(node));
                    // Push children in reverse so they are entered in order.
                    let children = edges_of(node);
                    for &child in children.iter().rev() {
                        if !visited.contains(&child) {
                            stack.push(Frame::Enter(child));
                        }
                    }
                }
                Frame::Exit(node) => {
                    // DEP-23: already-installed items are in the closure (shown in
                    // the tree) but excluded from the install order.
                    if !installed_idx.contains(&node) {
                        order.push(node);
                    }
                }
            }
        }
    }

    let pulled: HashSet<usize> = closure
        .iter()
        .copied()
        .filter(|i| !selected_set.contains(i))
        .collect();

    Resolution {
        roots: selected.to_vec(),
        deps,
        pulled,
        installed: installed_idx,
        order,
    }
}

// ---------------------------------------------------------------------------
// DEP-64: bounded rendering, shared by every tree/forest renderer below.
// ---------------------------------------------------------------------------

/// Cap on how deeply a dependency tree/forest renderer will recurse before
/// truncating (DEP-64). A real dependency chain never remotely approaches
/// this; it exists only to bound stack usage against a pathological chain
/// whose length is proportional to node count (which the `rendered`-set dedup
/// below cannot help with, since each node on a plain chain is visited
/// exactly once).
const MAX_RENDER_DEPTH: usize = 200;

/// The literal line appended (at the appropriate indent, as a synthetic child
/// bullet) when [`MAX_RENDER_DEPTH`] is reached, shared by every text
/// renderer so the wording is identical everywhere it can appear.
const TRUNCATION_NOTICE: &str = "(truncated: max depth reached)";

/// Push the `TRUNCATION_NOTICE` as a synthetic child bullet at `depth`.
fn push_truncation_notice(out: &mut String, depth: usize) {
    for _ in 0..depth {
        out.push_str("  ");
    }
    out.push_str("- ");
    out.push_str(TRUNCATION_NOTICE);
    out.push('\n');
}

impl Resolution {
    /// Indices into `items` to install, dependency-first (each dependency
    /// precedes any item that depends on it), excluding items already installed
    /// (DEP-21, DEP-23). Cycle members appear in a stable discovery order
    /// (DEP-22).
    pub fn install_order(&self) -> &[usize] {
        &self.order
    }

    /// True iff the closure pulls in any item beyond the explicit selection,
    /// i.e. dependencies were added (DEP-31). Used to decide whether to prompt.
    pub fn adds_dependencies(&self) -> bool {
        !self.pulled.is_empty()
    }

    /// Render an ASCII dependency tree (DEP-21): one line per node, roots are the
    /// selected items, each transitive dependency a descendant indented by depth.
    /// Each node is tagged `[selected]`, `[dep]`, or `[installed]`; a reference
    /// back to an item already on the current path is shown as a `(cycle)`
    /// back-edge rather than expanded again (DEP-22, DEP-23).
    ///
    /// DEP-64: a node whose full subtree has already been rendered once
    /// elsewhere in this call (a different branch, or a different root) is
    /// shown as a `(seen)` leaf instead of being expanded again, and nesting
    /// stops at a fixed depth cap with a truncation notice. This bounds total
    /// output to the graph's edge count rather than growing exponentially with
    /// tree depth, and bounds recursion so a very long chain cannot overflow
    /// the stack.
    pub fn render_tree(&self, items: &[CatalogItem]) -> String {
        let mut out = String::new();
        // DEP-64: shared across every root and every branch of this call so a
        // node already fully printed once is a `(seen)` leaf rather than
        // re-expanded.
        let mut rendered: HashSet<usize> = HashSet::new();
        for &root in &self.roots {
            let mut path: Vec<usize> = Vec::new();
            self.render_node(items, root, 0, &mut path, &mut out, &mut rendered);
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn render_node(
        &self,
        items: &[CatalogItem],
        node: usize,
        depth: usize,
        path: &mut Vec<usize>,
        out: &mut String,
        rendered: &mut HashSet<usize>,
    ) {
        for _ in 0..depth {
            out.push_str("  ");
        }
        out.push_str("- ");
        // DSC-95: sanitize before composing the line so a hostile name cannot
        // consume the " [role]"/"(cycle)"/"(seen)" suffix appended after it
        // (an unterminated OSC sequence puts the ANSI stripper into a state
        // that eats the rest of the string if sanitized post-composition).
        out.push_str(&items[node].display_key());

        if path.contains(&node) {
            // Back-edge to a live ancestor: do not expand again (DEP-22).
            out.push_str(" (cycle)\n");
            return;
        }

        // DEP-64: a node already fully rendered elsewhere in this output (not
        // on the current path, so not a cycle -- reached again via a
        // different branch or root, e.g. a diamond) is a `(seen)` leaf, not
        // re-expanded. Without this, a source-controlled diamond DAG renders
        // exponentially many lines (one full copy of the shared subtree per
        // path that reaches it).
        if !rendered.insert(node) {
            out.push_str(" (seen)\n");
            return;
        }

        let role = if self.installed.contains(&node) {
            "installed"
        } else if self.pulled.contains(&node) {
            "dep"
        } else {
            "selected"
        };
        out.push_str(" [");
        out.push_str(role);
        out.push_str("]\n");

        if depth >= MAX_RENDER_DEPTH {
            // DEP-64: stop expanding at the depth cap so a pathological chain
            // (no repeats, so the `rendered` dedup above cannot help) cannot
            // recurse to a depth proportional to node count and overflow the
            // stack.
            push_truncation_notice(out, depth + 1);
            return;
        }

        path.push(node);
        if let Some(children) = self.deps.get(&node) {
            for &child in children {
                self.render_node(items, child, depth + 1, path, out, rendered);
            }
        }
        path.pop();
    }
}

// ---------------------------------------------------------------------------
// DepNode -- structured tree node for JSON output (DEP-63)
// ---------------------------------------------------------------------------

/// A single node in the structured dependency tree returned by
/// [`InstalledGraph::forest_nodes`] and [`InstalledGraph::subtree_node`].
///
/// Serializes as:
/// - Normal node: `{"key": "kind:name", "dependencies": [...]}`
///   (`cycle`/`seen` fields absent, `dependencies` present, possibly empty)
/// - Cycle back-edge: `{"key": "kind:name", "cycle": true}`
///   (`dependencies` field absent, `cycle` present and `true`)
/// - Seen leaf (DEP-64): `{"key": "kind:name", "seen": true}`
///   (`dependencies` field absent, `seen` present and `true`)
///
/// This is the machine-readable counterpart of the human `- key (cycle)` /
/// `- key (seen)` / `- key` lines produced by `render_forest` /
/// `render_subtree` (DEP-63, DEP-64).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DepNode {
    /// The `kind:effective_name` key for this node, identical to the key used
    /// in the human rendering and the manifest.
    pub key: String,

    /// Present and `true` only for a cycle back-edge (a reference back to an
    /// item already on the current ancestor path, DEP-22). Omitted for normal
    /// nodes. When `true`, `dependencies` is `None`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub cycle: bool,

    /// Present and `true` only for a "seen" leaf (DEP-64): a node whose full
    /// subtree was already emitted once elsewhere in this same output (a
    /// shared dependency reached again via a different branch or root, not
    /// the current ancestor path -- distinct from `cycle`, which marks a
    /// back-edge to a *live* ancestor, DEP-22). Omitted for normal nodes and
    /// cycle leaves. When `true`, `dependencies` is `None`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub seen: bool,

    /// The child nodes (transitive installed dependencies) of this node.
    /// `None` only for a cycle or seen leaf (to keep the field absent in
    /// JSON). Present (possibly empty) for every normal node.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dependencies: Option<Vec<DepNode>>,
}

impl DepNode {
    pub fn normal(key: String, dependencies: Vec<DepNode>) -> Self {
        Self {
            key,
            cycle: false,
            seen: false,
            dependencies: Some(dependencies),
        }
    }

    fn cycle_leaf(key: String) -> Self {
        Self {
            key,
            cycle: true,
            seen: false,
            dependencies: None,
        }
    }

    /// A DEP-64 "seen" leaf: `key`'s full subtree was already emitted once
    /// elsewhere in this output, so it is not expanded again here.
    fn seen_leaf(key: String) -> Self {
        Self {
            key,
            cycle: false,
            seen: true,
            dependencies: None,
        }
    }
}

// ---------------------------------------------------------------------------
// InstalledGraph -- dependency graph over the installed set (DEP-60/61/62/63)
// ---------------------------------------------------------------------------

/// A dependency graph whose nodes are installed items and whose edges are each
/// installed item's direct dependencies restricted to other installed items.
///
/// Build with [`installed_graph`]; query with [`InstalledGraph::dependents`],
/// [`InstalledGraph::render_forest`], and [`InstalledGraph::render_subtree`].
///
/// # Forest format (`render_forest` / `render_subtree`)
///
/// Lines follow the same two-space-indent, `- <key>` bullet form as
/// [`Resolution::render_tree`]:
///
/// ```text
/// - skill:a
///   - skill:b
///     - skill:c
///   - skill:b (cycle)
/// ```
///
/// Primary roots are installed items with no incoming edge from another
/// installed item. Each root's transitive installed dependencies are nested
/// beneath it (DEP-21). A reference back to an item already on the current
/// path is rendered as `- <key> (cycle)` and not expanded further (DEP-22).
/// An item reachable only as a dependency does not appear as a primary root.
///
/// Connected components that are pure cycles (all members have in-degree >= 1)
/// are still fully rendered: the lowest-index member of each unvisited cycle
/// component is promoted as a secondary root after all primary roots, so every
/// installed item appears in the forest. Cycle back-edges are marked `(cycle)`.
///
/// No role tag (`[selected]` / `[dep]`) is added: every node is installed.
// Consuming shards wire up the callers; allow dead_code until they land.
#[allow(dead_code)]
pub struct InstalledGraph {
    /// The installed catalog items that are nodes in this graph, in stable
    /// index order (index == position in this vec).
    nodes: Vec<CatalogItem>,
    /// Adjacency list: `edges[i]` = indices of the direct installed dependencies
    /// of `nodes[i]`, in discovery order.
    edges: Vec<Vec<usize>>,
    /// Key -> node index, for lookup.
    key_to_idx: HashMap<String, usize>,
}

/// Build an [`InstalledGraph`] from a catalog and an installed-membership
/// predicate.
///
/// - `items`: the full catalog (scanned from all melded sources).
/// - `installed`: whether a catalog item is in the installed set. Callers
///   matching against the manifest must compare the SOURCE as well as the
///   `kind:effective_name` key (the stable identity the upgrade loop uses):
///   two melded sources can both offer an unprefixed `skill:review`, and a
///   key-only match would add the uninstalled twin as a duplicate node.
/// - `read`: item text reader, same contract as [`resolve`].
///
/// Edges are each installed item's direct dependency set restricted to other
/// installed items (non-installed dependencies are silently omitted from the
/// graph edges, though they may be warned about separately at `forget` time).
#[allow(dead_code)]
pub fn installed_graph(
    items: &[CatalogItem],
    installed: impl Fn(&CatalogItem) -> bool,
    read: impl Fn(&CatalogItem) -> String,
) -> InstalledGraph {
    // The full-catalog index of each node, and its inverse. Nodes are tracked
    // by catalog index, not by `kind:name`: `probe` makes every catalog item a
    // node (DEP-62), and two sources can both offer an unprefixed
    // `skill:review`, so a key alone would merge them.
    let node_full: Vec<usize> = (0..items.len()).filter(|&i| installed(&items[i])).collect();
    let full_to_node: HashMap<usize, usize> =
        node_full.iter().enumerate().map(|(n, &f)| (f, n)).collect();
    let nodes: Vec<CatalogItem> = node_full.iter().map(|&i| items[i].clone()).collect();

    // Key -> node index for the key-based queries (`dependents`,
    // `render_subtree`); the first node with a key wins.
    let mut key_to_idx: HashMap<String, usize> = HashMap::new();
    for (i, it) in nodes.iter().enumerate() {
        key_to_idx.entry(it.key().as_str().to_string()).or_insert(i);
    }

    let by_name = make_by_name(items);
    let mut edges: Vec<Vec<usize>> = vec![Vec::new(); nodes.len()];
    for (node, &full_i) in node_full.iter().enumerate() {
        let text = read(&items[full_i]);
        for dep in item_edges(full_i, items, &by_name, &text) {
            // The sibling itself when it is a node; otherwise the installed
            // item holding the same `kind:name` (the one the reference reaches
            // at runtime).
            let target = full_to_node
                .get(&dep)
                .or_else(|| key_to_idx.get(items[dep].key().as_str()));
            if let Some(&t) = target
                && t != node
                && !edges[node].contains(&t)
            {
                edges[node].push(t);
            }
        }
    }

    InstalledGraph {
        nodes,
        edges,
        key_to_idx,
    }
}

// Consuming shards wire up the callers; allow dead_code until they land.
#[allow(dead_code)]
impl InstalledGraph {
    /// Whether the graph contains the installed item with this effective key.
    pub fn contains_key(&self, key: &str) -> bool {
        self.key_to_idx.contains_key(key)
    }

    /// Return the `kind:effective_name` keys of installed items that directly
    /// depend on `target_key` (i.e. items whose dependency set includes the
    /// target). This is the "who would break if I remove this?" query for
    /// `forget` (DEP-60).
    ///
    /// Returns an empty vec when nothing installed depends on `target_key`, or
    /// when `target_key` is not a node in this graph.
    /// Result is in stable index order, deduped.
    pub fn dependents(&self, target_key: &str) -> Vec<String> {
        let Some(&target_idx) = self.key_to_idx.get(target_key) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (i, dep_list) in self.edges.iter().enumerate() {
            if dep_list.contains(&target_idx) {
                let key = self.nodes[i].key().as_str().to_string();
                if !out.contains(&key) {
                    out.push(key);
                }
            }
        }
        out
    }

    /// Render installed items as a dependency forest (DEP-61).
    ///
    /// Primary roots are installed items with no incoming edge from another
    /// installed item. Each root's transitive installed dependencies are nested
    /// beneath it using two-space indentation per depth level, with `- <key>`
    /// bullets. A reference back to a node already on the current path is
    /// rendered as `- <key> (cycle)` and not expanded again (DEP-22).
    ///
    /// An item reachable only as a dependency of another installed item is NOT
    /// shown as its own primary root; it appears only nested under its
    /// dependents.
    ///
    /// Connected components that are pure cycles (all members have positive
    /// in-degree within the installed set, so no natural root exists) are
    /// still fully rendered. After all primary roots are rendered, any node
    /// not yet visited is promoted to a secondary root in stable index order
    /// and its subtree rendered with cycle back-edges as usual. This
    /// guarantees every installed item appears in the forest output.
    ///
    /// See the [`InstalledGraph`] doc comment for the exact line format.
    ///
    /// DEP-64: a node whose full subtree has already been rendered once
    /// elsewhere in this call (a different branch, or a different root) is
    /// shown as a `(seen)` leaf instead of being expanded again, and nesting
    /// stops at a fixed depth cap with a truncation notice.
    pub fn render_forest(&self) -> String {
        // Compute in-degree (number of installed items that depend on each node).
        let mut in_degree = vec![0usize; self.nodes.len()];
        for dep_list in &self.edges {
            for &dep_idx in dep_list {
                in_degree[dep_idx] += 1;
            }
        }

        let mut out = String::new();
        // Track which node indices have been emitted (as a root or as a
        // descendant of one). A node is "emitted" once render_installed_node
        // starts on it at depth 0; descendants are reached recursively but we
        // only need to avoid re-promoting them as secondary roots.
        let mut emitted: HashSet<usize> = HashSet::new();
        // DEP-64: shared across every root's render call (distinct from
        // `emitted` above, which is only for root-promotion bookkeeping) so a
        // node already fully printed once is a `(seen)` leaf rather than
        // re-expanded.
        let mut rendered: HashSet<usize> = HashSet::new();

        // Pass 1: natural roots (in-degree == 0).
        for (i, &deg) in in_degree.iter().enumerate() {
            if deg == 0 {
                // Mark all nodes reachable from this root as emitted via a
                // pre-pass DFS so that cycle-component members reachable from
                // a real root are not re-promoted.
                self.mark_reachable(i, &mut emitted);
                let mut path = Vec::new();
                self.render_installed_node(i, 0, &mut path, &mut out, &mut rendered);
            }
        }

        // Pass 2: promote the lowest-index unvisited node of each all-cycle
        // component as a secondary root, in stable index order.
        for i in 0..self.nodes.len() {
            if !emitted.contains(&i) {
                self.mark_reachable(i, &mut emitted);
                let mut path = Vec::new();
                self.render_installed_node(i, 0, &mut path, &mut out, &mut rendered);
            }
        }

        out
    }

    /// DFS to mark all nodes reachable from `start` as emitted. Used by
    /// [`render_forest`] to track which nodes have been covered before
    /// promoting cycle-component stragglers.
    fn mark_reachable(&self, start: usize, emitted: &mut HashSet<usize>) {
        let mut stack = vec![start];
        while let Some(node) = stack.pop() {
            if emitted.insert(node) {
                for &child in &self.edges[node] {
                    if !emitted.contains(&child) {
                        stack.push(child);
                    }
                }
            }
        }
    }

    /// Render the subtree rooted at `root_key` (DEP-61 scoped variant for
    /// `recall <item> --tree`). Returns `None` when `root_key` is not a node
    /// in this graph (not installed).
    ///
    /// The format is identical to a single root's portion of [`render_forest`]:
    /// the root item at depth 0, its transitive installed dependencies nested
    /// beneath it, cycles marked `(cycle)`.
    pub fn render_subtree(&self, root_key: &str) -> Option<String> {
        let &root_idx = self.key_to_idx.get(root_key)?;
        Some(self.render_subtree_at(root_idx))
    }

    /// [`render_subtree`](Self::render_subtree) for the node that is `item`
    /// itself (same source, kind and bare name), so two sources' same-key
    /// items each render their own subtree (DEP-62). `None` when `item` is not
    /// a node.
    pub fn render_item_subtree(&self, item: &CatalogItem) -> Option<String> {
        let idx = self
            .nodes
            .iter()
            .position(|n| n.source == item.source && n.kind == item.kind && n.name == item.name)?;
        Some(self.render_subtree_at(idx))
    }

    fn render_subtree_at(&self, root_idx: usize) -> String {
        let mut out = String::new();
        let mut path = Vec::new();
        // DEP-64: fresh per call, since a single-subtree render starts its
        // own bounded output.
        let mut rendered: HashSet<usize> = HashSet::new();
        self.render_installed_node(root_idx, 0, &mut path, &mut out, &mut rendered);
        out
    }

    /// Recursive (path-tracked) renderer for one installed node, reused by
    /// both [`render_forest`] and [`render_subtree`].
    ///
    /// DEP-64: `rendered` tracks every node index already fully rendered in
    /// this call (across branches/roots); a repeat is a `(seen)` leaf, and
    /// recursion stops at [`MAX_RENDER_DEPTH`] with a truncation notice.
    #[allow(clippy::too_many_arguments)]
    fn render_installed_node(
        &self,
        node: usize,
        depth: usize,
        path: &mut Vec<usize>,
        out: &mut String,
        rendered: &mut HashSet<usize>,
    ) {
        for _ in 0..depth {
            out.push_str("  ");
        }
        out.push_str("- ");
        // spec: DSC-95 -- sanitize before composing (see the identical
        // note on `Resolution::render_node`): an unterminated escape in the
        // name must not be able to consume the " (cycle)"/"(seen)"/
        // indentation of whatever follows.
        out.push_str(&self.nodes[node].display_key());

        if path.contains(&node) {
            // Back-edge to a live ancestor: do not expand again (DEP-22).
            out.push_str(" (cycle)\n");
            return;
        }

        // DEP-64: a node already fully rendered elsewhere in this output is a
        // `(seen)` leaf rather than being expanded again (see the identical
        // rationale on `Resolution::render_node`).
        if !rendered.insert(node) {
            out.push_str(" (seen)\n");
            return;
        }

        out.push('\n');

        if depth >= MAX_RENDER_DEPTH {
            push_truncation_notice(out, depth + 1);
            return;
        }

        path.push(node);
        for &child in &self.edges[node] {
            self.render_installed_node(child, depth + 1, path, out, rendered);
        }
        path.pop();
    }

    /// Return the installed dependency forest as a vec of structured root
    /// nodes (DEP-63). Produces the same roots and cycle-component promotion
    /// as [`render_forest`], but as [`DepNode`] data rather than a string.
    ///
    /// A normal node carries `{"key": ..., "dependencies": [...]}`.
    /// A cycle back-edge carries `{"key": ..., "cycle": true}` (no
    /// `dependencies` field) and is not expanded further (DEP-22).
    ///
    /// DEP-64: a node whose full subtree has already been emitted once
    /// elsewhere in this call is a `{"key": ..., "seen": true}` leaf instead
    /// of being expanded again, and nesting stops at a fixed depth cap
    /// (represented as a synthetic truncation-notice child).
    pub fn forest_nodes(&self) -> Vec<DepNode> {
        // spec: DEP-63
        let mut in_degree = vec![0usize; self.nodes.len()];
        for dep_list in &self.edges {
            for &dep_idx in dep_list {
                in_degree[dep_idx] += 1;
            }
        }

        let mut emitted: HashSet<usize> = HashSet::new();
        // DEP-64: shared across every root's build call, mirroring
        // `render_forest`'s `rendered` set.
        let mut rendered: HashSet<usize> = HashSet::new();
        let mut roots: Vec<DepNode> = Vec::new();

        // Pass 1: natural roots (in-degree == 0).
        for (i, &deg) in in_degree.iter().enumerate() {
            if deg == 0 {
                self.mark_reachable(i, &mut emitted);
                let mut path = Vec::new();
                roots.push(self.build_node(i, 0, &mut path, &mut rendered));
            }
        }

        // Pass 2: promote lowest-index unvisited node of each all-cycle
        // component so every installed item appears (mirrors render_forest).
        for i in 0..self.nodes.len() {
            if !emitted.contains(&i) {
                self.mark_reachable(i, &mut emitted);
                let mut path = Vec::new();
                roots.push(self.build_node(i, 0, &mut path, &mut rendered));
            }
        }

        roots
    }

    /// Return the subtree rooted at `root_key` as a single structured
    /// [`DepNode`] (DEP-63 scoped variant for `recall <item> --tree --json`).
    /// Returns `None` when `root_key` is not a node in this graph (not installed).
    pub fn subtree_node(&self, root_key: &str) -> Option<DepNode> {
        // spec: DEP-63
        let &root_idx = self.key_to_idx.get(root_key)?;
        let mut path = Vec::new();
        // DEP-64: fresh per call, mirroring `render_subtree`.
        let mut rendered: HashSet<usize> = HashSet::new();
        Some(self.build_node(root_idx, 0, &mut path, &mut rendered))
    }

    /// Recursive (path-tracked) builder for one structured [`DepNode`].
    /// Mirrors the traversal of [`render_installed_node`] exactly:
    /// same path-based cycle detection (DEP-22), same "seen"/depth-cap
    /// bounding (DEP-64), same child expansion.
    fn build_node(
        &self,
        node: usize,
        depth: usize,
        path: &mut Vec<usize>,
        rendered: &mut HashSet<usize>,
    ) -> DepNode {
        // spec: DSC-95
        let key = self.nodes[node].display_key();

        if path.contains(&node) {
            // Back-edge to a live ancestor: cycle leaf, not expanded (DEP-22).
            return DepNode::cycle_leaf(key);
        }

        // DEP-64: a node already fully built elsewhere in this output is a
        // "seen" leaf rather than being expanded again.
        if !rendered.insert(node) {
            return DepNode::seen_leaf(key);
        }

        if depth >= MAX_RENDER_DEPTH {
            // DEP-64: represent the depth-cap truncation as a single
            // synthetic child node, mirroring the text renderer's synthetic
            // truncation-notice line.
            return DepNode::normal(
                key,
                vec![DepNode::normal(TRUNCATION_NOTICE.to_string(), Vec::new())],
            );
        }

        path.push(node);
        let children: Vec<DepNode> = self.edges[node]
            .iter()
            .map(|&child| self.build_node(child, depth + 1, path, rendered))
            .collect();
        path.pop();

        DepNode::normal(key, children)
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests;
