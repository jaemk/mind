//! Items new to a source since the last upgrade, for whole sources and profiles.

use std::collections::{BTreeSet, HashMap, HashSet};

use serde::Serialize;

use crate::discovery::catalog;
use crate::discovery::catalog::CatalogItem;
use crate::error::Result;
use crate::kind::ItemKind;
use crate::manifest::{InstalledIndex, Manifest};
use crate::paths::Paths;
use crate::sanitize::strip_ansi;
use crate::source::{Registry, Source};

use super::collisions::AgentLinks;
use super::learn::{
    Clobber, InstallFlow, LearnTarget, LeftOut, Selection, learn_collecting, learn_selected,
};
use super::profiles::{
    ProfileInstall, ProfileMember, ProfilePlan, apply_profile_plan, plan_profile_install,
    source_profile_table,
};
use super::upgrade::NewItems;

/// One profile addition an `upgrade` proposes (PROF-21), as the report and the
/// `--json` result's `profile_additions` carry it.
#[derive(Serialize, Debug, PartialEq, Eq, Clone)]
pub(super) struct ProfileAddition {
    /// The effective `kind:name` key the item installs under.
    pub(super) key: String,
    pub(super) source: String,
    /// The enabled profiles the item is a member of.
    pub(super) profiles: Vec<String>,
}

/// One snapshot key that left its source's expansion (PROF-22), as the report
/// and the `--json` result's `profile_departures` carry it.
#[derive(Serialize, Debug, PartialEq, Eq, Clone)]
pub(super) struct ProfileDeparture {
    /// The effective `kind:name` key when the item is installed or still
    /// offered, else the bare snapshot key.
    pub(super) key: String,
    pub(super) source: String,
    /// The profile(s) it left: the installed item's recorded reasons, else the
    /// source's enabled set before this pass.
    pub(super) profiles: Vec<String>,
    pub(super) installed: bool,
    /// `mind forget <key>`, when the item is installed for profiles only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) forget: Option<String>,
}

/// What the upgrade pass's profile tracking found (PROF-21..24): the
/// fresh additions still to install under the gate, per source, and what was
/// reported and already persisted.
#[derive(Default)]
pub(super) struct ProfileTracking {
    /// Per source: the plan of its fresh (not installed) additions.
    pub(super) plans: Vec<(String, ProfilePlan)>,
    pub(super) additions: Vec<ProfileAddition>,
    /// Closure items the additions pull in beyond the members themselves.
    extra_closure: usize,
    pub(super) departures: Vec<ProfileDeparture>,
    /// Fresh additions recorded as seen without installing (`--ignore-new`).
    pub(super) ignored: Vec<NewItem>,
    /// Fresh additions left out of this run (`--skip-new`).
    pub(super) skipped: usize,
    /// The sources whose enabled profiles did not expand (PROF-43).
    pub(super) unexpanded: Vec<String>,
}

impl ProfileTracking {
    pub(super) fn has_additions(&self) -> bool {
        !self.plans.is_empty()
    }
}

/// The installed entry of `source_name` whose stable identity is the bare
/// snapshot key `bare` (`kind:name`), if any.
fn installed_by_bare_key<'a>(
    manifest: &'a Manifest,
    source_name: &str,
    bare: &str,
) -> Option<&'a crate::manifest::InstalledItem> {
    let (kind_word, name) = bare.split_once(':')?;
    let kind = ItemKind::parse(kind_word)?;
    manifest
        .items
        .values()
        .find(|m| m.source == source_name && m.kind == kind && m.bare_name == name)
}

