//! The installed dependency graph.

use super::*;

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
    /// The `kind:name` key for this node, identical to the key used in the
    /// human rendering and the manifest.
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
pub struct InstalledGraph {
    /// The installed catalog items that are nodes in this graph, in stable
    /// index order (index == position in this vec).
    pub(super) nodes: Vec<CatalogItem>,
    /// The key each node is installed under: an older one than the item's own
    /// while a rename is pending.
    pub(super) keys: Vec<String>,
    /// Adjacency list: `edges[i]` = indices of the direct installed dependencies
    /// of `nodes[i]`, in discovery order.
    pub(super) edges: Vec<Vec<usize>>,
    /// Key -> node index, for lookup.
    pub(super) key_to_idx: HashMap<String, usize>,
}

/// The [`InstalledGraph`] of what `manifest` records, with the edges `catalog`
/// gives. Items are matched by stable identity: two melded sources can both
/// offer an unprefixed `skill:review`, and an item whose rename is pending is
/// installed under its older name.
// spec: DEP-61
pub fn manifest_graph(items: &[CatalogItem], manifest: &Manifest) -> InstalledGraph {
    let installed = InstalledIndex::new(manifest, items);
    installed_graph(
        items,
        |it| installed.get(it).map(|m| m.key().into()),
        crate::discovery::catalog::read_item_text,
    )
}

/// Build an [`InstalledGraph`] from a catalog and what is installed of it.
///
/// - `items`: the full catalog (scanned from all melded sources).
/// - `installed_as`: the key a catalog item is installed under, `None` when it
///   is not. [`manifest_graph`] answers it from the manifest.
/// - `read`: item text reader, same contract as [`resolve`].
///
/// Edges are each installed item's direct dependency set restricted to other
/// installed items (non-installed dependencies are silently omitted from the
/// graph edges, though they may be warned about separately at `forget` time).
pub fn installed_graph(
    items: &[CatalogItem],
    installed_as: impl Fn(&CatalogItem) -> Option<String>,
    read: impl Fn(&CatalogItem) -> String,
) -> InstalledGraph {
    // The full-catalog index of each node, and its inverse. Nodes are tracked
    // by catalog index, not by `kind:name`: `probe` makes every catalog item a
    // node (DEP-62), and two sources can both offer an unprefixed
    // `skill:review`, so a key alone would merge them.
    let (node_full, keys): (Vec<usize>, Vec<String>) = items
        .iter()
        .enumerate()
        .filter_map(|(i, it)| installed_as(it).map(|key| (i, key)))
        .unzip();
    let full_to_node: HashMap<usize, usize> =
        node_full.iter().enumerate().map(|(n, &f)| (f, n)).collect();
    let nodes: Vec<CatalogItem> = node_full.iter().map(|&i| items[i].clone()).collect();

    // Key -> node index for the key-based queries (`dependents`,
    // `render_subtree`); the first node with a key wins.
    let mut key_to_idx: HashMap<String, usize> = HashMap::new();
    for (i, key) in keys.iter().enumerate() {
        key_to_idx.entry(key.clone()).or_insert(i);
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
        keys,
        edges,
        key_to_idx,
    }
}

impl InstalledGraph {
    /// Whether the graph contains the item installed under this key.
    pub fn contains_key(&self, key: &str) -> bool {
        self.key_to_idx.contains_key(key)
    }

    /// Return the `kind:name` keys of installed items that directly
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
                let key = &self.keys[i];
                if !out.contains(key) {
                    out.push(key.clone());
                }
            }
        }
        out
    }

    // spec: DSC-95
    fn display_key(&self, node: usize) -> String {
        crate::sanitize::strip_ansi(&self.keys[node])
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

        // Track which node indices have been emitted (as a root or as a
        // descendant of one). A node is "emitted" once render_installed_node
        // starts on it at depth 0; descendants are reached recursively but we
        // only need to avoid re-promoting them as secondary roots.
        let mut emitted: HashSet<usize> = HashSet::new();
        // DEP-64: `state.rendered` is shared across every root's render call
        // (distinct from `emitted` above, which is only for root-promotion
        // bookkeeping) so a node already fully printed once is a `(seen)` leaf
        // rather than re-expanded.
        let mut state = RenderState::default();

        // Pass 1: natural roots (in-degree == 0).
        for (i, &deg) in in_degree.iter().enumerate() {
            if deg == 0 {
                // Mark all nodes reachable from this root as emitted via a
                // pre-pass DFS so that cycle-component members reachable from
                // a real root are not re-promoted.
                self.mark_reachable(i, &mut emitted);
                self.render_installed_node(i, 0, &mut state);
            }
        }

        // Pass 2: promote the lowest-index unvisited node of each all-cycle
        // component as a secondary root, in stable index order.
        for i in 0..self.nodes.len() {
            if !emitted.contains(&i) {
                self.mark_reachable(i, &mut emitted);
                self.render_installed_node(i, 0, &mut state);
            }
        }

        state.out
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
    /// itself (same source and name), so two sources' same-key
    /// items each render their own subtree (DEP-62). `None` when `item` is not
    /// a node.
    pub fn render_item_subtree(&self, item: &CatalogItem) -> Option<String> {
        let idx = self
            .nodes
            .iter()
            .position(|n| n.source == item.source && n.key() == item.key())?;
        Some(self.render_subtree_at(idx))
    }

    fn render_subtree_at(&self, root_idx: usize) -> String {
        // DEP-64: fresh per call, since a single-subtree render starts its
        // own bounded output.
        let mut state = RenderState::default();
        self.render_installed_node(root_idx, 0, &mut state);
        state.out
    }

    /// Recursive (path-tracked) renderer for one installed node, reused by
    /// both [`render_forest`] and [`render_subtree`].
    ///
    /// DEP-64: `rendered` tracks every node index already fully rendered in
    /// this call (across branches/roots); a repeat is a `(seen)` leaf, and
    /// recursion stops at [`MAX_RENDER_DEPTH`] with a truncation notice.
    fn render_installed_node(&self, node: usize, depth: usize, state: &mut RenderState) {
        let RenderState {
            out,
            path,
            rendered,
        } = state;
        for _ in 0..depth {
            out.push_str("  ");
        }
        out.push_str("- ");
        // spec: DSC-95 -- sanitize before composing (see the identical
        // note on `Resolution::render_node`): an unterminated escape in the
        // name must not be able to consume the " (cycle)"/"(seen)"/
        // indentation of whatever follows.
        out.push_str(&self.display_key(node));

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

        state.path.push(node);
        for &child in &self.edges[node] {
            self.render_installed_node(child, depth + 1, state);
        }
        state.path.pop();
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
        let key = self.display_key(node);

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
