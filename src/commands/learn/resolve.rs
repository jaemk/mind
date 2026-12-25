//! Resolving a learn target to its plan.

use super::*;

/// A resolved `learn` selection.
pub(super) struct Resolved {
    pub registry: Registry,
    pub items: Vec<CatalogItem>,
    pub resolution: crate::deps::Resolution,
    /// The items, not installed yet, that the selection covers and the install
    /// order does not have.
    pub left_out: Vec<LeftOut>,
}

/// Resolve a `learn` selection (loading the registry, scanning the catalog, and
/// running the dependency closure) without installing anything, so `learn` and
/// `learn_preview` share one computation.
pub(super) fn resolve_learn(paths: &Paths, selection: Selection<'_>) -> Result<Resolved> {
    // POL-3: a policy that cannot be read fails closed.
    let policy = paths.settings().policy()?;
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

    // spec: POL-12 -- dependencies never leave a source (DEP-2), so leaving a
    // source's selected items out leaves out everything of it.
    let (allowed, refused): (Vec<usize>, Vec<usize>) = selected_idx
        .into_iter()
        .partition(|&i| source_allowed(policy.as_ref(), &registry, &items[i].source));
    // spec: DSC-95
    let mut left_out: Vec<LeftOut> = refused
        .into_iter()
        .map(|i| &items[i])
        .filter(|it| !installed.contains(it.key().as_str()))
        .map(|it| LeftOut::NotAllowed {
            item: it.display_key(),
            source: strip_ansi(&it.source),
        })
        .collect();

    // `read_item_text` feeds each item's concatenated UTF-8 text to the
    // resolver so it can scan for `{{ns:}}` tokens (DEP-1): only the files
    // install expands, read in full, through the same regular-file guard.
    let mut resolution = crate::deps::resolve(&items, &allowed, &installed, read_item_text);
    left_out.extend(leave_out_agents(
        paths,
        &mut AgentLinks::new(&manifest),
        &items,
        &mut resolution,
        selection.names_its_item(),
    )?);
    Ok(Resolved {
        registry,
        items,
        resolution,
        left_out,
    })
}

/// Take out of `resolution` each agent whose link is taken by one of another
/// plugin of its marketplace, so the rest installs. One that is `named` itself
/// stays, to be refused.
// spec: MKT-23
pub(super) fn leave_out_agents<'a>(
    paths: &Paths,
    links: &mut AgentLinks<'a>,
    items: &'a [CatalogItem],
    resolution: &mut crate::deps::Resolution,
    named: bool,
) -> Result<Vec<LeftOut>> {
    let mut left_out = Vec::new();
    let mut nodes = HashSet::new();
    for &i in resolution.install_order() {
        if named && resolution.roots().contains(&i) {
            continue;
        }
        if let Some(conflict) = links.take(paths, &items[i])? {
            nodes.insert(i);
            left_out.push(LeftOut::LinkTaken(conflict));
        }
    }
    resolution.leave_out(nodes);
    Ok(left_out)
}

/// Whether a locked policy allowlist lets items of `source` install (POL-12).
pub(in crate::commands) fn source_allowed(
    policy: Option<&crate::policy::Policy>,
    registry: &Registry,
    source: &str,
) -> bool {
    policy.is_none_or(|p| p.admits(&policy_identity(registry, source)))
}

/// The indices into `items` a selection names. `sources` is the melded count,
/// for the not-found error.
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
                .filter_map(|t| items.iter().position(|c| std::ptr::eq(c, *t)))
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
    let Resolved {
        items,
        resolution,
        left_out,
        ..
    } = resolve_learn(paths, selection)?;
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
        left_out,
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
    let manifest = Manifest::load(paths)?;
    let installed: HashSet<String> = manifest.items.keys().cloned().collect();
    let mut links = AgentLinks::new(&manifest);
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
            let mut resolution = crate::deps::resolve(&items, &[idx], &installed, read);
            // The targets install as one batch, so none of them is named itself.
            let left_out = leave_out_agents(paths, &mut links, &items, &mut resolution, false)?;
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
                left_out,
            })
        })
        .collect()
}
