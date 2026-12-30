//! `mind forget` and `mind prune`.

use std::collections::BTreeSet;

use serde::Serialize;

use crate::discovery::catalog;
use crate::error::{MindError, Result};
use crate::manifest::Manifest;
use crate::paths::Paths;
use crate::resolve::{is_glob, parse_item_ref, select_installed};
use crate::sanitize::{display_path, strip_ansi};
use crate::source::Registry;

use super::homes::clone_dir_checked;
use super::learn::uninstall_item;
use super::missing_deps::missing_dependencies;
use super::profiles::{manifest_graph, profile_leftovers};
use super::shared::{
    MutationResult, confirm, item_uninstall_plan, print_json, warn_manifest_save_also_failed,
};

/// What a removal reports under and how it was confirmed: the verb that
/// names it in the output, what it was asked to remove, and the flags.
#[derive(Clone, Copy)]
struct Removal<'a> {
    /// `forget` or `prune`.
    action: &'static str,
    /// The item ref or source filter echoed in the output, or `*` for all.
    target: &'a str,
    yes: bool,
    force: bool,
    accept: crate::hook::Accept,
}

impl<'a> Removal<'a> {
    /// A `forget` of what the user has already confirmed.
    fn confirmed(target: &'a str, accept: crate::hook::Accept) -> Self {
        Removal {
            action: "forget",
            target,
            yes: true,
            force: true,
            accept,
        }
    }
}

/// `mind forget <item>` — uninstall one item, or many via a glob.
///
/// When `unmanaged` is true, removal is scoped to unmanaged lobe items only
/// (UNM-7/UNM-8). `item_ref` may be `None` to remove every unmanaged item.
/// When `unmanaged` is false, behavior is unchanged: `item_ref` is required.
pub fn forget(
    paths: &Paths,
    item_ref: Option<&str>,
    unmanaged: bool,
    dropped: bool,
    yes: bool,
    force: bool,
    accept: crate::hook::Accept,
) -> Result<()> {
    if unmanaged {
        return forget_unmanaged_bulk(paths, item_ref, yes);
    }
    if dropped {
        // spec: CLI-245
        let manifest = Manifest::load(paths)?;
        let keys = dropped_item_keys(paths, &manifest, item_ref, None)?;
        let removal = Removal {
            action: "forget",
            target: item_ref.unwrap_or("*"),
            yes,
            force,
            accept,
        };
        return forget_dropped(paths, manifest, keys, removal);
    }

    let mut manifest = Manifest::load(paths)?;
    // clap guarantees `item_ref` is Some without --unmanaged or --dropped.
    let item_ref = item_ref.expect("item_ref required without --unmanaged or --dropped");
    let keys = forget_ref_keys(paths, &manifest, item_ref, yes)?;
    if keys.is_empty() {
        // An exact ref that named an unmanaged item, already removed.
        return Ok(());
    }
    let removal = Removal {
        action: "forget",
        target: item_ref,
        yes,
        force,
        accept,
    };
    forget_keys(paths, &mut manifest, keys, removal)
}

/// `forget` of the installed item with exactly this manifest key, without
/// asking.
// spec: TUI-20
pub(crate) fn forget_item(paths: &Paths, key: &str, accept: crate::hook::Accept) -> Result<()> {
    let mut manifest = Manifest::load(paths)?;
    if !manifest.items.contains_key(key) {
        return Err(MindError::NotInstalled {
            name: strip_ansi(key),
        });
    }
    let keys = vec![key.to_string()];
    forget_keys(paths, &mut manifest, keys, Removal::confirmed(key, accept))
}

/// `forget` of every item installed from the source of exactly this name,
/// without asking.
// spec: TUI-26
pub(crate) fn forget_source_items(
    paths: &Paths,
    source: &str,
    accept: crate::hook::Accept,
) -> Result<()> {
    let mut manifest = Manifest::load(paths)?;
    let of_source = manifest.items.iter().filter(|(_, it)| it.source == source);
    let keys: Vec<String> = of_source.map(|(key, _)| key.clone()).collect();
    if keys.is_empty() {
        return Err(MindError::NotInstalled {
            name: format!("{}#*", strip_ansi(source)),
        });
    }
    forget_keys(
        paths,
        &mut manifest,
        keys,
        Removal::confirmed(source, accept),
    )
}