/// Report each snapshot key that left the source's expansion (PROF-22).
fn report_departures(
    name: &str,
    departures: &[String],
    recorded: &[String],
    manifest: &Manifest,
    catalog: &[CatalogItem],
    leftovers: &[String],
    tracking: &mut ProfileTracking,
) {
    let safe_source = strip_ansi(name);
    for bare in departures {
        // spec: PROF-22 -- reported once, then dropped from the snapshot.
        let entry = installed_by_bare_key(manifest, name, bare);
        let key = match entry {
            Some(e) => e.key().as_str().to_string(),
            None => catalog
                .iter()
                .find(|c| c.source == name && format!("{}:{}", c.kind.as_str(), c.name) == *bare)
                .map(|c| c.key().as_str().to_string())
                .unwrap_or_else(|| bare.clone()),
        };
        let safe_key = strip_ansi(&key);
        let profiles = match entry {
            Some(e) if !e.profiles.is_empty() => e.profiles.clone(),
            _ => recorded.to_vec(),
        };
        // spec: PROF-39 -- a leftover of a pruning source goes with this pass.
        let to_prune = entry.is_some_and(|e| leftovers.iter().any(|k| *k == e.key().as_str()));
        let forget = entry
            .filter(|e| !e.is_explicit() && !to_prune)
            .map(|_| format!("mind forget {}", crate::sanitize::shell_quote(&safe_key)));
        let mut line = format!(
            "{safe_key} left profile {} of {safe_source}",
            profiles.join(", ")
        );
        if to_prune {
            line.push_str("; to prune (the source declares `prune`)");
        } else if entry.is_some() {
            line.push_str("; it stays installed");
        }
        if let Some(cmd) = &forget {
            line.push_str(&format!("; run `{cmd}` to remove it"));
        }
        crate::render::note(format!("note: {line}"));
        tracking.departures.push(ProfileDeparture {
            key: safe_key,
            source: safe_source.to_string(),
            profiles,
            installed: entry.is_some(),
            forget,
        });
    }
}

/// Handle one source's additions: snapshot and tag the ones already installed,
/// then queue, skip, or ignore the fresh ones per `mode`.
// spec: PROF-21 LIFE-55
fn track_additions(
    paths: &Paths,
    name: &str,
    kept: Vec<String>,
    mode: NewItems,
    preview: bool,
    tracking: &mut ProfileTracking,
) -> Result<()> {
    let safe_source = strip_ansi(name);
    let selection = crate::profile::Selection {
        include_default: false,
        named: kept,
        all: false,
    };
    let req = ProfileInstall {
        source_name: name,
        selection: &selection,
        learn_patterns: &[],
        only_missing_from_snapshot: true,
        replace: false,
    };
    let plan = plan_profile_install(paths, &req)?;
    let ProfilePlan {
        declared,
        enabled,
        all_enabled,
        members,
        reasons,
        pending,
        trees,
        expansion,
        replace,
    } = plan;
    let (present, fresh): (Vec<ProfileMember>, Vec<ProfileMember>) =
        members.into_iter().partition(|m| m.is_installed());
    if !present.is_empty() && !preview {
        // An addition already installed is snapshotted and tagged, not
        // proposed (PROF-21).
        let now = ProfilePlan {
            declared: declared.clone(),
            enabled: enabled.clone(),
            all_enabled: all_enabled.clone(),
            members: present,
            reasons: std::collections::BTreeMap::new(),
            pending: Vec::new(),
            trees: Vec::new(),
            expansion: expansion.clone(),
            replace,
        };
        apply_profile_plan(
            paths,
            name,
            &now,
            InstallFlow {
                yes: true,
                clobber: Clobber::Error,
                accept: crate::hook::Accept::default(),
            },
            true,
        )?;
    }
    if fresh.is_empty() {
        return Ok(());
    }
    match mode {
        NewItems::Install => {}
        NewItems::Skip => {
            tracking.skipped += fresh.len();
            return Ok(());
        }
        NewItems::Ignore => {
            let keys: Vec<String> = fresh.iter().filter_map(|m| m.bare_key.clone()).collect();
            let mut registry = Registry::load(paths)?;
            if let Some(s) = registry.sources.iter_mut().find(|s| s.name == name) {
                crate::profile::record_applied(s, &[], &keys);
                if !preview {
                    registry.save(paths)?;
                }
            }
            tracking.ignored.extend(fresh.iter().map(|m| NewItem {
                key: strip_ansi(&m.target.key),
                source: safe_source.to_string(),
            }));
            return Ok(());
        }
    }
    for m in &fresh {
        tracking.additions.push(ProfileAddition {
            key: strip_ansi(&m.target.key),
            source: safe_source.to_string(),
            profiles: m.profiles.iter().cloned().collect(),
        });
    }
    tracking.extra_closure += pending.len().saturating_sub(fresh.len());
    tracking.plans.push((
        name.to_string(),
        ProfilePlan {
            declared,
            enabled,
            all_enabled,
            members: fresh,
            reasons,
            pending,
            trees,
            expansion,
            replace,
        },
    ));
    Ok(())
}

