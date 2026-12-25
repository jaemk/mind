//! Listing the hooks a source or item declares.

use super::*;
use crate::commands::shared::unread_json;
use crate::discovery::catalog;

/// An item's hooks as `hooks list` shows them, `(event, optional, command)`:
/// its lifecycle hooks, then a tool's build hook (HOOK-70), which `hooks run
/// --event build` runs and a failed run of fails the install, so it is listed
/// as required.
// spec: HOOK-104
fn item_hook_rows(
    item: &crate::discovery::catalog::CatalogItem,
) -> Vec<(&'static str, bool, String)> {
    let mut rows: Vec<(&'static str, bool, String)> = item
        .hooks
        .iter()
        .map(|h| (h.event.as_str(), h.optional, h.run.clone()))
        .collect();
    if let Some(build) = item.build.as_deref().filter(|b| !b.trim().is_empty()) {
        rows.push(("build", false, build.to_string()));
    }
    rows
}

/// A source and the items it offers.
type SourceItems<'a> = (&'a Source, Vec<CatalogItem>);

/// The matched sources that can be read, each with its catalog when `scan` says
/// its items are needed. The others are named in a warning and returned, or fail
/// the listing when no source is left.
// spec: HOOK-204
fn read_sources<'a>(
    paths: &Paths,
    matching: Vec<&'a Source>,
    scan: impl Fn(&Source) -> bool,
) -> Result<(Vec<SourceItems<'a>>, Vec<catalog::Unread>)> {
    let mut read = Vec::new();
    let mut unread = Vec::new();
    for source in matching {
        let mut items = Vec::new();
        let result = catalog::check_mindfile(paths, source).and_then(|()| {
            if scan(source) {
                catalog::scan_source(paths, source, &mut items)?;
            }
            Ok(())
        });
        match result {
            Ok(()) => read.push((source, items)),
            Err(e) => unread.push((source.name.clone(), e)),
        }
    }
    if read.is_empty() && !unread.is_empty() {
        return Err(unread.remove(0).1);
    }
    catalog::warn_unread(&unread);
    Ok((read, unread))
}

/// A source hook as `hooks list` shows it.
struct SourceRow {
    hook: ResolvedHook,
    /// The consumer's `--install-hook` command that runs in its place.
    replaced_by: Option<String>,
    /// A curator declares it, not the source.
    curated: bool,
}

/// A source's hooks as `hooks list` shows them. The consumer's override comes
/// first, under each event it covers.
// spec: HOOK-206 HOOK-56
fn source_rows(paths: &Paths, source: &Source) -> Result<Vec<SourceRow>> {
    let dir = source.clone_dir(paths);
    // A source with curated hooks declares none itself (DSC-60).
    let curated = crate::commands::hooks::curated_source_hooks(source, &dir);
    let mut hooks: Vec<(ResolvedHook, bool)> = crate::commands::hooks::source_hooks(source, &dir)?
        .into_iter()
        .map(|h| {
            let curated = curated.contains(&h);
            (h, curated)
        })
        .collect();
    if !hooks.iter().any(|(h, _)| h.event == HookEvent::Items) {
        // spec: HOOK-190 HOOK-196 -- a curator's are recorded on the source.
        hooks.extend(
            crate::hook::items::effective_hooks(paths, source)
                .into_iter()
                .map(|h| {
                    let hook = ResolvedHook {
                        name: Some(h.label),
                        run: h.run,
                        optional: h.optional,
                        event: HookEvent::Items,
                    };
                    (hook, h.curated)
                }),
        );
    }
    let Some(cmd) = source.override_command() else {
        return Ok(hooks
            .into_iter()
            .map(|(hook, curated)| SourceRow {
                hook,
                replaced_by: None,
                curated,
            })
            .collect());
    };
    let covered = |event| match event {
        HookEvent::Install => true,
        HookEvent::Update => hooks.iter().any(|(h, _)| h.event == HookEvent::Update),
        _ => false,
    };
    let mut rows: Vec<SourceRow> = [HookEvent::Install, HookEvent::Update]
        .into_iter()
        .filter(|event| covered(*event))
        .map(|event| {
            let hook = ResolvedHook {
                name: None,
                run: cmd.to_string(),
                optional: false,
                event,
            };
            SourceRow {
                hook,
                replaced_by: None,
                curated: false,
            }
        })
        .collect();
    let replaces = |h: &ResolvedHook| matches!(h.event, HookEvent::Install | HookEvent::Update);
    rows.extend(
        hooks
            .into_iter()
            .filter(|(h, _)| !(replaces(h) && h.run == cmd))
            .map(|(hook, curated)| SourceRow {
                replaced_by: replaces(&hook).then(|| cmd.to_string()),
                hook,
                curated,
            }),
    );
    Ok(rows)
}