/// `forget` of the unmanaged item with exactly this `kind:name` key, without
/// asking. An installed item of the same key stays.
// spec: UNM-6
pub(crate) fn forget_unmanaged_item(paths: &Paths, key: &str) -> Result<()> {
    let scanned = crate::unmanaged::scan(paths, &Manifest::load(paths)?)?;
    let found = scanned.iter().find(|it| it.key().as_str() == key);
    let item = found.ok_or_else(|| MindError::NotInstalled {
        name: strip_ansi(key),
    })?;
    forget_unmanaged_single(item, key, true)
}

/// Preview the same managed selection as forget; an exact miss may select an
/// unmanaged item, just as the removal path does.
pub fn forget_preview(
    paths: &Paths,
    item_ref: Option<&str>,
    unmanaged: bool,
    dropped: bool,
    accept: crate::hook::Accept,
) -> Result<()> {
    let manifest = Manifest::load(paths)?;
    let parsed = item_ref.map(parse_item_ref).transpose()?;
    if unmanaged {
        let scanned = crate::unmanaged::scan(paths, &manifest)?;
        let items = crate::unmanaged::select(&scanned, parsed.as_ref());
        // spec: UNM-7
        if items.is_empty()
            && let Some(name) = item_ref
        {
            return Err(MindError::NotInstalled { name: name.into() });
        }
        return preview_unmanaged(&items, item_ref.unwrap_or("*"));
    }
    if dropped {
        let keys = dropped_item_keys(paths, &manifest, item_ref, None)?;
        let target = item_ref.unwrap_or("*");
        return preview_removals(paths, &manifest, keys, "forget", target, accept, None);
    }
    let target = item_ref.expect("clap requires an item");
    let parsed = parsed.expect("clap requires an item");
    let keys = if is_glob(&parsed.name) {
        let matches = select_installed(&manifest.items, &parsed);
        if matches.is_empty() {
            return Err(MindError::NotInstalled {
                name: parsed.to_string(),
            });
        }
        matches.iter().map(|i| i.key().into()).collect()
    } else {
        match crate::resolve::resolve_installed(&manifest.items, &parsed) {
            Ok(item) => vec![item.key().into()],
            Err(MindError::NotInstalled { .. }) => {
                let scanned = crate::unmanaged::scan(paths, &manifest)?;
                let item = crate::unmanaged::resolve(&scanned, &parsed)?;
                return preview_unmanaged(&[item], target);
            }
            Err(e) => return Err(e),
        }
    };
    preview_removals(paths, &manifest, keys, "forget", target, accept, None)
}

pub fn prune_preview(
    paths: &Paths,
    source: Option<&str>,
    accept: crate::hook::Accept,
) -> Result<()> {
    let manifest = Manifest::load(paths)?;
    let keys = prune_keys(paths, &manifest, source)?;
    let target = source.unwrap_or("*");
    preview_removals(paths, &manifest, keys, "prune", target, accept, None)
}

/// The `--json` document of a removal preview. Field order is key order.
// spec: CLI-153 CLI-264
#[derive(Serialize)]
struct PreviewJson<'a, R> {
    schema: u32,
    action: &'a str,
    target: &'a str,
    outcome: &'static str,
    items: &'a [R],
    hooks: Vec<crate::hook::consent::PreviewRow>,
    #[serde(flatten)]
    managed: Option<ManagedPreview>,
}

/// What only a preview of managed items reports.
#[derive(Serialize)]
struct ManagedPreview {
    catalog_complete: bool,
    profile: Option<ProfilePreview>,
}

#[derive(Serialize)]
struct UnmanagedRow {
    key: String,
    paths: Vec<String>,
    managed: bool,
}

#[derive(Serialize)]
struct ManagedRow {
    key: String,
    source: String,
    store: String,
    links: Vec<String>,
    dependents: Vec<String>,
    managed: bool,
}

/// The profile a `forget --profile` preview would disable.
#[derive(Serialize)]
pub(super) struct ProfilePreview {
    pub(super) source: String,
    pub(super) name: String,
    /// Whether the profile is enabled now.
    pub(super) enabled: bool,
    pub(super) remaining: Vec<String>,
    pub(super) kept: Vec<KeptRow>,
}