/// The upgrade pass's profile tracking (PROF-5, PROF-21..24), run for each
/// profile-tracked source in `sources` before the gate.
///
/// For each source: an enabled profile the source no longer declares is
/// dropped from the recorded set with a warning (PROF-24); the remaining set
/// is expanded against `catalog` (a source whose set does not expand is warned
/// about and left as it is, PROF-43) and diffed against the snapshot. A
/// departed key is reported once
/// and removed from the snapshot, never uninstalled (PROF-22); both of those
/// are persisted now, whatever the gate later decides. An addition that is
/// already installed is snapshotted and tagged now; the rest are returned for
/// the caller to install under its gate, and stay out of the snapshot until
/// they do (PROF-21). A member the consumer forgot is still in the snapshot,
/// so it is not an addition (PROF-23).
///
/// `mode` (LIFE-55) decides what happens to the fresh additions: returned for
/// the gate, left out (`Skip`), or snapshotted without installing (`Ignore`).
/// A departure whose manifest key is in `leftovers` is pruned by the pass
/// (PROF-39), so its line says so instead of naming `mind forget`.
// spec: PROF-5 PROF-21 PROF-22 PROF-23 PROF-24 LIFE-55
pub(super) fn track_profiles_for_upgrade(
    paths: &Paths,
    sources: &[String],
    catalog: &[CatalogItem],
    mode: NewItems,
    leftovers: &[String],
    preview: bool,
) -> Result<ProfileTracking> {
    let mut tracking = ProfileTracking::default();
    for name in sources {
        let mut registry = Registry::load(paths)?;
        let Some(source) = registry.find(name) else {
            continue;
        };
        if !source.is_profile_tracked() {
            continue;
        }
        let table = source_profile_table(paths, source)?.unwrap_or_default();
        let recorded: Vec<String> = source.profiles.clone().unwrap_or_default();
        let (kept, dropped): (Vec<String>, Vec<String>) = recorded
            .iter()
            .cloned()
            .partition(|p| table.contains_key(p));
        let safe_source = strip_ansi(name);
        // spec: PROF-43 -- the maintainer's mistake: nothing is recorded, so
        // the pass after the fix tracks every change since.
        let expansion = match crate::profile::expand(&table, &kept, catalog, name) {
            Ok(expansion) => expansion,
            Err(e) => {
                crate::render::warn(format!(
                    "could not expand the enabled profiles of {safe_source}: {}; its installed \
                     items still upgrade, but profile changes are not applied",
                    strip_ansi(&e.to_string())
                ));
                tracking.unexpanded.push(name.clone());
                continue;
            }
        };
        for p in &dropped {
            // spec: PROF-24
            let action = if preview {
                "would be removed from"
            } else {
                "removed from"
            };
            crate::render::warn(format!(
                "profile '{}' is no longer declared by {safe_source}; {action} its enabled profiles",
                strip_ansi(p)
            ));
        }
        let snapshot: Vec<String> = source.profile_snapshot.clone().unwrap_or_default();
        let diff = crate::profile::diff(&snapshot, &expansion);

        let manifest = Manifest::load(paths)?;
        report_departures(
            name,
            &diff.departures,
            &recorded,
            &manifest,
            catalog,
            leftovers,
            &mut tracking,
        );
        if !dropped.is_empty() || !diff.departures.is_empty() {
            if let Some(s) = registry.sources.iter_mut().find(|s| s.name == *name) {
                s.profiles = Some(kept.clone());
                s.profile_snapshot = Some(
                    snapshot
                        .iter()
                        .filter(|k| !diff.departures.contains(k))
                        .cloned()
                        .collect(),
                );
            }
            if !preview {
                registry.save(paths)?;
            }
        }

        if diff.additions.is_empty() || kept.is_empty() {
            continue;
        }
        track_additions(paths, name, kept, mode, preview, &mut tracking)?;
    }
    Ok(tracking)
}

/// The key the whole snapshot records an item by: `kind:name`, or
/// `kind:plugin:name` for an item of a plugin of a marketplace.
// spec: LIFE-53 MKT-23
fn snapshot_key(kind: ItemKind, plugin: Option<&str>, name: &str) -> String {
    match plugin {
        Some(plugin) => format!("{}:{plugin}:{name}", kind.as_str()),
        None => format!("{}:{name}", kind.as_str()),
    }
}

