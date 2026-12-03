//! Dependency edges and reachability.

use super::*;

/// Build a `(source, bare_name) -> [indices]` lookup over `items`.
pub(super) fn make_by_name(items: &[CatalogItem]) -> HashMap<(&str, &str), Vec<usize>> {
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
pub(super) fn item_edges(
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