/// An item the disable keeps because installed items depend on it.
#[derive(Serialize)]
pub(super) struct KeptRow {
    pub(super) key: String,
    pub(super) dependents: Vec<String>,
}

/// What `forget --unmanaged` prints when every lobe item is `mind`'s.
const NO_UNMANAGED: &str = "no unmanaged items; nothing to forget";

fn preview_unmanaged(items: &[&crate::unmanaged::UnmanagedItem], target: &str) -> Result<()> {
    let rows: Vec<UnmanagedRow> = items
        .iter()
        .map(|item| UnmanagedRow {
            key: item.display_key(),
            paths: item.paths.iter().map(|p| display_path(p)).collect(),
            managed: false,
        })
        .collect();
    if crate::render::ctx().json {
        return print_json(&PreviewJson {
            schema: 1,
            action: "forget",
            target,
            outcome: "dry-run",
            items: &rows,
            hooks: Vec::new(),
            managed: None,
        });
    }
    if rows.is_empty() {
        println!("{NO_UNMANAGED}");
        return Ok(());
    }
    println!("Preview: these unmanaged files or directories would be removed:");
    for row in &rows {
        println!("  {}: {}", row.key, row.paths.join(", "));
    }
    Ok(())
}

/// Warn about each source in `unread` that one of `keys` came from: the
/// removal runs without its items' uninstall hooks. A directory that is gone
/// has nothing to run them in and gets no warning.
// spec: HOOK-203
fn warn_unread_items(
    paths: &Paths,
    registry: &Registry,
    manifest: &Manifest,
    keys: &[String],
    unread: &[(String, MindError)],
) {
    for (name, err) in unread {
        let concerned = keys.iter().any(|k| manifest.items[k].source == *name)
            && registry
                .find(name)
                .is_some_and(|s| s.clone_dir(paths).is_dir());
        if concerned {
            crate::render::warn(format!(
                "could not read {}'s items, so uninstall hooks they declare do not run, and \
                 dependents are not listed: {}",
                strip_ansi(name),
                // spec: CLI-279
                crate::sanitize::strip_ansi_lines(err.to_string().trim_end())
            ));
        }
    }
}

// spec: CLI-264 -- use the same selected keys and catalog as the removal,
// but only render the plan; neither hooks nor deletion are invoked.
pub(super) fn preview_removals(
    paths: &Paths,
    manifest: &Manifest,
    keys: Vec<String>,
    action: &'static str,
    target: &str,
    accept: crate::hook::Accept,
    profile: Option<ProfilePreview>,
) -> Result<()> {
    let registry = Registry::load(paths)?;
    let (catalog, unread) = catalog::scan_readable(paths, &registry);
    let catalog_complete = unread.is_empty();
    warn_unread_items(paths, &registry, manifest, &keys, &unread);
    let graph = crate::deps::installed_graph(
        &catalog,
        |it| {
            manifest
                .items
                .get(it.key().as_str())
                .is_some_and(|m| m.source == it.source)
        },
        catalog::read_item_text,
    );
    let gates = crate::hook::Gates::load(paths, &registry)?;
    let mut hooks = Vec::new();
    let mut sources = BTreeSet::new();
    let mut rows = Vec::new();
    for key in &keys {
        let item = &manifest.items[key];
        let resolved = item
            .in_catalog(&catalog)
            .map(|c| c.uninstall_hooks())
            .unwrap_or_default();
        let commit = registry
            .find(&item.source)
            .and_then(|s| s.commit.clone())
            .unwrap_or_default();
        hooks.extend(item_uninstall_plan(
            paths, &gates, item, &resolved, &commit, accept,
        ));
        sources.insert(item.source.clone());
        rows.push(ManagedRow {
            key: item.display_key(),
            source: strip_ansi(&item.source),
            store: display_path(&paths.mind_home.join(&item.store)),
            links: item.links.iter().map(|p| strip_ansi(p)).collect(),
            dependents: graph
                .dependents(key)
                .iter()
                .map(|d| strip_ansi(d))
                .collect(),
            managed: true,
        });
    }
    for source in &sources {
        hooks.extend(crate::hook::items::planned(
            paths,
            &registry,
            [source.as_str()],
            crate::hook::items::PlanWhen::Touched,
            accept,
        ));
    }
    if crate::render::ctx().json {
        let hook_rows = hooks.iter().map(|h| h.preview_row()).collect();
        return print_json(&PreviewJson {
            schema: 1,
            action,
            target,
            outcome: "dry-run",
            items: &rows,
            hooks: hook_rows,
            managed: Some(ManagedPreview {
                catalog_complete,
                profile,
            }),
        });
    }
    if rows.is_empty() && profile.is_none() {
        println!("{}", no_dropped(action));
        return Ok(());
    }
    println!("Preview: {action} would remove {} item(s):", rows.len());
    if let Some(profile) = &profile {
        println!(
            "  profile {} of {} (enabled: {}, remaining: {})",
            profile.name,
            profile.source,
            profile.enabled,
            profile.remaining.join(", ")
        );
        for kept in &profile.kept {
            println!(
                "  kept {} (needed by {})",
                kept.key,
                kept.dependents.join(", ")
            );
        }
    }
    if !catalog_complete {
        println!("Source scan failed; dependents and hooks may be incomplete.");
    }
    for row in &rows {
        println!("  {} (store: {})", row.key, row.store);
        for link in &row.links {
            println!("    link: {link}");
        }
        for dep in &row.dependents {
            println!("    dependent: {dep}");
        }
    }
    if !hooks.is_empty() {
        print!("{}", crate::hook::consent::render(&hooks));
    }
    Ok(())
}