fn whole_key(item: &CatalogItem) -> String {
    snapshot_key(item.kind, item.plugin.as_deref(), &item.name)
}

/// The keys of `snapshot` the source still offers as `items`. A key without a
/// plugin that no item has is the first item of its kind and name: the one an
/// older `mind` meant, which knew no other, or what a repo that became a
/// marketplace had.
// spec: LIFE-54 MKT-23
fn still_offered(snapshot: &[String], items: &[&CatalogItem]) -> BTreeSet<String> {
    let current: HashSet<String> = items.iter().map(|c| whole_key(c)).collect();
    let mut first: HashMap<String, &CatalogItem> = HashMap::new();
    for c in items {
        first
            .entry(snapshot_key(c.kind, None, &c.name))
            .or_insert(c);
    }
    snapshot
        .iter()
        .filter_map(|k| {
            if current.contains(k) {
                return Some(k.clone());
            }
            first.get(k).map(|c| whole_key(c))
        })
        .collect()
}

/// Mark whole-tracked (LIFE-53) every source that is not yet tracked (by
/// profile or whole) and whose catalog items are all installed, recording
/// their keys. An agent left out because one of another plugin has its link
/// (MKT-23) counts as installed. `catalog` is the full catalog when the caller
/// has one; `None` scans each candidate source, passing over one that fails to
/// scan (the verb's own scan reports it).
// spec: LIFE-53
pub(super) fn record_whole_sources(paths: &Paths, catalog: Option<&[CatalogItem]>) -> Result<()> {
    let manifest = Manifest::load(paths)?;
    let sources_installed: HashSet<&str> =
        manifest.items.values().map(|m| m.source.as_str()).collect();
    let is_candidate = |s: &Source| {
        !s.is_profile_tracked()
            && s.whole_snapshot.is_none()
            && sources_installed.contains(s.name.as_str())
    };
    let mut registry = Registry::load(paths)?;
    let scanned: Vec<CatalogItem>;
    let catalog = match catalog {
        Some(catalog) => catalog,
        None => {
            let candidates = registry.sources.iter().filter(|s| is_candidate(s));
            scanned = candidates
                .flat_map(|s| catalog::scan_one_strict(paths, s).unwrap_or_default())
                .collect();
            &scanned
        }
    };
    let installed = InstalledIndex::new(&manifest, catalog);
    let links = AgentLinks::new(&manifest, catalog);
    let mut changed = false;
    for source in registry.sources.iter_mut().filter(|s| is_candidate(s)) {
        let items: Vec<&CatalogItem> = catalog.iter().filter(|c| c.source == source.name).collect();
        let mut whole = !items.is_empty();
        for c in &items {
            whole = whole && (installed.get(c).is_some() || links.taken(paths, c)?.is_some());
        }
        if !whole {
            continue;
        }
        let keys: BTreeSet<String> = items.iter().map(|c| whole_key(c)).collect();
        source.whole_snapshot = Some(keys.into_iter().collect());
        changed = true;
    }
    if changed {
        registry.save(paths)?;
    }
    Ok(())
}

/// One item new to a whole-tracked source (LIFE-54), as the upgrade report
/// and the `--json` result's `new_items` / `ignored_new_items` carry it.
#[derive(Serialize, Debug, PartialEq, Eq, Clone)]
pub(super) struct NewItem {
    /// The effective `kind:name` key the item installs under.
    pub(super) key: String,
    pub(super) source: String,
}

/// What the upgrade pass's whole-source tracking found (LIFE-54, LIFE-55).
#[derive(Default)]
pub(super) struct WholeTracking {
    /// Per source: the fresh additions still to install under the gate.
    pub(super) targets: Vec<(String, Vec<LearnTarget>)>,
    pub(super) additions: Vec<NewItem>,
    /// Recorded as seen without installing (`--ignore-new`).
    pub(super) ignored: Vec<NewItem>,
    /// Left out of this run (`--skip-new`).
    pub(super) skipped: usize,
    /// Recorded as seen without installing: agents whose link one of another
    /// plugin has (MKT-23).
    pub(super) left_out: Vec<LeftOut>,
}

