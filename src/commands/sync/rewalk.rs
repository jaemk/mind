//! The DSC-57 / MKT-7 re-walk: meld nested and marketplace sources newly
//! listed by a registered source.

use super::*;

// Collect the nested specs now, before mutably borrowing the registry.
// DSC-61: carry each entry's curator-supplied configuration so a newly
// discovered nested source is melded with the same gate/apply behavior as
// a fresh meld. Hooks resolve against the super-source's mind.toml path.
struct NestedTodo {
    spec: String,
    alias: Option<String>,
    curated: CuratedConfig,
    /// The entry's declared item-link kind (DSC-100), carried so a
    /// re-walk registers a curated file link exactly as a fresh meld
    /// would.
    item_kind: Option<ItemKind>,
    /// The curator whose list named this entry (STO-82), recorded on
    /// the source the re-walk registers.
    curator: String,
    /// Auth-failure policy for this entry (DSC-68). Carried so the re-walk
    /// loop can handle auth failures the same way as meld (DSC-68 requires
    /// the same behavior applies during sync).
    on_auth_failure: Option<crate::discovery::mindfile::OnAuthFailure>,
    /// The marketplace entry this came from, whose directory and metadata the
    /// registered source takes (MKT-8, MKT-19).
    plugin: Option<plugin_manifest::MarketplaceEntry>,
}

/// Re-walk each registered source's refreshed `[discover].sources` and
/// marketplace manifest, and meld any newly listed source not already
/// registered. Register-only (the DSC-54 default) and cycle-safe by the DSC-38
/// guards. Only adds; a nested source dropped upstream stays registered.
pub(super) fn rewalk_nested(
    env: &SyncEnv<'_>,
    registry: &mut Registry,
    sync_skipped: &mut Vec<SkippedEntry>,
) -> Result<()> {
    let nested = collect_nested(env.paths, registry)?;
    meld_nested(env, registry, sync_skipped, nested)
}

/// The nested and marketplace entries every registered source lists.
fn collect_nested(paths: &Paths, registry: &Registry) -> Result<Vec<NestedTodo>> {
    let mut nested: Vec<NestedTodo> = Vec::new();
    for s in &registry.sources {
        // spec: LNK-8 -- an item-link instance curates nothing; its repo's
        // [discover].sources is not walked.
        if s.item_path.is_some() {
            continue;
        }
        let clone_dir = s.clone_dir(paths);
        let toml_path = clone_dir.join("mind.toml");
        let Some(mt) = MindToml::load(&clone_dir).ok().flatten() else {
            continue;
        };
        let Some(discover) = mt.discover else {
            continue;
        };
        for ns in discover.sources {
            // spec: DSC-88 -- the same lift a fresh meld applies, so
            // `add-roots` is gated by DSC-60 exactly like `roots`.
            let curated = curated_config_for(&ns, &toml_path)?;
            // Read before `ns` is consumed below.
            let ns_alias = ns.namespace.clone();
            // spec: DSC-100 -- the entry's `kind =`, same parse as meld's.
            let ns_kind = ns.item_kind(&toml_path)?;
            nested.push(NestedTodo {
                spec: ns.source,
                alias: ns_alias,
                curated,
                item_kind: ns_kind,
                curator: s.name.clone(), // spec: STO-82
                on_auth_failure: ns.on_auth_failure,
                plugin: None,
            });
        }
    }
    // MKT-7/DSC-57: also re-walk .claude-plugin/marketplace.json from registered
    // sources. For each marketplace source, add newly-listed plugin entries that
    // are not already registered. Additive only: a removed entry stays registered
    // (removal is an explicit `unmeld`). Cycle-safe via the visited set below.
    for s in &registry.sources {
        // spec: LNK-8 -- an item-link instance's marketplace manifest (if
        // its repo ships one) is bypassed, not re-walked.
        if s.item_path.is_some() {
            continue;
        }
        let clone_dir = s.clone_dir(paths);
        // An authoritative mind.toml suppresses the marketplace manifest (MKT-2).
        let is_authoritative_source = MindToml::load(&clone_dir)
            .ok()
            .flatten()
            .is_some_and(|m| m.is_authoritative());
        if is_authoritative_source {
            continue;
        }
        let marketplace_path = plugin_manifest::marketplace_manifest_path(&clone_dir);
        if !marketplace_path.is_file() {
            continue;
        }
        // Skip parse errors during sync re-walk (advisory; a bad manifest
        // was already surfaced at meld time).
        let Ok(manifest) = plugin_manifest::load_marketplace_manifest(&marketplace_path) else {
            continue;
        };
        for entry in manifest.into_entries() {
            // In-repo plugins are scan roots in catalog/, not sub-melded. spec: MKT-14
            if matches!(entry.source, plugin_manifest::PluginSource::InRepo { .. }) {
                continue;
            }
            // spec: MKT-20 -- the meld reported an entry mind cannot fetch.
            let Some(repo_spec) = marketplace_entry_spec(&entry, &clone_dir) else {
                continue;
            };
            nested.push(NestedTodo {
                spec: repo_spec,
                alias: Some(entry.name.clone()),
                // spec: MKT-9 -- the entry's pin, as at meld.
                curated: plugin_config(&entry),
                item_kind: None, // a marketplace entry is a repo, never an item link
                curator: s.name.clone(), // spec: STO-82 (MKT-7)
                on_auth_failure: None,
                plugin: Some(entry),
            });
        }
    }
    Ok(nested)
}