/// `mind prune [<source>]` -- remove every installed item that is no longer
/// part of a melded source: the `forget --dropped` set (CLI-245) plus each
/// source's profile leftovers (PROF-37, PROF-38), narrowed to the items whose
/// recorded source matches the `source` filter. A dropped item's uninstall
/// hooks and dependents are read from its source's catalog, which no longer
/// lists it, so none run and no dependents gate applies. A leftover is still
/// offered: its uninstall hooks run under `accept`, and one another installed
/// item depends on is never in the set.
// spec: CLI-261 PROF-38
pub fn prune(
    paths: &Paths,
    source: Option<&str>,
    yes: bool,
    accept: crate::hook::Accept,
) -> Result<()> {
    let manifest = Manifest::load(paths)?;
    let keys = prune_keys(paths, &manifest, source)?;
    let removal = Removal {
        action: "prune",
        target: source.unwrap_or("*"),
        yes,
        force: false,
        accept,
    };
    forget_dropped(paths, manifest, keys, removal)
}

fn prune_keys(paths: &Paths, manifest: &Manifest, source: Option<&str>) -> Result<Vec<String>> {
    if let Some(sel) = source {
        crate::resolve::validate_source_selector(sel)?;
        // The filter matches the source an item was installed from, so an
        // unmelded source's items still match; it must name something.
        let registry = Registry::load(paths)?;
        let matches = |name: &str| crate::resolve::source_matches_glob(name, sel);
        if !manifest.items.values().any(|it| matches(&it.source))
            && !registry.sources.iter().any(|s| matches(&s.name))
        {
            return Err(registry.not_found(sel));
        }
    }
    let mut keys = dropped_item_keys(paths, manifest, None, source)?;
    for key in all_profile_leftovers(paths, manifest, source)? {
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    keys.sort();
    Ok(keys)
}

/// The profile leftovers (PROF-37) of every melded source with a clone on
/// disk, or only of those matching the CLI-231 `filter`, for `prune`
/// (PROF-38). A source whose enabled set does not expand (PROF-5), or that
/// cannot be scanned (CLI-283), is warned about and contributes nothing.
fn all_profile_leftovers(
    paths: &Paths,
    manifest: &Manifest,
    filter: Option<&str>,
) -> Result<Vec<String>> {
    let registry = Registry::load(paths)?;
    let sources: Vec<&crate::source::Source> = registry
        .sources
        .iter()
        .filter(|s| filter.is_none_or(|f| crate::resolve::source_matches_glob(&s.name, f)))
        .filter(|s| {
            manifest
                .items
                .values()
                .any(|m| m.source == s.name && !m.profiles.is_empty())
        })
        .filter(|s| clone_dir_checked(paths, s).is_ok_and(|d| d.is_dir()))
        .collect();
    if sources.is_empty() {
        return Ok(Vec::new());
    }
    let (catalog, unread) = catalog::scan_melded(paths, &registry);
    let graph = manifest_graph(&catalog, manifest);
    let mut keys: Vec<String> = Vec::new();
    for s in sources {
        if unread.iter().any(|(name, _)| *name == s.name) {
            continue;
        }
        match profile_leftovers(paths, &catalog, manifest, &graph, s) {
            Ok(found) => keys.extend(found),
            Err(e) => crate::render::warn(format!(
                "could not expand the enabled profiles of {}: {}; keeping its items",
                strip_ansi(&s.name),
                strip_ansi(&e.to_string())
            )),
        }
    }
    Ok(keys)
}

/// Remove `keys`, reporting under `action` and `target`: the CLI-245 dropped
/// set for `forget --dropped`, plus the profile leftovers (PROF-38) for
/// `prune`.
fn forget_dropped(
    paths: &Paths,
    mut manifest: Manifest,
    keys: Vec<String>,
    removal: Removal<'_>,
) -> Result<()> {
    let out = crate::render::ctx();
    let Removal { action, target, .. } = removal;
    if keys.is_empty() {
        if out.json {
            return print_json(&MutationResult::new(action, target, "no-op"));
        }
        println!("{}", no_dropped(action));
        return Ok(());
    }
    forget_keys(paths, &mut manifest, keys, removal)
}

/// What `prune` and `forget --dropped`, and their previews, print when no item
/// would go.
fn no_dropped(action: &str) -> &'static str {
    match action {
        "prune" => "no dropped items or profile leftovers; nothing to prune",
        _ => "no dropped items; nothing to forget",
    }
}

