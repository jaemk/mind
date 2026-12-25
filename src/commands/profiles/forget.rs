//! Disabling a profile and what stays installed afterwards.

use super::*;

/// `forget <source> --profile <NAME>` (PROF-25): disable one enabled profile
/// of a source. NAME leaves the recorded set; each installed item whose
/// recorded reasons are now only disabled profiles, and that is not explicit,
/// is forgotten, except one another installed item depends on, which is kept
/// and named (DEP-60). Kept items lose the disabled name from their reasons,
/// and the snapshot is recomputed from the remaining enabled set (both source
/// fields are cleared when none remains). Removing more than one item goes
/// through `forget`'s glob gate (CLI-42, LIFE-45). A NAME that is not enabled
/// changes nothing.
// spec: PROF-25
pub fn forget_source_profile(
    paths: &Paths,
    source_ref: &str,
    profile: &str,
    yes: bool,
    accept: crate::hook::Accept,
) -> Result<()> {
    let out = crate::render::ctx();
    let names = crate::profile::parse_cli_names(&[profile.to_string()])?;
    let [name] = names.as_slice() else {
        return Err(MindError::InvalidProfileName {
            name: profile.trim().to_string(),
            reason: "forget --profile takes one profile name".to_string(),
        });
    };
    let source_name = resolve_profile_source(paths, source_ref)?;
    let safe_source = strip_ansi(&source_name);
    let registry = Registry::load(paths)?;
    let Some(source) = registry.find(&source_name) else {
        return Err(MindError::SourceNotFound {
            name: source_name,
            near: Vec::new(),
        });
    };
    let recorded: Vec<String> = source.profiles.clone().unwrap_or_default();
    if !recorded.iter().any(|p| p == name) {
        if out.json {
            let mut r = MutationResult::new("forget", source_ref, "no-op");
            r.profiles = Some(recorded);
            return print_json(&r);
        }
        let enabled = if recorded.is_empty() {
            "none".to_string()
        } else {
            recorded.join(", ")
        };
        println!(
            "profile '{name}' is not enabled for {safe_source} (enabled: {enabled}); nothing changed"
        );
        return Ok(());
    }
    let ProfileDisable {
        plan,
        remove,
        kept,
        mut manifest,
        catalog,
    } = resolve_profile_disable(paths, &registry, source, name, true)?;

    if remove.len() > 1 && !yes {
        if !out.json {
            println!(
                "disabling profile '{name}' of {safe_source} would remove {} item(s):",
                remove.len()
            );
            for key in &remove {
                println!("  {} {}", out.warn(), strip_ansi(key));
            }
        }
        // spec: LIFE-45 -- `--json` is non-interactive.
        if !crate::hook::is_tty() || out.json {
            return Err(MindError::ConfirmationRequired {
                action: json_confirmation_action(
                    format!(
                        "disabling profile '{name}' of '{safe_source}' (removes {} items)",
                        remove.len()
                    ),
                    out.json,
                ),
            });
        }
        if !confirm("remove these item(s)?")? {
            println!("cancelled; nothing changed");
            return Ok(());
        }
    }

    // Strip the disabled name from every kept item's reasons; an item kept
    // only for a dependent keeps its reasons, so it stays removable later.
    for (key, reasons) in &plan.strip {
        if let Some(entry) = manifest.items.get_mut(key) {
            entry.profiles = reasons.clone();
        }
    }
    // spec: HOOK-141 -- uninstall hooks see the set that stays enabled.
    let _scope = crate::hook::scope_profiles(crate::hook::ProfileScope {
        source: source_name.to_string(),
        enabled: plan.remaining_enabled.clone().unwrap_or_default(),
        reasons: Default::default(),
    });
    let mut removed: Vec<String> = Vec::new();
    for key in &remove {
        let Some(item) = manifest.items.remove(key) else {
            continue;
        };
        let uninstall_hooks: Vec<&crate::discovery::mindfile::ResolvedHook> =
            item_catalog_match(&catalog, &item)
                .map(|c| c.uninstall_hooks())
                .unwrap_or_default();
        let commit = source.commit.clone().unwrap_or_default();
        if let Err(e) = uninstall_item(paths, &item, &uninstall_hooks, &commit, accept) {
            manifest.items.insert(key.clone(), item);
            // spec: LIFE-48 -- a save failure here must not mask `e`.
            if let Err(se) = manifest.save(paths) {
                warn_manifest_save_also_failed(&se);
            }
            return Err(e);
        }
        let key_display = strip_ansi(key);
        if !out.json {
            println!("{} forgot {key_display}", out.ok());
        }
        removed.push(key_display);
    }
    manifest.save(paths)?;
    let mut registry = Registry::load(paths)?;
    if let Some(s) = registry.sources.iter_mut().find(|s| s.name == source_name) {
        s.profiles = plan.remaining_enabled.clone();
        s.profile_snapshot = plan.new_snapshot.clone();
    }
    registry.save(paths)?;

    let kept_lines: Vec<String> = kept
        .iter()
        .map(|(k, deps)| {
            format!(
                "{} (needed by {})",
                strip_ansi(k),
                deps.iter()
                    .map(|d| strip_ansi(d))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })
        .collect();
    if out.json {
        let mut r = MutationResult::new("forget", source_ref, "disabled");
        r.removed = removed;
        r.kept = kept_lines;
        r.profiles = Some(plan.remaining_enabled.unwrap_or_default());
        return print_json(&r);
    }
    for line in &kept_lines {
        println!("{} kept {line}", out.warn());
    }
    let left = match &plan.remaining_enabled {
        Some(v) if !v.is_empty() => format!("enabled: {}", v.join(", ")),
        _ => "no profile enabled".to_string(),
    };
    println!(
        "{} disabled profile '{name}' of {safe_source} ({left})",
        out.ok()
    );
    Ok(())
}

pub fn forget_source_profile_preview(
    paths: &Paths,
    source_ref: &str,
    profile: &str,
    accept: crate::hook::Accept,
) -> Result<()> {
    let names = crate::profile::parse_cli_names(&[profile.to_string()])?;
    let [name] = names.as_slice() else {
        return Err(MindError::InvalidProfileName {
            name: profile.trim().to_string(),
            reason: "forget --profile takes one profile name".to_string(),
        });
    };
    let source_name = resolve_profile_source(paths, source_ref)?;
    let registry = Registry::load(paths)?;
    let source = registry
        .find(&source_name)
        .ok_or_else(|| MindError::SourceNotFound {
            name: source_name.clone(),
            near: Vec::new(),
        })?;
    let enabled = source.profiles.clone().unwrap_or_default();
    if !enabled.iter().any(|p| p == name) {
        let manifest = Manifest::load(paths)?;
        return preview_removals(
            paths,
            &manifest,
            Vec::new(),
            "forget",
            source_ref,
            accept,
            Some(ProfilePreview {
                source: strip_ansi(&source_name),
                name: strip_ansi(name),
                enabled: false,
                remaining: enabled,
                kept: Vec::new(),
            }),
        );
    }
    let ProfileDisable {
        plan,
        remove,
        kept,
        manifest,
        ..
    } = resolve_profile_disable(paths, &registry, source, name, true)?;
    let extra = ProfilePreview {
        source: strip_ansi(&source_name),
        name: strip_ansi(name),
        enabled: true,
        remaining: plan.remaining_enabled.unwrap_or_default(),
        kept: kept
            .iter()
            .map(|(key, deps)| KeptRow {
                key: strip_ansi(key),
                dependents: deps.iter().map(|d| strip_ansi(d)).collect(),
            })
            .collect(),
    };
    preview_removals(
        paths,
        &manifest,
        remove,
        "forget",
        source_ref,
        accept,
        Some(extra),
    )
}

/// What disabling one profile of a source resolves to (PROF-25), before any
/// gate: the plan, the keys to forget, and the `(key, dependents)` pairs kept
/// because another installed item depends on them (DEP-60).
pub(super) struct ProfileDisable {
    pub(in crate::commands) plan: crate::profile::DisablePlan,
    pub(in crate::commands) remove: Vec<String>,
    pub(in crate::commands) kept: Vec<(String, Vec<String>)>,
    pub(in crate::commands) manifest: Manifest,
    pub(in crate::commands) catalog: Vec<CatalogItem>,
}

/// Resolve disabling `name` on `source` (PROF-25). A broken remaining table
/// (an exact member naming no item, PROF-5) keeps the old snapshot, warning
/// when `warn` is set, so disabling always works.
pub(super) fn resolve_profile_disable(
    paths: &Paths,
    registry: &Registry,
    source: &crate::source::Source,
    name: &str,
    warn: bool,
) -> Result<ProfileDisable> {
    let source_name = &source.name;
    let table = source_profile_table(paths, source)?.unwrap_or_default();
    let remaining: Vec<String> = source
        .profiles
        .iter()
        .flatten()
        .filter(|p| *p != name)
        .cloned()
        .collect();
    let items = scan_one(paths, source)?;
    let (expansion, expand_failed) =
        match crate::profile::expand(&table, &remaining, &items, source_name) {
            Ok(e) => (e, false),
            Err(e) => {
                if warn {
                    crate::render::warn(format!(
                        "could not expand the remaining profiles of {}: {}; keeping its \
                         snapshot unchanged",
                        strip_ansi(source_name),
                        strip_ansi(&e.to_string())
                    ));
                }
                (crate::profile::Expansion::default(), true)
            }
        };
    let manifest = Manifest::load(paths)?;
    let mut plan = {
        let of_source: Vec<&crate::manifest::InstalledItem> = manifest
            .items
            .values()
            .filter(|m| m.source == *source_name)
            .collect();
        crate::profile::disable_plan(source, &of_source, name, &expansion)
    };
    if expand_failed && plan.remaining_enabled.is_some() {
        plan.new_snapshot = source.profile_snapshot.clone();
    }

    // spec: DEP-60 -- an item another installed item (not itself being
    // removed) depends on is kept and named.
    // spec: HOOK-203 -- `source` itself was scanned above.
    let (catalog, _) = catalog::scan_readable(paths, registry);
    let graph = crate::deps::installed_graph(
        &catalog,
        |it| {
            manifest
                .items
                .get(it.key().as_str())
                .is_some_and(|m| m.source == it.source)
        },
        read_item_text,
    );
    let (remove, kept) = keep_needed(&graph, plan.removable.clone());
    Ok(ProfileDisable {
        plan,
        remove,
        kept,
        manifest,
        catalog,
    })
}

/// Split `remove` into the keys that can go and the `(key, dependents)` pairs
/// kept because an installed item outside the removed set depends on them
/// (DEP-60), repeating until no removed key is still needed.
pub(super) fn keep_needed(
    graph: &crate::deps::InstalledGraph,
    mut remove: Vec<String>,
) -> (Vec<String>, Vec<(String, Vec<String>)>) {
    let mut kept: Vec<(String, Vec<String>)> = Vec::new();
    loop {
        let blocked = remove.iter().find_map(|k| {
            let deps: Vec<String> = graph
                .dependents(k)
                .into_iter()
                .filter(|d| !remove.contains(d))
                .collect();
            (!deps.is_empty()).then(|| (k.clone(), deps))
        });
        match blocked {
            Some((k, deps)) => {
                remove.retain(|r| *r != k);
                kept.push((k, deps));
            }
            None => break,
        }
    }
    (remove, kept)
}

/// The installed dependency graph over `manifest` (DEP-60), matching each
/// catalog item by stable identity (source as well as key).
pub(in crate::commands) fn manifest_graph(
    catalog: &[CatalogItem],
    manifest: &Manifest,
) -> crate::deps::InstalledGraph {
    crate::deps::installed_graph(
        catalog,
        |it| {
            manifest
                .items
                .get(it.key().as_str())
                .is_some_and(|m| m.source == it.source)
        },
        read_item_text,
    )
}

/// The profile leftovers of `source` (PROF-37): its installed items that
/// were installed for profiles, are not explicit, are still offered, and are
/// outside the expansion of its enabled set (the recorded names the source
/// still declares; none for a source that is not profile-tracked), minus any
/// another installed item still depends on (DEP-60). Returns manifest keys,
/// sorted. A source that declares no profiles has none. An expansion that
/// fails (PROF-5) is the error: what the enabled set wants is unknown, so
/// nothing can be called a leftover.
// spec: PROF-37
pub(in crate::commands) fn profile_leftovers(
    paths: &Paths,
    catalog: &[CatalogItem],
    manifest: &Manifest,
    graph: &crate::deps::InstalledGraph,
    source: &crate::source::Source,
) -> Result<Vec<String>> {
    let of_source: Vec<&crate::manifest::InstalledItem> = manifest
        .items
        .values()
        .filter(|m| m.source == source.name && !m.profiles.is_empty() && !m.is_explicit())
        .collect();
    if of_source.is_empty() {
        return Ok(Vec::new());
    }
    // A source that stopped declaring profiles altogether says nothing about
    // which items its consumers want, so it has no leftovers.
    if source_profile_table(paths, source)?.is_none_or(|t| t.is_empty()) {
        return Ok(Vec::new());
    }
    let expansion = expand_enabled(paths, source, catalog)?;
    let offered: BTreeSet<String> = catalog
        .iter()
        .filter(|c| c.source == source.name)
        .map(|c| format!("{}:{}", c.kind.as_str(), c.name))
        .collect();
    let mut candidates = crate::profile::leftover_candidates(&of_source, &offered, &expansion);
    // spec: PROF-37 -- the enabled set also wants what its members require,
    // including a member not installed yet (an addition this pass or a later
    // upgrade installs): pruning such an item would only have that install
    // bring it back. A member the consumer forgot (in the snapshot, not
    // installed, PROF-23) wants nothing.
    let snapshot: BTreeSet<&String> = source.profile_snapshot.iter().flatten().collect();
    let roots: Vec<usize> = catalog
        .iter()
        .enumerate()
        .filter(|(_, c)| c.source == source.name)
        .filter(|(_, c)| {
            let bare = format!("{}:{}", c.kind.as_str(), c.name);
            expansion.keys.contains_key(&bare)
                && (!snapshot.contains(&bare)
                    || manifest
                        .items
                        .get(c.key().as_str())
                        .is_some_and(|m| m.source == source.name))
        })
        .map(|(i, _)| i)
        .collect();
    let required: BTreeSet<String> = crate::deps::reachable(catalog, &roots, read_item_text)
        .into_iter()
        .map(|i| &catalog[i])
        .filter(|c| c.source == source.name)
        .map(|c| format!("{}:{}", c.kind.as_str(), c.name))
        .collect();
    candidates.retain(|k| {
        manifest
            .items
            .get(k.as_str())
            .is_none_or(|m| !required.contains(&format!("{}:{}", m.kind.as_str(), m.bare_name)))
    });
    let (mut remove, _kept) = keep_needed(graph, candidates);
    remove.sort();
    Ok(remove)
}