/// The upgrade pass's whole-source tracking (LIFE-54, LIFE-55), run for each
/// whole-tracked source in `sources` before the gate.
///
/// A catalog key not in the snapshot is new. One already installed (learned by
/// hand) joins the snapshot now; the rest are returned to install under the
/// gate, recorded as seen (`Ignore`), or left alone (`Skip`). A snapshot key no
/// longer in the catalog is dropped. Snapshot changes are persisted now,
/// whatever the gate later decides; a fresh addition joins the snapshot only
/// once it installs. An agent that cannot install next to the one of another
/// plugin (MKT-23) joins it now, so it is reported once.
// spec: LIFE-54 LIFE-55 MKT-23
pub(super) fn track_whole_for_upgrade(
    paths: &Paths,
    sources: &[String],
    catalog: &[CatalogItem],
    mode: NewItems,
    preview: bool,
) -> Result<WholeTracking> {
    let mut tracking = WholeTracking::default();
    if sources.is_empty() {
        return Ok(tracking);
    }
    let manifest = Manifest::load(paths)?;
    let installed = InstalledIndex::new(&manifest, catalog);
    let mut links = AgentLinks::new(&manifest, catalog);
    let mut registry = Registry::load(paths)?;
    let mut changed = false;
    for name in sources {
        let Some(source) = registry.sources.iter_mut().find(|s| s.name == *name) else {
            continue;
        };
        let Some(snapshot) = source.whole_snapshot.clone() else {
            continue;
        };
        // Every item forgotten: the consumer no longer installs this source.
        if !manifest.items.values().any(|m| m.source == *name) {
            source.whole_snapshot = None;
            changed = true;
            continue;
        }
        let items: Vec<&CatalogItem> = catalog.iter().filter(|c| c.source == *name).collect();
        let mut next = still_offered(&snapshot, &items);
        let safe_source = strip_ansi(name);
        let mut fresh: Vec<LearnTarget> = Vec::new();
        for c in items {
            let key = whole_key(c);
            if next.contains(&key) {
                continue;
            }
            let item = NewItem {
                key: c.display_key(),
                source: safe_source.clone(),
            };
            match (installed.get(c).is_some(), mode) {
                (true, _) => {
                    next.insert(key);
                }
                (false, NewItems::Install) => {
                    if let Some(conflict) = links.take(paths, c)? {
                        next.insert(key);
                        tracking.left_out.push(LeftOut::LinkTaken(conflict));
                        continue;
                    }
                    fresh.push(LearnTarget {
                        source: name.clone(),
                        key: c.key().as_str().to_string(),
                    });
                    tracking.additions.push(item);
                }
                (false, NewItems::Ignore) => {
                    next.insert(key);
                    tracking.ignored.push(item);
                }
                (false, NewItems::Skip) => tracking.skipped += 1,
            }
        }
        let next: Vec<String> = next.into_iter().collect();
        if next != snapshot {
            source.whole_snapshot = Some(next);
            changed = true;
        }
        if !fresh.is_empty() {
            tracking.targets.push((name.clone(), fresh));
        }
    }
    if changed && !preview {
        registry.save(paths)?;
    }
    Ok(tracking)
}

/// Install the whole-tracked additions (LIFE-54) through the learn path, so
/// their dependency closure comes with them, and add each one that installed
/// to its source's snapshot. A failure part-way still records what installed.
pub(super) fn apply_whole_additions(
    paths: &Paths,
    tracking: &WholeTracking,
    flow: InstallFlow,
    collect: bool,
) -> Result<Vec<String>> {
    let mut installed_keys = Vec::new();
    let mut failure = None;
    for (source_name, targets) in &tracking.targets {
        let before: HashSet<String> = Manifest::load(paths)?.items.keys().cloned().collect();
        let result = if collect {
            learn_collecting(paths, Selection::ExactMany(targets), flow).map(drop)
        } else {
            learn_selected(paths, Selection::ExactMany(targets), false, flow)
        };
        let manifest = Manifest::load(paths)?;
        installed_keys.extend(
            manifest
                .items
                .keys()
                .filter(|k| !before.contains(*k))
                .cloned(),
        );
        let landed: Vec<String> = targets
            .iter()
            .filter_map(|t| manifest.items.get(&t.key))
            .map(|m| snapshot_key(m.kind, m.plugin.as_deref(), &m.bare_name))
            .collect();
        let mut registry = Registry::load(paths)?;
        if let Some(source) = registry.sources.iter_mut().find(|s| s.name == *source_name) {
            let mut snap: BTreeSet<String> = source
                .whole_snapshot
                .take()
                .unwrap_or_default()
                .into_iter()
                .collect();
            snap.extend(landed);
            source.whole_snapshot = Some(snap.into_iter().collect());
            registry.save(paths)?;
        }
        if let Err(e) = result {
            failure = Some(e);
            break;
        }
    }
    match failure {
        Some(e) => Err(e),
        None => Ok(installed_keys),
    }
}

