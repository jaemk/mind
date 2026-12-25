//! Dependency edges and reachability.

use super::*;
use crate::kind::ItemKind;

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

/// The items of `items[node]`'s source that a reference in it to `name` names,
/// narrowed to `kind` when it gives one. Empty for a reference install refuses.
// spec: MKT-24
fn named(
    node: usize,
    items: &[CatalogItem],
    by_name: &HashMap<(&str, &str), Vec<usize>>,
    name: &str,
    kind: Option<ItemKind>,
) -> Vec<usize> {
    let item = &items[node];
    let hits: Vec<usize> = by_name
        .get(&(item.source.as_str(), name))
        .into_iter()
        .flatten()
        .copied()
        .filter(|&m| kind.is_none_or(|k| items[m].kind == k))
        .collect();
    namespace::of_plugin(item.plugin.as_deref(), hits, |&m| {
        items[m].plugin.as_deref()
    })
    .unwrap_or_default()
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

    // Skip self-reference so it never forms a trivial loop.
    let mut add = |hits: Vec<usize>| {
        for m in hits {
            if m != node && !out.contains(&m) {
                out.push(m);
            }
        }
    };

    // DEP-1: edges from {{ns:name}} tokens in the item's text, to every kind
    // of the name (DEP-3).
    for name in namespace::referenced_names(text) {
        add(named(node, items, by_name, &name, None));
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
        let hits = named(node, items, by_name, &r.name, r.kind);
        if hits.len() == 1 {
            add(hits);
        }
    }

    // DEP-4: union with explicit `requires` frontmatter entries. A
    // source-qualified entry (`owner/repo#name`, DEP-5) and a bare name that
    // matches several kinds (DEP-6) form no edge: install rejects both.
    for entry in &item.requires {
        let Ok(r) = crate::resolve::parse_item_ref(entry) else {
            continue;
        };
        if r.source.is_some() {
            continue;
        }
        let hits = named(node, items, by_name, &r.name, r.kind);
        if hits.len() == 1 {
            add(hits);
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