/// The installed items `forget --dropped` removes (CLI-245): those whose
/// source is no longer melded, or whose melded source's catalog has no item
/// with the same stable identity. An item of a melded source with no clone on
/// disk, or that cannot be scanned (CLI-283), is kept. `item_ref` narrows the
/// set like a `forget` glob, and `source` (a CLI-231 filter) to items whose
/// recorded source it matches.
fn dropped_item_keys(
    paths: &Paths,
    manifest: &Manifest,
    item_ref: Option<&str>,
    source: Option<&str>,
) -> Result<Vec<String>> {
    let registry = Registry::load(paths)?;
    let (catalog, mut unread) = catalog::scan_each(paths, &registry);
    // spec: CLI-283 -- a filter naming the source that failed asked about it.
    // One whose directory is gone keeps its items, as below.
    if let Some(sel) = source.filter(|sel| !is_glob(sel))
        && let Some(i) = unread.iter().position(|(name, e)| {
            crate::resolve::source_matches(name, sel)
                && !matches!(e, MindError::LinkedSourceGone { .. })
        })
    {
        return Err(unread.remove(i).1);
    }
    catalog::warn_unread(&unread);
    let candidates: Vec<&crate::manifest::InstalledItem> = match item_ref {
        Some(r) => select_installed(&manifest.items, &parse_item_ref(r)?),
        None => manifest.items.values().collect(),
    };
    let offered = crate::manifest::CatalogIndex::new(&catalog);
    let mut keys: Vec<String> = candidates
        .into_iter()
        .filter(|m| source.is_none_or(|sel| crate::resolve::source_matches_glob(&m.source, sel)))
        .filter(|m| match registry.find(&m.source) {
            None => true,
            // spec: DSC-123 -- an item skipped for an unreadable manifest is
            // still shipped, not dropped.
            Some(s) => {
                clone_dir_checked(paths, s).is_ok_and(|d| d.is_dir())
                    // A scan error must not make every item look dropped.
                    && !unread.iter().any(|(name, _)| *name == s.name)
                    && offered.get(m).is_none()
                    && !catalog::dropped_as_unreadable(&m.source, m.kind, &m.bare_name)
            }
        })
        .map(|m| m.key().into())
        .collect();
    keys.sort();
    Ok(keys)
}