/// Meld each entry not already registered, honoring its auth-failure policy
/// and skipping a failed clone (DSC-68, DSC-79).
fn meld_nested(
    env: &SyncEnv<'_>,
    registry: &mut Registry,
    sync_skipped: &mut Vec<SkippedEntry>,
    nested: Vec<NestedTodo>,
) -> Result<()> {
    let SyncEnv {
        paths,
        policy,
        prefer_ssh,
    } = *env;
    // Seed the cycle guard with every registered source so an existing one
    // is skipped without a clone attempt (same identity+URL key as
    // meld_recursive).
    let mut visited: HashSet<String> = registry
        .sources
        .iter()
        .map(|s| format!("{}|{}", s.name, s.url))
        .collect();
    let mut discovered = 0usize;
    for todo in nested {
        // spec: STO-58 -- resolve the nested source under its effective alias
        // so an already-registered aliased instance is recognized.
        // spec: CLI-216 -- the already-registered guard is a lookup; the
        // meld_recursive call below is the parse that may clone.
        if let Ok(mut s) = parse_spec_quiet(&todo.spec)
            && {
                s.apply_alias(todo.alias.clone());
                true
            }
            && registry.find(&s.name).is_some()
        {
            continue;
        }
        // spec: DSC-68 -- auth failures during the sync re-walk honor
        // on-auth-failure the same way as the nested-source loop in
        // meld_recursive. Without on-auth-failure, the error propagates
        // as a generic git error (hard failure).
        let todo_alias = todo.alias.clone();
        let todo_kind = todo.item_kind;
        let todo_curator = todo.curator.clone();
        // No consumer roots, add-roots (DSC-88: gated, carried via
        // todo.curated), flat-skills, pin, or install hook on a re-walk.
        match meld_recursive(
            &mut MeldState {
                paths,
                registry,
                visited: &mut visited,
                policy,
                // sync is non-TTY: its hooks take the HOOK-22 skip path
                accept: crate::hook::Accept::default(),
                prefer_ssh,
                skipped: sync_skipped,
                accept_newer_mind: false, // spec: DSC-116 -- no one to ask; refuse
            },
            MeldRequest {
                alias: todo.alias,
                yes: true, // sync re-walk is non-interactive (no collision prompt)
                curated: Some(todo.curated),
                roots: todo.plugin.as_ref().map(plugin_roots).unwrap_or_default(),
                item_kind: todo_kind,           // spec: DSC-100
                curated_by: Some(todo_curator), // spec: STO-82
                ..MeldRequest::new(&todo.spec, &mut MeldProfiles::None)
            },
        ) {
            Ok(n) => {
                discovered += n;
                if let Some(entry) = &todo.plugin {
                    label_plugin(registry, &todo.spec, entry);
                }
            }
            Err(e) if git::is_auth_failure(&e) => {
                // spec: STO-58 -- match the aliased identity the nested source
                // registers under.
                // spec: CLI-216 -- quiet: naming a clone that already failed.
                let entry_name = entry_name(&todo.spec, todo_alias.clone());
                // spec: DSC-70 -- on-auth-failure only covers the entry's own
                // clone failure. If the entry is already in the registry, it
                // cloned successfully and the failure came from a descendant;
                // propagate it unchanged.
                if registry.find(&entry_name).is_some() {
                    return Err(e);
                }
                let Some(cfg) = &todo.on_auth_failure else {
                    return Err(e);
                };
                // spec: DSC-69 -- always warn to stderr regardless of --json mode
                for line in auth_failure_lines(&entry_name, cfg) {
                    eprintln!("{line}");
                }
                if cfg.action == AuthFailureAction::Skip {
                    sync_skipped.push(SkippedEntry {
                        source: entry_name,
                        reason: "auth_failure".into(),
                    });
                    continue;
                }
                return Err(e);
            }
            // spec: HOOK-172 -- a hook stop is not a clone failure.
            Err(e) if e.is_hook_stop() => return Err(e),
            // spec: DSC-79 -- the same non-auth clone-failure skip applies during
            // the sync re-walk. No curator-empty guard here: the source is already
            // melded, so DSC-80 does not apply.
            Err(e) => {
                // spec: STO-58 -- match the aliased identity the nested source
                // registers under.
                // spec: CLI-216 -- quiet: naming a clone that already failed.
                let entry_name = entry_name(&todo.spec, todo_alias.clone());
                if registry.find(&entry_name).is_some() {
                    return Err(e);
                }
                for line in clone_failure_lines(&entry_name, &e) {
                    eprintln!("{line}");
                }
                sync_skipped.push(SkippedEntry {
                    source: entry_name,
                    reason: nested_skip_reason(&e),
                });
                continue;
            }
        }
    }
    if discovered > 0 {
        registry.save(paths)?;
    }
    Ok(())
}

/// The name a nested entry registers under: its spec's identity under the
/// entry's alias (STO-58), or the raw spec when it does not parse.
fn entry_name(spec: &str, alias: Option<String>) -> String {
    // spec: CLI-216 -- quiet: naming a clone that already failed.
    parse_spec_quiet(spec)
        .map(|mut s| {
            s.apply_alias(alias);
            s.name
        })
        .unwrap_or_else(|_| spec.to_string())
}