/// The new-items sections of the upgrade report (LIFE-54, LIFE-55).
pub(super) fn print_whole_additions(tracking: &WholeTracking) {
    let out = crate::render::ctx();
    if !tracking.additions.is_empty() {
        let n = tracking.additions.len();
        println!(
            "{n} new {} in sources installed whole:\n",
            if n == 1 { "item" } else { "items" }
        );
        for a in &tracking.additions {
            println!(
                "  {} {} {}",
                out.warn(),
                a.key,
                out.dim(&format!("[{}]", a.source))
            );
        }
        println!();
    }
}

/// The notes for new items an upgrade did not propose (LIFE-55): skipped ones
/// come back next time, ignored ones do not.
pub(super) fn note_unproposed_new_items(skipped: usize, ignored: &[NewItem], preview: bool) {
    if skipped > 0 {
        let action = if preview { "would skip" } else { "skipped" };
        crate::render::note(format!(
            "note: {action} {skipped} new item(s) (--skip-new); the next upgrade offers them again"
        ));
    }
    for i in ignored {
        let action = if preview { "would ignore" } else { "ignored" };
        // Source-qualified, so it cannot be ambiguous with a same-named item
        // in another melded source.
        crate::render::note(format!(
            "note: {action} new item {} from {} (--ignore-new); run `mind learn {}` to install it",
            i.key,
            i.source,
            crate::sanitize::shell_quote(&format!("{}#{}", i.source, i.key))
        ));
    }
}

/// The profile-additions section of the upgrade report (PROF-21).
pub(super) fn print_profile_additions(tracking: &ProfileTracking) {
    if tracking.additions.is_empty() {
        return;
    }
    let out = crate::render::ctx();
    let n = tracking.additions.len();
    println!(
        "{n} {} newly in an enabled profile:\n",
        if n == 1 { "item is" } else { "items are" }
    );
    for a in &tracking.additions {
        println!(
            "  {} {} {}  (profile {})",
            out.warn(),
            a.key,
            out.dim(&format!("[{}]", a.source)),
            a.profiles.join(", ")
        );
    }
    if tracking.extra_closure > 0 {
        println!(
            "  plus {} dependency item(s) they require",
            tracking.extra_closure
        );
    }
    println!();
}

#[cfg(test)]
mod tests {
    use super::super::test_support::catalog_skill;
    use super::*;

    fn of_plugin(name: &str, plugin: &str) -> CatalogItem {
        CatalogItem {
            plugin: Some(plugin.to_string()),
            ..catalog_skill(name, "s", Some(plugin))
        }
    }

    #[test]
    fn a_snapshot_key_without_a_plugin_is_the_first_item_of_that_name() {
        // spec: LIFE-54 MKT-23
        let (a, b, solo) = (
            of_plugin("setup", "a"),
            of_plugin("setup", "b"),
            catalog_skill("solo", "s", None),
        );
        let items = [&a, &b, &solo];
        let keys = |snapshot: &[&str]| -> Vec<String> {
            let snapshot: Vec<String> = snapshot.iter().map(|s| s.to_string()).collect();
            still_offered(&snapshot, &items).into_iter().collect()
        };
        assert_eq!(
            keys(&["skill:setup", "skill:solo"]),
            ["skill:a:setup", "skill:solo"]
        );
        assert_eq!(keys(&["skill:b:setup"]), ["skill:b:setup"]);
        // Dropped upstream, or of another kind.
        assert!(keys(&["skill:c:setup", "skill:gone", "rule:setup"]).is_empty());
    }
}