/// The manifest keys an explicit `forget <ref>` names. A glob uninstalls every
/// installed match (mirroring `learn`'s selection); an exact ref honors the
/// kind prefix and source qualifier and errors on an ambiguous bare name (e.g.
/// one shared by a skill and an agent). An exact ref naming only an unmanaged
/// lobe item removes that item here and returns no keys.
fn forget_ref_keys(
    paths: &Paths,
    manifest: &Manifest,
    item_ref: &str,
    yes: bool,
) -> Result<Vec<String>> {
    let parsed = &parse_item_ref(item_ref)?;
    Ok(if is_glob(&parsed.name) {
        let matches = select_installed(&manifest.items, parsed);
        if matches.is_empty() {
            return Err(MindError::NotInstalled {
                name: parsed.to_string(),
            });
        }
        matches.iter().map(|it| it.key().into()).collect()
    } else {
        match crate::resolve::resolve_installed(&manifest.items, parsed) {
            Ok(it) => vec![it.key().into()],
            // UNM-4: an exact ref that names no managed item may name an
            // unmanaged lobe item; a glob never sweeps unmanaged entries.
            Err(MindError::NotInstalled { .. }) => {
                let unmanaged_items = crate::unmanaged::scan(paths, manifest)?;
                let item = crate::unmanaged::resolve(&unmanaged_items, parsed)?;
                forget_unmanaged_single(item, item_ref, yes)?;
                Vec::new()
            }
            Err(e) => return Err(e),
        }
    })
}

