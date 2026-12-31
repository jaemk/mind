//! Link collisions: an item must not take a link another item holds. The
//! install itself only checks that a link is mind's own (LIFE-41), which another
//! item's link also is.

use crate::discovery::catalog::CatalogItem;
use crate::error::{LinkConflict, MindError, Result};
use crate::kind::ItemKind;
use crate::manifest::{CatalogIndex, Install, Manifest};
use crate::paths::Paths;
use crate::sanitize::strip_ansi;
use std::collections::HashMap;
use std::path::PathBuf;

/// An item that holds, or in this batch is about to hold, a link.
#[derive(Clone, Copy)]
enum Holder<'a> {
    Installed(Install<'a>),
    /// An item of the batch; `installed` when it already is (an upgrade).
    Batch {
        item: &'a CatalogItem,
        installed: bool,
    },
}

impl Holder<'_> {
    fn kind(&self) -> ItemKind {
        match self {
            Holder::Installed(m) => m.item.kind,
            Holder::Batch { item, .. } => item.kind,
        }
    }

    fn source(&self) -> &str {
        match self {
            Holder::Installed(m) => &m.item.source,
            Holder::Batch { item, .. } => &item.source,
        }
    }

    fn plugin(&self) -> Option<&str> {
        match self {
            Holder::Installed(m) => m.item.plugin.as_deref(),
            Holder::Batch { item, .. } => item.plugin.as_deref(),
        }
    }

    fn key(&self) -> String {
        match self {
            Holder::Installed(m) => m.item.key().into(),
            Holder::Batch { item, .. } => item.key().into(),
        }
    }

    fn installed(&self) -> bool {
        match self {
            Holder::Installed(_) => true,
            Holder::Batch { installed, .. } => *installed,
        }
    }

    /// Whether this is `item` itself, which a re-install or upgrade is.
    fn is(&self, item: &CatalogItem) -> bool {
        match self {
            Holder::Installed(m) => m.is_of(item),
            Holder::Batch { item: other, .. } => {
                other.source == item.source
                    && other.kind == item.kind
                    && other.plugin == item.plugin
                    && other.name == item.name
            }
        }
    }
}

type Holders<'a> = HashMap<PathBuf, Holder<'a>>;

/// `catalog` has every item of the sources whose items are checked.
fn installed_holders<'a>(manifest: &'a Manifest, catalog: &'a [CatalogItem]) -> Holders<'a> {
    let catalog = CatalogIndex::new(catalog);
    let mut holders = Holders::new();
    for entry in manifest.items.values() {
        let holder = Holder::Installed(Install::new(entry, &catalog));
        for link in &entry.links {
            holders.insert(PathBuf::from(link), holder);
        }
    }
    holders
}

/// The links an install of `item` creates: the path relative to an agent home,
/// and its place in each home that takes the item. `None` for a store-only item.
fn planned_links(paths: &Paths, item: &CatalogItem) -> Result<Option<(String, Vec<PathBuf>)>> {
    // spec: NS-40 -- an agent links under its bare harness name.
    let name = if item.kind == ItemKind::Agent {
        item.agent_harness_name()
            .unwrap_or_else(|| item.name.clone())
    } else {
        item.effective_name()
    };
    let Some(rel) = item
        .link_rel
        .clone()
        .or_else(|| paths.default_link_rel(item.kind, &name))
    else {
        return Ok(None);
    };
    // spec: LOBE-3 -- the lobes this item would actually link into.
    let links = paths
        .agent_homes_for(&item.source)?
        .iter()
        .filter(|h| h.admits(item.kind))
        .map(|h| h.path.join(&rel))
        .collect();
    Ok(Some((rel, links)))
}

/// The first of `links` that an item other than `item` holds.
fn conflict<'a>(
    holders: &Holders<'a>,
    item: &CatalogItem,
    rel: &str,
    links: &[PathBuf],
) -> Option<(Holder<'a>, LinkConflict)> {
    let holder = *links
        .iter()
        .filter_map(|l| holders.get(l))
        .find(|h| !h.is(item))?;
    // spec: DSC-95
    let conflict = LinkConflict {
        item: item.display_key(),
        source: strip_ansi(&item.source),
        link: strip_ansi(rel),
        holder: strip_ansi(&holder.key()),
        holder_source: strip_ansi(holder.source()),
        installed: holder.installed(),
    };
    Some((holder, conflict))
}

/// The agents whose links are taken, for leaving an agent of a marketplace out
/// of an install when one of another of its plugins has the link: an agent links
/// under its own name, without the plugin's.
// spec: MKT-23
pub(super) struct AgentLinks<'a>(Holders<'a>);

