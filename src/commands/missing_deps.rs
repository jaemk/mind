//! Installed items whose dependency is not installed (DEP-65), shared by
//! `forget`, `upgrade`, and `introspect`.

use std::collections::{HashMap, HashSet};

use crate::discovery::catalog::CatalogItem;
use crate::kind::ItemKind;
use crate::manifest::{InstalledItem, Manifest};
use crate::sanitize::{shell_quote, strip_ansi};

use super::init_source::read_item_text;

/// An installed item and a sibling it depends on that is not installed.
pub(super) struct MissingDependency<'a> {
    pub(super) item: &'a InstalledItem,
    pub(super) dependency: &'a CatalogItem,
}

impl std::fmt::Display for MissingDependency<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // spec: DSC-95 -- each field is sanitized before it is composed.
        let dependency = self.dependency.key().display();
        let source = strip_ansi(&self.dependency.source);
        write!(
            f,
            "{} depends on {dependency}, which is not installed; run `mind learn {}`",
            self.item.display_key(),
            shell_quote(&format!("{source}#{dependency}"))
        )
    }
}

/// The missing dependencies of the installed items `of` selects, read from
/// their catalog entries, in manifest order.
// spec: DEP-65
pub(super) fn missing_dependencies<'a>(
    catalog: &'a [CatalogItem],
    manifest: &'a Manifest,
    of: impl Fn(&InstalledItem) -> bool,
) -> Vec<MissingDependency<'a>> {
    type Identity<'i> = (&'i str, ItemKind, &'i str);
    let installed: HashSet<Identity> = manifest
        .items
        .values()
        .map(|m| (m.source.as_str(), m.kind, m.bare_name.as_str()))
        .collect();
    let nodes: HashMap<Identity, usize> = catalog
        .iter()
        .enumerate()
        .map(|(i, c)| ((c.source.as_str(), c.kind, c.name.as_str()), i))
        .collect();
    let index = crate::deps::DepIndex::new(catalog);
    let mut missing = Vec::new();
    for item in manifest.items.values().filter(|m| of(m)) {
        let identity = (item.source.as_str(), item.kind, item.bare_name.as_str());
        let Some(&node) = nodes.get(&identity) else {
            continue;
        };
        for dependency in index.direct(node, &read_item_text) {
            // An item of another source under the same key is what the
            // reference reaches at runtime, so it counts.
            let present = installed.contains(&(
                dependency.source.as_str(),
                dependency.kind,
                dependency.name.as_str(),
            )) || manifest.items.contains_key(dependency.key().as_str());
            if !present {
                missing.push(MissingDependency { item, dependency });
            }
        }
    }
    missing
}
