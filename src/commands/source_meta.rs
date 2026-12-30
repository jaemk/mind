//! What a source's checkout, and the marketplace entry it was melded for, say
//! about it.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

use crate::discovery::catalog;
use crate::discovery::mindfile::MindToml;
use crate::discovery::plugin_manifest::{
    self, ComponentPaths, MarketplaceEntry, PluginPin, PluginSource,
};
use crate::error::Result;
use crate::paths::Paths;
use crate::sanitize::strip_ansi;
use crate::source::{ManifestOrigin, Pin, Registry, Source};

use super::meld::marketplace_sources;
use super::pin::{same_declared_pin, same_link_ref};

/// The marketplace entry each registered source was melded for, as the
/// marketplace lists it now.
pub(super) struct Listings(HashMap<String, MarketplaceEntry>);

impl Listings {
    /// Read the marketplaces of the registered curators. One that cannot be
    /// read, or no longer lists a source, gives no entry for it.
    // spec: MKT-22
    pub(super) fn read(paths: &Paths, registry: &Registry) -> Listings {
        let curators: HashSet<&str> = registry
            .sources
            .iter()
            .filter_map(|s| s.curated_by.as_deref())
            .collect();
        let mut listed = HashMap::new();
        for curator in &registry.sources {
            if !curators.contains(curator.name.as_str()) {
                continue;
            }
            for plugin in marketplace_sources(paths, curator).unwrap_or_default() {
                let (Ok(sub), Some(entry)) = (plugin.source(), plugin.plugin) else {
                    continue;
                };
                // spec: STO-82 -- a source another list registered, or the
                // user melded, is not this marketplace's to describe.
                if let Some(registered) = registry
                    .listed_by(&curator.name, &sub)
                    .filter(|s| s.curated_by.as_deref() == Some(&curator.name))
                {
                    listed.insert(registered.name.clone(), entry);
                }
            }
        }
        Listings(listed)
    }

    pub(super) fn entry(&self, source: &Source) -> Option<&MarketplaceEntry> {
        self.0.get(&source.name)
    }
}

/// A source's display metadata, and where the plugin it is and its components
/// are, as its checkout and its marketplace entry now declare them. Read at
/// meld, and again whenever a sync or a re-pin moves the checkout (DSC-94,
/// MKT-6).
#[derive(Default)]
pub(super) struct SourceMeta {
    description: Option<String>,
    plugin_version: Option<String>,
    origin: Option<ManifestOrigin>,
    plugin_path: Option<String>,
    plugin_components: Option<ComponentPaths>,
}

impl SourceMeta {
    /// The metadata of `source`, checked out at `dir`. The description of the
    /// marketplace `entry` it was melded for wins over that of the `plugin.json`,
    /// whose version wins over the entry's, as in Claude (MKT-8). The repo's
    /// `mind.toml` wins over a `plugin.json` that describes the same repo, not
    /// over one in a directory of it (MKT-19). Every string is stripped.
    ///
    /// `settled` says that `source.pin` was just chosen, at a meld or a re-pin,
    /// so the entry describes the checkout whatever pin it declares.
    // spec: MKT-6 MKT-8 MKT-10 MKT-19 MKT-27
    pub(super) fn read(
        source: &Source,
        dir: &Path,
        entry: Option<&MarketplaceEntry>,
        settled: bool,
    ) -> Result<SourceMeta> {
        let mindfile = MindToml::load(dir)?;
        let is_authoritative = mindfile.as_ref().is_some_and(|m| m.is_authoritative());
        let repo_description = mindfile.and_then(|m| m.source.description);
        // spec: LNK-7 -- an item link reads no plugin manifest.
        if source.item_path.is_some() {
            return Ok(SourceMeta {
                description: repo_description.map(|d| strip_ansi(&d)),
                ..SourceMeta::default()
            });
        }
        let (plugin_path, plugin_components) = plugin_in(source, dir, entry, settled);
        let plugin_root = match &plugin_path {
            Some(path) => dir.join(path),
            None => dir.to_path_buf(),
        };
        // spec: MKT-2 -- an authoritative mind.toml has the repo's own
        // manifests ignored.
        let reads_manifests = plugin_path.is_some() || !is_authoritative;
        let manifest = reads_manifests
            .then(|| plugin_manifest::find_plugin_manifest(&plugin_root))
            .flatten();
        let origin = if entry.is_some() || plugin_path.is_some() {
            Some(ManifestOrigin::ClaudeMarketplace)
        } else if manifest.is_some() {
            Some(ManifestOrigin::ClaudePlugin)
        } else {
            (reads_manifests && plugin_manifest::find_marketplace_manifest(dir).is_some())
                .then_some(ManifestOrigin::ClaudeMarketplace)
        };
        // One that does not load fails the scan, which reports it.
        let (own_version, own_description) = manifest
            .and_then(|path| plugin_manifest::load_plugin_manifest(&path).ok())
            .map_or((None, None), |m| (m.version, m.description));
        let own_description = if plugin_path.is_some() {
            own_description.or(repo_description)
        } else {
            repo_description.or(own_description)
        };
        let entry_description = entry.and_then(|e| e.description.clone());
        let entry_version = entry.and_then(|e| e.version.clone());
        Ok(SourceMeta {
            description: entry_description
                .or(own_description)
                .map(|d| strip_ansi(&d)),
            plugin_version: own_version.or(entry_version).map(|v| strip_ansi(&v)),
            origin,
            plugin_path,
            plugin_components,
        })
    }