impl<'a> AgentLinks<'a> {
    pub(super) fn new(manifest: &'a Manifest, catalog: &'a [CatalogItem]) -> Self {
        AgentLinks(installed_holders(manifest, catalog))
    }

    /// The conflict that keeps `item` out, if any.
    pub(super) fn taken(&self, paths: &Paths, item: &CatalogItem) -> Result<Option<LinkConflict>> {
        Ok(self.check(paths, item)?.err())
    }

    /// [`taken`](Self::taken), with `item` taking its links when nothing keeps
    /// it out.
    pub(super) fn take(
        &mut self,
        paths: &Paths,
        item: &'a CatalogItem,
    ) -> Result<Option<LinkConflict>> {
        match self.check(paths, item)? {
            Ok(links) => {
                for link in links {
                    self.0.entry(link).or_insert(Holder::Batch {
                        item,
                        installed: false,
                    });
                }
                Ok(None)
            }
            Err(conflict) => Ok(Some(conflict)),
        }
    }

    /// The links `item` would take, or the conflict that keeps it out.
    fn check(
        &self,
        paths: &Paths,
        item: &CatalogItem,
    ) -> Result<std::result::Result<Vec<PathBuf>, LinkConflict>> {
        if item.kind != ItemKind::Agent {
            return Ok(Ok(Vec::new()));
        }
        let Some((rel, links)) = planned_links(paths, item)? else {
            return Ok(Ok(Vec::new()));
        };
        Ok(match conflict(&self.0, item, &rel, &links) {
            Some((holder, conflict)) if is_other_plugins_agent(&holder, item) => Err(conflict),
            _ => Ok(links),
        })
    }
}

/// Whether `holder` is an agent of the same source as the agent `item`, from
/// another of its plugins.
fn is_other_plugins_agent(holder: &Holder, item: &CatalogItem) -> bool {
    item.kind == ItemKind::Agent
        && holder.kind() == ItemKind::Agent
        && holder.source() == item.source
        && holder.plugin() != item.plugin.as_deref()
}

/// Refuse a batch in which an item would take a link that an installed item, or
/// an earlier item of the batch, holds. Runs before anything is installed.
/// `catalog` has every item of the batch's sources.
/// `installed` says whether the batch's own items are already installed (an
/// upgrade), which decides the remedy for two of them conflicting.
// spec: LIFE-67 NS-41
pub(super) fn refuse_link_conflicts<'a>(
    paths: &Paths,
    manifest: &'a Manifest,
    catalog: &'a [CatalogItem],
    batch: impl IntoIterator<Item = &'a CatalogItem>,
    installed: bool,
) -> Result<()> {
    let mut holders = installed_holders(manifest, catalog);
    for item in batch {
        let Some((rel, links)) = planned_links(paths, item)? else {
            continue;
        };
        if let Some((holder, conflict)) = conflict(&holders, item, &rel, &links) {
            let conflict = Box::new(conflict);
            return Err(
                if item.kind == ItemKind::Agent && holder.kind() == ItemKind::Agent {
                    MindError::AgentCollision(conflict)
                } else {
                    MindError::LinkCollision(conflict)
                },
            );
        }
        for link in links {
            holders.insert(link, Holder::Batch { item, installed });
        }
    }
    Ok(())
}

/// Warn when a source being melded has items whose links installed items hold.
/// Advisory: the refusal is at install. An item whose whole name is taken is
/// left to the NS-43 check, except an agent, which that check leaves out, and an
/// agent another plugin of the marketplace has is left out by the install.
// spec: NS-41 LIFE-67 MKT-23
pub(super) fn warn_link_conflicts(paths: &Paths, items: &[CatalogItem]) {
    let Ok(manifest) = Manifest::load(paths) else {
        return;
    };
    let holders = installed_holders(&manifest, items);
    for item in items {
        let Ok(planned) = planned_links(paths, item) else {
            return;
        };
        let Some((rel, links)) = planned else {
            continue;
        };
        let Some((holder, c)) = conflict(&holders, item, &rel, &links) else {
            continue;
        };
        if (item.kind != ItemKind::Agent && holder.key() == item.key().as_str())
            || is_other_plugins_agent(&holder, item)
        {
            continue;
        }
        // spec: CLI-225
        eprintln!(
            "warning: {} from '{}' would collide with the installed {} from '{}' at {} -- run \
             `mind forget {}` to remove it first",
            c.item,
            c.source,
            c.holder,
            c.holder_source,
            c.link,
            crate::sanitize::shell_quote(&c.holder),
        );
    }
}