/// Remove the installed items `keys` (CLI-40..42): confirm a multi-item
/// removal, warn about dependents of a single one (DEP-60), run each item's
/// uninstall hooks, and save the manifest. `action` names the verb in the
/// output (`forget` or `prune`).
fn forget_keys(
    paths: &Paths,
    manifest: &mut Manifest,
    keys: Vec<String>,
    removal: Removal<'_>,
) -> Result<()> {
    let out = crate::render::ctx();
    let Removal {
        action,
        target: item_ref,
        yes,
        force,
        accept,
    } = removal;
    // HOOK-82/86: an item's uninstall hooks (when declared) run before its files
    // are removed, in declaration order. They are read from the live source
    // catalog (nothing is recorded for them, HOOK-84); a source no longer
    // registered or an item gone from its catalog yields no hook, and removal
    // proceeds.
    let registry = Registry::load(paths)?;
    let (catalog, unread) = catalog::scan_readable(paths, &registry);
    warn_unread_items(paths, &registry, manifest, &keys, &unread);

    // CLI-42: removing more than one item (typically a glob that matched more
    // broadly than intended) lists the matches and confirms first. `--yes` skips;
    // a non-TTY run without `--yes` refuses rather than removing silently.
    if keys.len() > 1 && !yes {
        if !out.json {
            println!("{action} would remove {} item(s):", keys.len());
            for key in &keys {
                // spec: DSC-95
                println!("  {} {}", out.warn(), crate::sanitize::strip_ansi(key));
            }
        }
        // spec: LIFE-45 -- B1: `--json` is non-interactive (mirrors DEP-60).
        if !crate::hook::is_tty() || out.json {
            return Err(MindError::ConfirmationRequired {
                action: format!("removing {} items", keys.len()),
            });
        }
        // `out.json` already returned above; this branch is TTY-only.
        if !confirm("remove these item(s)?")? {
            println!("cancelled; nothing removed");
            return Ok(());
        }
    }

    // DEP-60: for a single-item forget, warn about installed items that depend on
    // the item being removed. The check only applies to the single-item path
    // (keys.len() == 1); the glob path already handled its CLI-42 confirmation.
    let mut confirmed_broken = false;
    if keys.len() == 1 {
        let removed_key = &keys[0];
        // Match by stable identity (source as well as key): a key-only match
        // would pick up an uninstalled same-key twin from another source.
        let graph = crate::deps::installed_graph(
            &catalog,
            |it| {
                manifest
                    .items
                    .get(it.key().as_str())
                    .is_some_and(|m| m.source == it.source)
            },
            catalog::read_item_text,
        );
        let dependents = graph.dependents(removed_key);
        if !dependents.is_empty() && !yes && !force {
            // spec: DSC-95 -- sanitize each field before composing, not
            // the finished line.
            let removed_display = crate::sanitize::strip_ansi(removed_key);
            if !out.json {
                println!(
                    "{} removing {removed_display} will break the following installed items that depend on it:",
                    out.warn()
                );
                for dep in &dependents {
                    println!("  {}", crate::sanitize::strip_ansi(dep));
                }
            }
            // C3 / DEP-60: json mode is non-interactive; treat it like non-TTY
            // for this destructive confirmation. A missing --yes/--force refuses
            // with ConfirmationRequired regardless of whether a real TTY is attached.
            if !crate::hook::is_tty() || out.json {
                return Err(MindError::ConfirmationRequired {
                    action: format!(
                        "removing {removed_display} (has {} dependent(s))",
                        dependents.len()
                    ),
                });
            }
            if !confirm("remove anyway?")? {
                println!("cancelled; nothing removed");
                return Ok(());
            }
            confirmed_broken = true;
        }
    }

    let mut removed: Vec<String> = Vec::new();
    let mut removed_items: Vec<crate::manifest::InstalledItem> = Vec::new();
    // spec: CLI-226 -- a BTreeSet (not HashSet) so the per-source forget hints
    // below print in a deterministic order rather than HashSet's random
    // iteration order.
    let mut removed_sources: BTreeSet<String> = BTreeSet::new();
    for key in keys {
        let item = manifest.items.remove(&key).expect("key from manifest");
        let uninstall_hooks: Vec<&crate::discovery::mindfile::ResolvedHook> = item
            .in_catalog(&catalog)
            .map(|c| c.uninstall_hooks())
            .unwrap_or_default();
        let commit = registry
            .find(&item.source)
            .and_then(|s| s.commit.clone())
            .unwrap_or_default();
        // A hook failure stops here, leaving this item (and the rest) installed;
        // the manifest is saved with what remains.
        if let Err(e) = uninstall_item(paths, &item, &uninstall_hooks, &commit, accept) {
            manifest.items.insert(key.clone(), item);
            // spec: LIFE-48 -- a save failure here must not mask `e`.
            if let Err(se) = manifest.save(paths) {
                warn_manifest_save_also_failed(&se);
            }
            return Err(e);
        }
        removed_sources.insert(item.source.clone());
        removed_items.push(item);
        // spec: DSC-95 -- the display copy pushed for `--json`'s
        // `removed` array and the human line are sanitized; `key` itself stays
        // raw (used above to key `manifest.items`).
        let key_display = crate::sanitize::strip_ansi(&key);
        removed.push(key_display.clone());
        if !out.json {
            let verb = if action == "prune" {
                "pruned"
            } else {
                "forgot"
            };
            println!("{} {verb} {key_display}", out.ok());
        }
    }
    manifest.save(paths)?;
    // spec: DEP-65 -- the prompt already listed what a confirmed removal breaks.
    if !confirmed_broken {
        for m in missing_dependencies(&catalog, manifest, |m| removed_sources.contains(&m.source)) {
            if removed_items.iter().any(|i| i.is_install_of(m.dependency)) {
                eprintln!("warning: {m}");
            }
        }
    }
    // spec: LNK-5 -- a forget that empties an item-link instance leaves it
    // registered; point at `unmeld` to drop the source itself.
    for src_name in &removed_sources {
        if registry
            .find(src_name)
            .is_some_and(|s| s.item_path.is_some())
            && !manifest.items.values().any(|it| &it.source == src_name)
        {
            // spec: CLI-225 -- `src_name` is an item-link source identity,
            // which `is_safe_manifest_path` allows to carry a `'` (via the
            // `#<path>` segment), so a bare single-quote frame breaks out.
            // Route through `shell_quote` (which supplies its own quoting)
            // instead of hand-framing it.
            let quoted_src = crate::sanitize::shell_quote(src_name);
            eprintln!(
                "hint: item link {} has nothing installed; run `mind unmeld {quoted_src}` to drop it",
                strip_ansi(src_name)
            );
        }
    }
    if out.json {
        let mut result = MutationResult::new(action, item_ref, "removed");
        result.removed = removed;
        return print_json(&result);
    }
    Ok(())
}

