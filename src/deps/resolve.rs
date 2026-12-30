//! Resolving and rendering a dependency tree.

use super::*;

/// A sibling-lookup index over one catalog slice, built once and reused for
/// every row (L10).
///
/// Both production callers (`probe --json`'s DEP-62 adjacency field and the
/// TUI's snapshot load) walk every catalog item, so they build one `DepIndex`
/// up front and call [`direct_keys`](Self::direct_keys) with the row's index.
/// Rebuilding the index per row -- and rescanning the slice to recover each
/// item's position -- made those loops quadratic in the catalog size.
pub struct DepIndex<'a> {
    pub(super) items: &'a [CatalogItem],
    pub(super) by_name: HashMap<(&'a str, &'a str), Vec<usize>>,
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
    /// slice this index was built over): the union of its `{{ns:name}}` and
    /// path-token references (DEP-1, DEP-8) and its `requires` entries (DEP-4,
    /// DEP-5), within its own source, in stable discovery order, deduped. The
    /// primitive behind `probe --json`'s adjacency field (DEP-62) and the TUI's
    /// child list (TUI-50).
    ///
    /// L10: the returned `String`s are raw, source-derived identity keys (not
    /// an `ItemKey`, and not sanitized). A caller MUST sanitize (`strip_ansi`
    /// / `.display()`) before putting any of them on a display surface. This
    /// does not do it for you.
    pub fn direct_keys(&self, node: usize, read: &impl Fn(&CatalogItem) -> String) -> Vec<String> {
        self.direct(node, read)
            .into_iter()
            .map(|it| it.key().as_str().to_string())
            .collect()
    }

    /// The items [`direct_keys`](Self::direct_keys) names.
    pub fn direct(
        &self,
        node: usize,
        read: &impl Fn(&CatalogItem) -> String,
    ) -> Vec<&'a CatalogItem> {
        let Some(item) = self.items.get(node) else {
            return Vec::new();
        };
        let text = read(item);
        item_edges(node, self.items, &self.by_name, &text)
            .into_iter()
            .map(|i| &self.items[i])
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
// resolve() -- the dependency closure of a selection
// ---------------------------------------------------------------------------

/// The computed dependency graph for one selection, stored so that both the
/// display tree and the install order come from it without re-analyzing
/// references (DEP-21).
pub struct Resolution {
    /// The explicitly selected roots (indices into `items`), in input order.
    pub(super) roots: Vec<usize>,
    /// Adjacency: for each node index, its dependency node indices (edges
    /// item -> dep), in stable discovery order. Only populated for nodes whose
    /// source was expanded (DEP-10); a non-expanded node has no edges here.
    pub(super) deps: HashMap<usize, Vec<usize>>,
    /// Indices that are dependencies pulled in beyond the explicit selection.
    pub(super) pulled: HashSet<usize>,
    /// Indices already installed (present in the manifest); shown but not
    /// installed (DEP-23).
    pub(super) installed: HashSet<usize>,
    /// Dependency-first install order, excluding already-installed items.
    pub(super) order: Vec<usize>,
    /// Indices [`Resolution::leave_out`] took out of the order; shown as such.
    pub(super) left_out: HashSet<usize>,
}

/// Resolve the dependency closure of `selected` over `items`.
///
/// - `items`: the full catalog.
/// - `selected`: indices into `items` the user explicitly chose (the roots).
/// - `installed`: whether an item counts as installed (DEP-23).
/// - `read`: returns the concatenated text of an item's files; references are
///   read from this (tests pass synthetic strings).
pub fn resolve(
    items: &[CatalogItem],
    selected: &[usize],
    installed: impl Fn(&CatalogItem) -> bool,
    read: impl Fn(&CatalogItem) -> String,
) -> Resolution {
    let installed_idx: HashSet<usize> =
        (0..items.len()).filter(|&i| installed(&items[i])).collect();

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
        left_out: HashSet::new(),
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
pub(super) const MAX_RENDER_DEPTH: usize = 200;

/// The mutable state one text-tree render threads through its recursion: the
/// output, the nodes on the current path (cycle detection, DEP-22), and every
/// node already fully rendered in this call (the `(seen)` dedup, DEP-64).
#[derive(Default)]
pub(super) struct RenderState {
    pub(super) out: String,
    pub(super) path: Vec<usize>,
    pub(super) rendered: HashSet<usize>,
}

/// The literal line appended (at the appropriate indent, as a synthetic child
/// bullet) when [`MAX_RENDER_DEPTH`] is reached, shared by every text
/// renderer so the wording is identical everywhere it can appear.
pub(super) const TRUNCATION_NOTICE: &str = "(truncated: max depth reached)";

/// Push the `TRUNCATION_NOTICE` as a synthetic child bullet at `depth`.
pub(super) fn push_truncation_notice(out: &mut String, depth: usize) {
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

    /// Take `nodes` out of the install. They stay in the tree, marked
    /// `[skipped]`, and no longer count as added dependencies.
    // spec: MKT-23
    pub fn leave_out(&mut self, nodes: HashSet<usize>) {
        self.order.retain(|i| !nodes.contains(i));
        self.pulled.retain(|i| !nodes.contains(i));
        self.left_out.extend(nodes);
    }

    /// The explicitly selected items, installed or not.
    pub fn roots(&self) -> &[usize] {
        &self.roots
    }

    /// The items of the closure that are installed already (DEP-23), in catalog
    /// order.
    pub fn already_installed(&self) -> BTreeSet<usize> {
        self.roots
            .iter()
            .chain(&self.pulled)
            .copied()
            .filter(|i| self.installed.contains(i))
            .collect()
    }

    /// True iff the closure pulls in any item beyond the explicit selection,
    /// i.e. dependencies were added (DEP-31). Used to decide whether to prompt.
    pub fn adds_dependencies(&self) -> bool {
        !self.pulled.is_empty()
    }

    /// Render an ASCII dependency tree (DEP-21): one line per node, roots are the
    /// selected items, each transitive dependency a descendant indented by depth.
    /// Each node is tagged `[selected]`, `[dep]`, `[installed]`, or `[skipped]`
    /// ([`leave_out`](Self::leave_out)); a reference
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
        // DEP-64: `rendered` is shared across every root and every branch of
        // this call so a node already fully printed once is a `(seen)` leaf
        // rather than re-expanded.
        let mut state = RenderState::default();
        for &root in &self.roots {
            self.render_node(items, root, 0, &mut state);
        }
        state.out
    }

    fn render_node(
        &self,
        items: &[CatalogItem],
        node: usize,
        depth: usize,
        state: &mut RenderState,
    ) {
        let RenderState {
            out,
            path,
            rendered,
        } = state;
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
        } else if self.left_out.contains(&node) {
            "skipped"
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

        state.path.push(node);
        if let Some(children) = self.deps.get(&node) {
            for &child in children {
                self.render_node(items, child, depth + 1, state);
            }
        }
        state.path.pop();
    }
}

// ---------------------------------------------------------------------------
// DepNode -- structured tree node for JSON output (DEP-63)
// ---------------------------------------------------------------------------
