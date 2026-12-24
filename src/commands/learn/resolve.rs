//! Resolving a learn target to its plan.

use super::*;

/// Resolve a `learn` selection (loading the registry, scanning the catalog, and
/// running the dependency closure) without installing anything. Returns the
/// catalog, the registry, and the [`crate::deps::Resolution`] so both `learn`
/// and `learn_preview` share one computation.
pub(super) fn resolve_learn(
    paths: &Paths,
    selection: Selection<'_>,
) -> Result<(Registry, Vec<CatalogItem>, crate::deps::Resolution)> {
    let registry = Registry::load(paths)?;
    let (items, mut unread) = catalog::scan_each(paths, &registry);
    let selected_idx = match selected_indices(&items, registry.sources.len(), selection) {
        Ok(found) => found,
        Err(e @ MindError::ItemNotFound { .. }) => {
            // spec: CLI-283 -- the ref names a source that could not be
            // scanned, which is why nothing matched.
            if let Some(i) = unread
                .iter()
                .position(|(name, _)| selection.names_source(name))
            {
                return Err(unread.remove(i).1);
            }
            catalog::warn_unread(&unread);
            return Err(e);
        }
        Err(e) => return Err(e),
    };
    catalog::warn_unread(&unread);

    // What is already installed (manifest keys are `CatalogItem::key()` form).
    let manifest = Manifest::load(paths)?;
    let installed: HashSet<String> = manifest.items.keys().cloned().collect();

    // `read_item_text` feeds each item's concatenated UTF-8 text to the
    // resolver so it can scan for `{{ns:}}` tokens (DEP-1): only the files
    // install expands, read in full, through the same regular-file guard.
    let resolution = crate::deps::resolve(&items, &selected_idx, &installed, read_item_text);
    Ok((registry, items, resolution))
}

/// The indices into `items` a selection names (by identity: a CatalogItem is a
/// unique (source, kind, name)). `sources` is the melded count, for the
/// not-found error.
fn selected_indices(
    items: &[CatalogItem],
    sources: usize,
    selection: Selection<'_>,
) -> Result<Vec<usize>> {
    Ok(match selection {
        Selection::Ref(item_ref) => {
            let parsed = parse_item_ref(item_ref)?;
            // A glob selects every match; an exact ref must resolve to one.
            let targets: Vec<&CatalogItem> = if is_glob(&parsed.name) {
                let matches = select(items, &parsed);
                if matches.is_empty() {
                    return Err(MindError::ItemNotFound {
                        query: parsed.to_string(),
                        sources,
                    });
                }
                matches
            } else {
                vec![resolve(items, &parsed, sources)?]
            };
            targets
                .iter()
                .filter_map(|t| {
                    items
                        .iter()
                        .position(|c| c.kind == t.kind && c.name == t.name && c.source == t.source)
                })
                .collect()
        }
        // spec: CLI-236 -- an internally composed selection is matched on
        // (source identity, effective key), the same identity the manifest is
        // keyed by. A miss here is not a user typo, so it reports the key
        // rather than a pattern.
        Selection::Exact(target) => match exact_index(items, target) {
            Some(i) => vec![i],
            None => {
                return Err(MindError::ItemNotFound {
                    query: target.display(),
                    sources,
                });
            }
        },
        Selection::ExactMany(targets) => targets
            .iter()
            .map(|t| {
                exact_index(items, t).ok_or_else(|| MindError::ItemNotFound {
                    query: t.display(),
                    sources,
                })
            })
            .collect::<Result<Vec<_>>>()?,
    })
}

/// Resolve a `learn` selection's dependency closure without installing it
/// (DEP-21). Used by the CLI dry-run/prompt path and by the interactive TUI's
/// confirm step so both compute identical trees.
pub fn learn_preview(paths: &Paths, item_ref: &str) -> Result<LearnPlan> {
    learn_plan(paths, Selection::Ref(item_ref))
}

/// [`learn_preview`] for any selection form, including an exact one composed by
/// mind itself (CLI-236).
pub(super) fn learn_plan(paths: &Paths, selection: Selection<'_>) -> Result<LearnPlan> {
    let (_registry, items, resolution) = resolve_learn(paths, selection)?;
    let order = resolution.install_order();
    Ok(LearnPlan {
        tree: resolution.render_tree(&items),
        adds_dependencies: resolution.adds_dependencies(),
        install_count: order.len(),
        keys: order
            .iter()
            .map(|&i| items[i].key().as_str().to_string())
            .collect(),
        items: order.iter().map(|&i| items[i].clone()).collect(),
    })
}

/// [`learn_plan`] for each of `targets`, resolved separately but against one
/// catalog scan, one manifest read, and one read of each item's text, so
/// planning a profile costs one scan however many members it has (PROF-35).
pub(in crate::commands) fn learn_plans(
    paths: &Paths,
    targets: &[&LearnTarget],
) -> Result<Vec<LearnPlan>> {
    if targets.is_empty() {
        return Ok(Vec::new());
    }
    let mut registry = Registry::load(paths)?;
    let sources = registry.sources.len();
    // Dependencies never leave a source (DEP-2), so the targets' own suffice.
    registry
        .sources
        .retain(|s| targets.iter().any(|t| t.source == s.name));
    let items = catalog::scan(paths, &registry)?;
    let installed: HashSet<String> = Manifest::load(paths)?.items.keys().cloned().collect();
    let texts: std::cell::RefCell<std::collections::HashMap<(String, String), String>> =
        Default::default();
    let read = |it: &CatalogItem| {
        let id = (it.source.clone(), it.key().as_str().to_string());
        texts
            .borrow_mut()
            .entry(id)
            .or_insert_with(|| read_item_text(it))
            .clone()
    };
    targets
        .iter()
        .map(|target| {
            let idx = exact_index(&items, target).ok_or_else(|| MindError::ItemNotFound {
                query: target.display(),
                sources,
            })?;
            let resolution = crate::deps::resolve(&items, &[idx], &installed, read);
            let order = resolution.install_order();
            Ok(LearnPlan {
                tree: resolution.render_tree(&items),
                adds_dependencies: resolution.adds_dependencies(),
                install_count: order.len(),
                keys: order
                    .iter()
                    .map(|&i| items[i].key().as_str().to_string())
                    .collect(),
                items: order.iter().map(|&i| items[i].clone()).collect(),
            })
        })
        .collect()
}