/// `forget` of a single unmanaged lobe item (UNM-4/5): remove the lobe entry
/// itself after a prompt that states it is not managed by mind. There is no
/// store copy or manifest entry, so the manifest is left untouched.
fn forget_unmanaged_single(
    item: &crate::unmanaged::UnmanagedItem,
    item_ref: &str,
    yes: bool,
) -> Result<()> {
    let out = crate::render::ctx();
    // spec: DSC-95 -- sanitize each path before joining, not the
    // joined string after (an unterminated escape in one path would
    // otherwise consume the remaining paths in the list).
    let where_ = item
        .paths
        .iter()
        .map(|p| display_path(p))
        .collect::<Vec<_>>()
        .join(", ");
    // UNM-5: always state explicitly that the item is not mind-managed and that
    // removal deletes the user's own file or directory. This is the disclosure
    // that immediately precedes deletion of the user's OWN files, so it must
    // use the sanitized key like every other print site (DSC-95).
    if !out.json {
        println!(
            "{} {} is not managed by mind: it is your own file or directory at {where_}, not a mind install. Removing it deletes it.",
            out.warn(),
            item.display_key()
        );
    }
    if !yes {
        // spec: LIFE-45 -- B1: `--json` is non-interactive (mirrors DEP-60);
        // this is the worst-case site (UNM-5): without this, `--json` on a TTY
        // would delete the user's own unmanaged file with zero consent.
        if !crate::hook::is_tty() || out.json {
            // spec: DSC-95
            return Err(MindError::ConfirmationRequired {
                action: format!("removing unmanaged {}", item.display_key()),
            });
        }
        if !confirm("remove this unmanaged item?")? {
            println!("cancelled; nothing removed");
            return Ok(());
        }
    }
    item.remove()?;
    if out.json {
        let mut result = MutationResult::new("forget", item_ref, "removed");
        result.removed = vec![item.display_key()];
        return print_json(&result);
    }
    println!("{} forgot {} (unmanaged)", out.ok(), item.display_key());
    Ok(())
}

/// `forget --unmanaged [<ref>]` — bulk removal of unmanaged lobe items (UNM-7/8).
///
/// Selects every unmanaged item matching the optional `item_ref` (`None` = all),
/// lists them, confirms once (stating they are not managed and deletion is real),
/// then removes each. The manifest is never mutated (UNM-4).
// spec: UNM-7 UNM-8
fn forget_unmanaged_bulk(paths: &Paths, item_ref: Option<&str>, yes: bool) -> Result<()> {
    let out = crate::render::ctx();
    let manifest = Manifest::load(paths)?;
    let scanned = crate::unmanaged::scan(paths, &manifest)?;

    // Parse the ref (if given) and select matching items.
    let parsed = item_ref.map(parse_item_ref).transpose()?;
    let matched = crate::unmanaged::select(&scanned, parsed.as_ref());

    let sentinel = item_ref.unwrap_or("*");
    if matched.is_empty() {
        // spec: UNM-7
        if let Some(name) = item_ref {
            return Err(MindError::NotInstalled { name: name.into() });
        }
        if out.json {
            return print_json(&MutationResult::new("forget", sentinel, "no-op"));
        }
        println!("{NO_UNMANAGED}");
        return Ok(());
    }

    // UNM-8: list the matched items, then a SINGLE confirm stating they are not
    // managed by mind and that removal deletes the user's own files/directories.
    if !out.json {
        println!(
            "{} forget --unmanaged would remove {} unmanaged item(s):",
            out.warn(),
            matched.len()
        );
        for item in &matched {
            println!("  {} {}", out.warn(), item.display_key());
        }
        println!(
            "{} these items are NOT managed by mind: removing them deletes your own files or directories, not symlinks.",
            out.warn()
        );
    }
    if !yes {
        // spec: LIFE-45 -- B1: `--json` is non-interactive (mirrors DEP-60).
        if !crate::hook::is_tty() || out.json {
            return Err(MindError::ConfirmationRequired {
                action: format!("removing {} unmanaged items", matched.len()),
            });
        }
        if !confirm("remove these unmanaged items?")? {
            println!("cancelled; nothing removed");
            return Ok(());
        }
    }

    // Remove each matched item's paths. The manifest is NOT mutated (UNM-4).
    let mut removed: Vec<String> = Vec::new();
    for item in &matched {
        item.remove()?;
        removed.push(item.display_key());
        if !out.json {
            println!("{} forgot {} (unmanaged)", out.ok(), item.display_key());
        }
    }

    if out.json {
        let mut result = MutationResult::new("forget", sentinel, "removed");
        result.removed = removed;
        return print_json(&result);
    }
    Ok(())
}
