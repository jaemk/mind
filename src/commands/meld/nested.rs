//! Phase four of a direct meld: register the source, then meld what it curates.

use super::*;

/// Register the source, then meld its `[discover].sources` and marketplace
/// entries. Returns how many sources were added, this one included.
pub(super) fn register_and_walk(
    st: &mut MeldState<'_>,
    acquired: Acquired,
    direct_sources: &HashSet<String>,
    top_level: bool,
    is_authoritative: bool,
) -> Result<usize> {
    let paths = st.paths;
    let Acquired {
        source,
        dir,
        mindfile,
        toml_path,
        home_scope: _home_scope,
        ..
    } = acquired;
    // Capture the super-source name before moving `source` into the registry,
    // so DSC-63 error messages can reference it.
    let super_source_name = source.name.clone();
    // spec: LNK-8 -- an item-link instance registers no nested sources: the
    // [discover].sources and marketplace-external walks below are skipped.
    let is_link = source.item_path.is_some();
    st.registry.sources.push(source);

    let mut added = 1;
    // DSC-80: count nested entries that failed to register for a non-auth reason,
    // so the curator-empty guard below can distinguish "curator with all nested
    // sources gone" from an ordinary curator that simply has nothing nested.
    let mut nested_clone_failures = 0usize;
    let nested = mindfile
        .as_ref()
        .filter(|_| !is_link) // spec: LNK-8
        .and_then(|m| m.discover.as_ref())
        .map(|d| &d.sources);
    // The install walk already handles direct entries before descendants.
    // Reserve the same identities here so their registration uses the same
    // entries, including any pins recorded by `dump` (DSC-38).
    let top_level_sources: Option<HashSet<String>> = nested.filter(|_| top_level).map(|entries| {
        entries
            .iter()
            .filter_map(|entry| curated_identity(&entry.source, entry.effective_alias()))
            .collect()
    });
    let direct_sources = top_level_sources.as_ref().unwrap_or(direct_sources);
    if let Some(nested) = nested {
        for entry in nested {
            // DSC-64: install = true and a non-empty install-items list are
            // mutually exclusive; error before we register anything.
            entry.validate(&toml_path)?;

            // spec: DSC-93 -- the absolute entry wins. DSC-92 resolves a
            // relative local `source` against the directory the `mind.toml` was
            // read from; for a CLONED curator that directory sits inside mind's
            // own managed sources tree, so `../nested` names a sibling clone dir
            // mind never created. Attempting it is a guaranteed clone failure,
            // and for a curator with no items of its own DSC-80 escalates that
            // into a hard error that aborts the whole meld -- even when the
            // caller (a `dump` reproduction, say) ALSO carries a correct
            // absolute entry for that very source, which the walk simply had not
            // reached yet. Skip it with a warning so the absolute reading gets
            // its turn. A LINKED curator is unaffected: its `mind.toml` is read
            // from the user's own working tree, so its relative entries never
            // resolve into the sources tree, and a genuine typo there still
            // fails exactly as before (DSC-79/DSC-80).
            if let Some(missing) = unresolvable_managed_local_entry(paths, &entry.source) {
                eprintln!(
                    "warning: skipping nested source '{}' curated by '{super_source_name}': it \
                     resolves inside mind's own sources tree ({}) where nothing was cloned, so \
                     it is a relative path that only meant something in the curator's own \
                     working tree; meld that source by an absolute path or a URL instead",
                    missing.display(),
                    paths
                        .all_homes()
                        .iter()
                        .map(|h| h.join("sources"))
                        .find(|s| missing.starts_with(s))
                        .unwrap_or_else(|| paths.sources_dir())
                        .display()
                );
                st.skipped.push(SkippedEntry {
                    source: entry.source.clone(),
                    reason: "unresolvable_local_path".into(),
                });
                continue;
            }
            if !top_level
                && !direct_sources.is_empty()
                && curated_identity(&entry.source, entry.effective_alias())
                    .is_some_and(|name| direct_sources.contains(&name))
            {
                continue;
            }

            // DSC-59 DSC-65: lift this entry's curator-supplied configuration.
            // The pin directive is authoritative (DSC-65). Hooks and roots are
            // gated (DSC-60). All are resolved here against the super-source's
            // mind.toml path; the gate lives in the recursive call.
            // spec: DSC-100 -- an item-link entry's declared kind. Parsed here
            // (a bad word is a MindToml error naming the entry) and threaded
            // through as the instance's explicit kind, NOT through
            // `CuratedConfig`: that carries the DSC-60-gated configuration,
            // while a link's kind is what makes the entry installable at all.
            let entry_kind = entry.item_kind(&toml_path)?;
            let curated = curated_config_for(entry, &toml_path)?;
            // Nested sources from a curated super-source get no consumer pin or
            // root override; the curator config (when applied) supplies them.
            // No consumer roots, add-roots (DSC-88: the curator's is gated),
            // flat-skills, pin, install hook, or --yes for a nested source; it
            // inherits the walk's SSH preference and DSC-116 answer.
            match meld_with_direct_sources(
                st,
                MeldRequest {
                    alias: entry.effective_alias(), // spec: DSC-78 -- prefer `namespace`, fall back to `as`
                    curated: Some(curated),
                    // spec: DSC-100 -- the entry's own `kind =`, for an item-link entry.
                    item_kind: entry_kind,
                    // spec: STO-82 -- provenance for `curate` (CUR-7).
                    curated_by: Some(super_source_name.clone()),
                    // spec: HOOK-142
                    ..MeldRequest::new(&entry.source, &mut MeldProfiles::Curated(entry))
                },
                direct_sources,
            ) {
                Ok(n) => added += n,
                // DSC-68/DSC-69: an auth failure is governed by on-auth-failure
                // when present; without it, it stays a generic git error.
                Err(e) if git::is_auth_failure(&e) => {
                    // spec: STO-58 -- the nested source registers under its
                    // effective alias, so resolve its identity with that alias to
                    // match the DSC-70 "already registered" guard correctly.
                    // spec: CLI-216 -- quiet: the clone this entry names has
                    // already been attempted and failed; re-deriving its name is
                    // answering a question, not deciding a reading.
                    let entry_name = parse_spec_quiet(&entry.source)
                        .map(|mut s| {
                            s.apply_alias(entry.effective_alias());
                            s.name
                        })
                        .unwrap_or_else(|_| entry.source.clone());
                    // spec: DSC-70 -- on-auth-failure only covers the entry's own
                    // clone failure. If the entry is already in the registry, it
                    // cloned successfully and the failure came from a descendant;
                    // propagate it unchanged so it is not misattributed to this entry.
                    if st.registry.find(&entry_name).is_some() {
                        return Err(e);
                    }
                    let Some(cfg) = &entry.on_auth_failure else {
                        return Err(e);
                    };
                    // spec: DSC-69 -- always warn to stderr regardless of --json mode;
                    // --json controls the outer result format, not warning visibility.
                    for line in auth_failure_lines(&entry_name, cfg) {
                        eprintln!("{line}");
                    }
                    if cfg.action == AuthFailureAction::Skip {
                        st.skipped.push(SkippedEntry {
                            source: entry_name,
                            reason: "auth_failure".into(),
                        });
                        // The source is not registered; its transitive chain is
                        // unreachable and therefore also skipped.
                        continue;
                    }
                    return Err(e);
                }
                // spec: HOOK-172 -- the nested source's own install hook
                // failing (or a Ctrl-C in it) is not a clone failure: it
                // stops the meld, before the source is registered.
                Err(e) if e.is_hook_stop() => return Err(e),
                // spec: DSC-79 -- a non-auth clone failure (network error,
                // not-found, etc.) of a nested entry is skipped with a warning
                // rather than hard-failing the whole meld.
                Err(e) => {
                    // spec: STO-58 -- the nested source registers under its
                    // effective alias, so resolve its identity with that alias to
                    // match the DSC-70 "already registered" guard correctly.
                    // spec: CLI-216 -- quiet, same as the auth-failure arm above.
                    let entry_name = parse_spec_quiet(&entry.source)
                        .map(|mut s| {
                            s.apply_alias(entry.effective_alias());
                            s.name
                        })
                        .unwrap_or_else(|_| entry.source.clone());
                    // spec: DSC-79/DSC-70 -- if the entry is already registered it
                    // cloned fine and the error came from a descendant; propagate
                    // it unchanged rather than misattributing it to this entry.
                    // The primary's own clone failure exits before this loop is
                    // reached (parse/clone of the primary happens in the top-level
                    // meld_recursive call), so this arm only sees nested failures.
                    if st.registry.find(&entry_name).is_some() {
                        return Err(e);
                    }
                    for line in clone_failure_lines(&entry_name, &e) {
                        eprintln!("{line}");
                    }
                    st.skipped.push(SkippedEntry {
                        source: entry_name,
                        reason: nested_skip_reason(&e),
                    });
                    nested_clone_failures += 1;
                    continue;
                }
            }

            // DSC-63: validate each install_items ref against the nested source's
            // offered bare names. A ref that names a non-existent item is an error
            // at meld, not a silent skip.
            if let Some(refs) = &entry.install_items
                && !refs.is_empty()
                // spec: CLI-216 -- an identity lookup for the DSC-63 validation,
                // not a decision to clone: quiet.
                && let Ok(mut spec) = parse_spec_quiet(&entry.source)
                // spec: STO-58 -- the nested source is registered under its
                // effective alias; resolve against that identity to find it.
                && {
                    spec.apply_alias(entry.effective_alias());
                    true
                }
                && let Some(nested_src) = st.registry.find(&spec.name)
            {
                let nested_items = catalog::scan(paths, &single(nested_src))?;
                for item_ref in refs {
                    // Each ref must be a bare kind:name (DSC-63).
                    let parsed = crate::resolve::parse_item_ref(item_ref).map_err(|_| {
                        MindError::BadReference {
                            item: format!("install-items in '{super_source_name}'"),
                            referent: item_ref.clone(),
                            reason: crate::error::BadRefReason::NoMatch,
                            in_source: spec.name.clone(),
                        }
                    })?;
                    // The ref must name an item the nested source offers
                    // (by bare name, not effective/prefixed name).
                    let found = nested_items.iter().any(|it| {
                        parsed.kind.is_none_or(|k| it.kind == k) && it.name == parsed.name
                    });
                    if !found {
                        return Err(MindError::BadReference {
                            item: format!("install-items in '{super_source_name}'"),
                            referent: item_ref.clone(),
                            reason: crate::error::BadRefReason::NoMatch,
                            in_source: spec.name.clone(),
                        });
                    }
                }
            }
        }
    }

    // MKT-7/MKT-8: marketplace catalog as a curated super-source. When the
    // melded source has a .claude-plugin/marketplace.json (and no authoritative
    // mind.toml), iterate its entries and meld each as a sub-source, reusing the
    // same [discover].sources machinery. This is an additive pass that runs after
    // the mind.toml nested-source loop above.
    if !is_authoritative
        && !is_link // spec: LNK-8
        && let Some(marketplace_path) = plugin_manifest::find_marketplace_manifest(&dir)
    {
        let manifest = plugin_manifest::load_marketplace_manifest(&marketplace_path)?;
        for entry in manifest.into_entries() {
            // MKT-14: in-repo plugins are catalog items of the parent source
            // (handled by catalog::scan_source_at); only external entries
            // need a recursive sub-meld here.
            if matches!(entry.source, plugin_manifest::PluginSource::InRepo { .. }) {
                continue; // spec: MKT-14
            }
            // belt-and-suspenders: into_entries() already validates
            // in-repo paths, so this is a redundant safety check.
            if let plugin_manifest::PluginSource::InRepo { ref path } = entry.source
                && !plugin_manifest::is_safe_manifest_path(path)
            {
                return Err(MindError::MindToml {
                    path: marketplace_path.clone(),
                    msg: format!("marketplace.json: in-repo plugin path {:?} is unsafe", path),
                });
            }
            let repo_spec = marketplace_entry_spec(&entry, &dir);
            let entry_name = entry.name.clone();
            if !direct_sources.is_empty()
                && curated_identity(&repo_spec, Some(entry_name.clone()))
                    .is_some_and(|name| direct_sources.contains(&name))
            {
                continue;
            }
            let entry_version = entry.version;
            let entry_description = entry.description;
            // spec: MKT-9 -- the entry's pin applies like a curator pin
            // (DSC-65), whether or not the plugin ships a mind.toml.
            let entry_pin = match &entry.source {
                plugin_manifest::PluginSource::External { pin, .. } => pin.clone(),
                plugin_manifest::PluginSource::InRepo { .. } => None,
            };
            // Recurse exactly like [discover].sources: cycle-safe
            // via visited, no consumer pin or roots, no install hook.
            match meld_with_direct_sources(
                st,
                MeldRequest {
                    alias: Some(entry_name.clone()),
                    curated: entry_pin.map(|pin| CuratedConfig {
                        pin: Some(pin),
                        ..CuratedConfig::default()
                    }),
                    // spec: STO-82 -- a marketplace catalog curates too (MKT-7).
                    curated_by: Some(super_source_name.clone()),
                    ..MeldRequest::new(&repo_spec, &mut MeldProfiles::None)
                },
                direct_sources,
            ) {
                Ok(n) => {
                    added += n;
                    // MKT-8: marketplace entry fields are authoritative
                    // over the sub-source's own plugin.json. After the
                    // recursive meld, find the just-registered sub-source
                    // by its computed name and overwrite any fields the
                    // entry supplies (entry wins when both supply a value).
                    // spec: CLI-216 -- the sub-meld above already took its
                    // reading; this only re-derives the name to find it.
                    if let Ok(mut sub_spec) = parse_spec_quiet(&repo_spec)
                        && {
                            // spec: STO-58 -- the sub-source was melded under the
                            // entry name as its alias, so its identity is `@<name>`.
                            sub_spec.apply_alias(Some(entry_name.clone()));
                            true
                        }
                        && let Some(sub) = st
                            .registry
                            .sources
                            .iter_mut()
                            .find(|s| s.name == sub_spec.name)
                    {
                        // Always tag as ClaudeMarketplace regardless of
                        // what the sub-source's own plugin.json says.
                        sub.origin = Some(ManifestOrigin::ClaudeMarketplace);
                        if entry_version.is_some() {
                            sub.plugin_version = entry_version;
                        }
                        if entry_description.is_some() {
                            sub.description = entry_description.map(|d| strip_ansi(&d));
                        }
                    }
                }
                Err(e) if git::is_auth_failure(&e) => {
                    // No on_auth_failure is defined for marketplace
                    // entries (no curator config); an auth failure
                    // propagates as a generic error.
                    return Err(e);
                }
                // spec: HOOK-172 -- as in the loop above, a hook stop is not
                // a clone failure.
                Err(e) if e.is_hook_stop() => return Err(e),
                // spec: DSC-79 -- a non-auth clone failure of a marketplace
                // sub-source is skipped with a warning, mirroring the
                // [discover].sources loop above.
                Err(e) => {
                    // spec: STO-58 -- the sub-source registers under the entry
                    // name as its alias, so resolve its identity with that alias.
                    // spec: CLI-216 -- quiet: naming a clone that already failed.
                    let sub_name = parse_spec_quiet(&repo_spec)
                        .map(|mut s| {
                            s.apply_alias(Some(entry_name.clone()));
                            s.name
                        })
                        .unwrap_or_else(|_| entry_name.clone());
                    // spec: DSC-79/DSC-70 -- a failure after the sub-source is
                    // already registered originates from a descendant; propagate.
                    if st.registry.find(&sub_name).is_some() {
                        return Err(e);
                    }
                    for line in clone_failure_lines(&sub_name, &e) {
                        eprintln!("{line}");
                    }
                    st.skipped.push(SkippedEntry {
                        source: sub_name,
                        reason: nested_skip_reason(&e),
                    });
                    nested_clone_failures += 1;
                    continue;
                }
            }
        }
    }

    // spec: DSC-80 -- when the primary source is exclusively a curator (a catalog
    // scan of its own directory yields zero items) and every nested source failed
    // to register, registering a source with no discoverable items is not useful;
    // hard-fail. Only relevant when at least one nested source failed to clone; a
    // primary with its own items, or with any nested source that registered
    // (added > 1), succeeds. The primary/top-level source's own clone failure is a
    // separate hard error handled before the nested loop.
    if nested_clone_failures > 0
        && added == 1
        && let Some(primary) = st.registry.find(&super_source_name)
        // spec: CLI-213 -- a single-source lookup, so it must not degrade: a
        // `LinkedSourceGone` primary would scan as empty here and be reported as
        // "every nested source failed and the curator has nothing of its own",
        // which names the wrong cause.
        && scan_one(paths, primary)?.is_empty()
    {
        return Err(MindError::CuratorAllNestedFailed {
            super_source: super_source_name.to_string(),
        });
    }

    Ok(added)
}
