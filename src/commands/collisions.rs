//! Link collisions: an item must not take a link another item holds. The
//! install itself only checks that a link is mind's own (LIFE-41), which another
//! item's link also is.

use crate::discovery::catalog::CatalogItem;
use crate::error::{LinkConflict, MindError, Result};
use crate::kind::ItemKind;
use crate::manifest::Manifest;
use crate::paths::Paths;
use crate::sanitize::strip_ansi;
use std::collections::HashMap;
use std::path::PathBuf;

/// An item that holds, or in this batch is about to hold, a link.
struct Holder {
    kind: ItemKind,
    bare_name: String,
    source: String,
    key: String,
    installed: bool,
}

type Holders = HashMap<PathBuf, Holder>;

fn installed_holders(manifest: &Manifest) -> Holders {
    let mut holders = Holders::new();
    for entry in manifest.items.values() {
        for link in &entry.links {
            holders.insert(
                PathBuf::from(link),
                Holder {
                    kind: entry.kind,
                    bare_name: entry.bare_name.clone(),
                    source: entry.source.clone(),
                    key: entry.key().into(),
                    installed: true,
                },
            );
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

/// The first of `links` that an item other than `item` holds. The same stable
/// identity is a re-install or upgrade, not a conflict.
fn conflict<'a>(
    holders: &'a Holders,
    item: &CatalogItem,
    rel: &str,
    links: &[PathBuf],
) -> Option<(&'a Holder, LinkConflict)> {
    let holder = links
        .iter()
        .filter_map(|l| holders.get(l))
        .find(|h| !(h.source == item.source && h.kind == item.kind && h.bare_name == item.name))?;
    // spec: DSC-95
    let conflict = LinkConflict {
        item: item.display_key(),
        source: strip_ansi(&item.source),
        link: strip_ansi(rel),
        holder: strip_ansi(&holder.key),
        holder_source: strip_ansi(&holder.source),
        installed: holder.installed,
    };
    Some((holder, conflict))
}

/// Refuse a batch in which an item would take a link that an installed item, or
/// an earlier item of the batch, holds. Runs before anything is installed.
/// `installed` says whether the batch's own items are already installed (an
/// upgrade), which decides the remedy for two of them conflicting.
// spec: LIFE-67 NS-41
pub(super) fn refuse_link_conflicts<'a>(
    paths: &Paths,
    manifest: &Manifest,
    batch: impl IntoIterator<Item = &'a CatalogItem>,
    installed: bool,
) -> Result<()> {
    let mut holders = installed_holders(manifest);
    for item in batch {
        let Some((rel, links)) = planned_links(paths, item)? else {
            continue;
        };
        if let Some((holder, conflict)) = conflict(&holders, item, &rel, &links) {
            let conflict = Box::new(conflict);
            return Err(
                if item.kind == ItemKind::Agent && holder.kind == ItemKind::Agent {
                    MindError::AgentCollision(conflict)
                } else {
                    MindError::LinkCollision(conflict)
                },
            );
        }
        for link in links {
            holders.insert(
                link,
                Holder {
                    kind: item.kind,
                    bare_name: item.name.clone(),
                    source: item.source.clone(),
                    key: item.key().into(),
                    installed,
                },
            );
        }
    }
    Ok(())
}

/// Warn when a source being melded has items whose links installed items hold.
/// Advisory: the refusal is at install. An item whose whole name is taken is
/// left to the NS-43 check, except an agent, which that check leaves out.
// spec: NS-41 LIFE-67
pub(super) fn warn_link_conflicts(paths: &Paths, items: &[CatalogItem]) {
    let Ok(manifest) = Manifest::load(paths) else {
        return;
    };
    let holders = installed_holders(&manifest);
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
        if item.kind != ItemKind::Agent && holder.key == item.key().as_str() {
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