    /// Record the metadata on `source`.
    pub(super) fn apply(self, source: &mut Source) {
        source.description = self.description;
        source.plugin_version = self.plugin_version;
        source.origin = self.origin;
        source.plugin_path = self.plugin_path;
        source.plugin_components = self.plugin_components;
    }

    /// [`Self::apply`] to a source that is already melded, checked out at `dir`.
    /// Returns a note for the user when its marketplace entry, not the checkout,
    /// changes the items it offers.
    // spec: MKT-30
    #[must_use]
    pub(super) fn apply_to_melded(self, source: &mut Source, dir: &Path) -> Option<String> {
        let is_moved = self.plugin_path != source.plugin_path
            || self.plugin_components != source.plugin_components;
        let before = is_moved.then(|| offered(dir, source)).flatten();
        self.apply(source);
        let (before, after) = (before?, offered(dir, source)?);
        let mut changes = Vec::new();
        for (label, one, other) in [("removed", &before, &after), ("added", &after, &before)] {
            let keys: Vec<String> = one.difference(other).cloned().collect();
            if !keys.is_empty() {
                let keys = crate::render::capped_list(&keys, ITEMS_SHOWN);
                changes.push(format!("{label} {keys}"));
            }
        }
        if changes.is_empty() {
            return None;
        }
        Some(format!(
            "note: the entry of {} in {} changes what it offers: {}",
            strip_ansi(&source.name),
            strip_ansi(source.curated_by.as_deref()?),
            changes.join("; ")
        ))
    }
}

/// How many items a note names in each direction.
const ITEMS_SHOWN: usize = 5;

/// The items `source` offers from the checkout at `dir`, `None` when it cannot
/// be scanned.
fn offered(dir: &Path, source: &Source) -> Option<BTreeSet<String>> {
    let mut items = Vec::new();
    let (scanned, _) =
        catalog::collecting_dropped(|| catalog::scan_source_at(dir, source, &mut items));
    scanned.ok()?;
    Some(
        items
            .iter()
            .map(catalog::CatalogItem::display_key)
            .collect(),
    )
}

/// The directory of the plugin `source` is, in the checkout at `dir`, and its
/// components: those of its marketplace entry, once that describes the checkout,
/// else the recorded ones. The directory is `None` when the plugin is the whole
/// repo.
// spec: MKT-22 MKT-27
fn plugin_in(
    source: &Source,
    dir: &Path,
    entry: Option<&MarketplaceEntry>,
    settled: bool,
) -> (Option<String>, Option<ComponentPaths>) {
    if let Some(entry) = entry
        && let PluginSource::External { subdir, pin, .. } = &entry.source
        && (settled || is_at(&source.pin, pin.as_ref()))
        // The marketplace can be ahead of the repo.
        && subdir
            .as_ref()
            .is_none_or(|path| catalog::has_directory(dir, path))
    {
        return (subdir.clone(), entry.components().declared());
    }
    (source.plugin_path.clone(), source.plugin_components.clone())
}

/// Whether a source at `recorded` is where an entry that declares `pin` lists
/// it. Until `curate` applies a new pin the checkout is what an earlier entry
/// described, and so is one the user holds at a commit or a tag.
// spec: MKT-22
fn is_at(recorded: &Pin, pin: Option<&PluginPin>) -> bool {
    match pin {
        Some(PluginPin::Exact(pin)) => same_declared_pin(recorded, pin),
        Some(PluginPin::Named(name)) => same_link_ref(recorded, &Pin::FollowBranch(name.clone())),
        None => !matches!(recorded, Pin::Ref(_) | Pin::Tag(_)),
    }
}