/// What the managed policy settles about a hook that no flag accepts, as the
/// `--json` word.
// spec: POL-77 POL-78
fn policy_word(consent: crate::hook::Consent) -> Option<&'static str> {
    match consent {
        crate::hook::Consent::Policy => Some("accepted"),
        crate::hook::Consent::Forbidden => Some("forbidden"),
        crate::hook::Consent::Ask | crate::hook::Consent::Flag => None,
    }
}

/// [`policy_word`] as the end of a text row.
fn policy_suffix(word: Option<&str>) -> String {
    word.map(|w| format!("  ({w} by the managed policy)"))
        .unwrap_or_default()
}

/// List hooks for matching sources (and their installed items) without running.
// spec: HOOK-104 CLI-196 CLI-220
pub(super) fn list_source_hooks(paths: &Paths, target: &str, selector: &str) -> Result<()> {
    let registry = Registry::load(paths)?;
    let manifest = Manifest::load(paths)?;
    let history = load_history(paths);

    let matching: Vec<&Source> = registry
        .sources
        .iter()
        .filter(|s| source_matches_glob(&s.name, selector))
        .collect();

    if matching.is_empty() {
        return Err(registry.not_found(selector));
    }

    let has_items = |s: &Source| manifest.items.values().any(|it| it.source == s.name);
    let (matching, unread) = read_sources(paths, matching, has_items)?;
    let gates = crate::hook::Gates::load(paths, &registry)?;
    let mut sources_json: Vec<SourceHooksJson> = Vec::new();

    for (source, catalog_items) in matching {
        let resolved = source_rows(paths, source)?;
        let gate = gates.source(source);

        // spec: DSC-95 -- `source.name` is attacker-controlled (a local-path
        // meld derives it from directory names).
        println!("source: {}", strip_ansi(&source.name));
        let current = source.commit.as_deref();

        let mut hooks_json: Vec<SourceHookJson> = Vec::new();
        if resolved.is_empty() {
            println!("  (no source-level hooks declared)");
        } else {
            for row in &resolved {
                let SourceRow {
                    hook: h,
                    replaced_by,
                    curated,
                } = row;
                // A replaced hook does not run, so nothing about it is settled.
                let policy =
                    policy_word(gate.consent(false, *curated)).filter(|_| replaced_by.is_none());
                let kind_str = if h.optional { "optional" } else { "required" };
                let event_str = h.event.as_str();
                // spec: HOOK-124 -- an update hook is recorded in the same
                // set as an install hook, so it carries the same
                // pending/last-ran status; an uninstall hook records nothing.
                // spec: HOOK-196 -- an items hook's status is its applied set.
                let status = if replaced_by.is_some() {
                    Some("replaced by --install-hook".to_string())
                } else if h.event == HookEvent::Items {
                    Some(crate::hook::items::status(paths, &manifest, source, &h.run))
                } else {
                    recorded_event(h.event)
                        .map(|rec_event| install_hook_status(source, &h.run, rec_event, current))
                };
                println!(
                    "  [{event_str}] {kind_str}  {:?}  {}{}",
                    h.run,
                    status.as_deref().unwrap_or("(not recorded)"),
                    policy_suffix(policy)
                );
                // spec: HOOK-168
                let last = last_result(&history, &source.name, None, event_str, &h.run);
                if let Some(r) = last {
                    println!("      {}", last_result_text(r, &h.run));
                }
                hooks_json.push(SourceHookJson {
                    event: event_str,
                    required: !h.optional,
                    command: h.run.clone(),
                    status,
                    replaced_by: replaced_by.clone(),
                    policy,
                    last: last.cloned(),
                });
            }
        }

        // Also list the installed items of this source and their hooks.
        let source_items: Vec<&InstalledItem> = manifest
            .items
            .values()
            .filter(|it| it.source == source.name)
            .collect();

        let policy = policy_word(gate.consent(false, false));
        let mut items_json: Vec<ItemHooksJson> = Vec::new();
        for installed in source_items {
            let item_hooks = installed
                .in_catalog(&catalog_items)
                .map(item_hook_rows)
                .unwrap_or_default();

            if !item_hooks.is_empty() {
                println!("  item: {}", installed.display_key());
                let mut item_hooks_json: Vec<ItemHookJson> = Vec::new();
                for (event_str, optional, run) in item_hooks {
                    let kind_str = if optional { "optional" } else { "required" };
                    println!(
                        "    [{event_str}] {kind_str}  {run:?}{}",
                        policy_suffix(policy)
                    );
                    // spec: HOOK-168
                    let key = installed.display_key();
                    let last = last_result(&history, &source.name, Some(&key), event_str, &run);
                    if let Some(r) = last {
                        println!("        {}", last_result_text(r, &run));
                    }
                    item_hooks_json.push(ItemHookJson {
                        event: event_str,
                        required: !optional,
                        command: run,
                        policy,
                        last: last.cloned(),
                    });
                }
                items_json.push(ItemHooksJson {
                    // spec: DSC-95 -- `--json` field.
                    item: installed.display_key(),
                    source: None,
                    hooks: item_hooks_json,
                });
            }
        }

        sources_json.push(SourceHooksJson {
            // spec: DSC-95 -- `--json` field.
            source: strip_ansi(&source.name),
            hooks: hooks_json,
            items: items_json,
        });
    }

    if crate::render::ctx().json {
        emit_json(&HooksListResult {
            schema: 1,
            action: "hooks-list",
            target: target.to_string(),
            sources: sources_json,
            items: Vec::new(),
            errors: unread_json(&unread),
        })?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Item-level hook lister (HOOK-104)
// ---------------------------------------------------------------------------

/// List hooks for matching installed items without running any.
// spec: HOOK-104 CLI-196 CLI-220
pub(super) fn list_item_hooks(
    paths: &Paths,
    target: &str,
    item_ref: &crate::resolve::ItemRef,
) -> Result<()> {
    let manifest = Manifest::load(paths)?;
    let matches = select_installed(&manifest.items, item_ref);

    if matches.is_empty() {
        return Err(MindError::NotInstalled {
            name: item_ref.to_string(),
        });
    }

    let registry = Registry::load(paths)?;
    let history = load_history(paths);

    let matching = registry
        .sources
        .iter()
        .filter(|s| matches.iter().any(|it| it.source == s.name));
    let (read, unread) = read_sources(paths, matching.collect(), |_| true)?;
    let gates = crate::hook::Gates::load(paths, &registry)?;
    let mut items_json: Vec<ItemHooksJson> = Vec::new();

    for installed in matches {
        if unread.iter().any(|(name, _)| *name == installed.source) {
            continue;
        }
        // spec: DSC-95 -- `installed.source` is attacker-controlled.
        println!(
            "item: {} (source {})",
            installed.display_key(),
            strip_ansi(&installed.source)
        );

        let hooks = read
            .iter()
            .filter(|(s, _)| s.name == installed.source)
            .find_map(|(_, items)| installed.in_catalog(items))
            .map(item_hook_rows)
            .unwrap_or_default();

        let policy = policy_word(gates.named(&installed.source).consent(false, false));
        let mut hooks_json: Vec<ItemHookJson> = Vec::new();
        if hooks.is_empty() {
            println!("  (no hooks declared)");
        } else {
            for (event_str, optional, run) in hooks {
                let kind_str = if optional { "optional" } else { "required" };
                println!(
                    "  [{event_str}] {kind_str}  {run:?}{}",
                    policy_suffix(policy)
                );
                // spec: HOOK-168
                let key = installed.display_key();
                let last = last_result(&history, &installed.source, Some(&key), event_str, &run);
                if let Some(r) = last {
                    println!("      {}", last_result_text(r, &run));
                }
                hooks_json.push(ItemHookJson {
                    event: event_str,
                    required: !optional,
                    command: run,
                    policy,
                    last: last.cloned(),
                });
            }
        }

        items_json.push(ItemHooksJson {
            // spec: DSC-95 -- `--json` field.
            item: installed.display_key(),
            source: Some(strip_ansi(&installed.source)),
            hooks: hooks_json,
        });
    }

    if crate::render::ctx().json {
        emit_json(&HooksListResult {
            schema: 1,
            action: "hooks-list",
            target: target.to_string(),
            sources: Vec::new(),
            items: items_json,
            errors: unread_json(&unread),
        })?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Hook history (HOOK-167)
// ---------------------------------------------------------------------------
