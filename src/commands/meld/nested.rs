//! Phase four of a direct meld: register the source, then meld what it curates.

use super::*;
use crate::discovery::mindfile::NestedSource;

/// The walk of one source's curated entries.
struct Walk {
    /// The curating source's registered name.
    super_source: String,
    /// Sources added, the curator included.
    added: usize,
    /// DSC-80: nested entries that failed to register for a non-auth reason, so
    /// the curator-empty guard can distinguish "curator with all nested sources
    /// gone" from an ordinary curator that simply has nothing nested.
    clone_failures: usize,
}

/// Register the source, then meld its `[discover].sources` and marketplace
/// entries. Returns how many sources were added, this one included.
pub(super) fn register_and_walk(
    st: &mut MeldState<'_>,
    acquired: Acquired,
    direct_sources: &HashSet<String>,
    top_level: bool,
    is_authoritative: bool,
) -> Result<usize> {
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
    let mut walk = Walk {
        super_source: source.name.clone(),
        added: 1,
        clone_failures: 0,
    };
    // spec: LNK-8 -- an item-link instance registers no nested sources: the
    // [discover].sources and marketplace-external walks below are skipped.
    let is_link = source.item_path.is_some();
    st.registry.sources.push(source);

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
            .filter_map(|entry| curated_identity(&entry.source, entry.namespace.clone()))
            .collect()
    });
    let direct_sources = top_level_sources.as_ref().unwrap_or(direct_sources);
    for entry in nested.into_iter().flatten() {
        // DSC-64: install = true and a non-empty install-items list are
        // mutually exclusive; error before we register anything.
        entry.validate(&toml_path)?;
        if skip_unresolvable(st, entry, &walk.super_source) {
            continue;
        }
        if !top_level
            && !direct_sources.is_empty()
            && curated_identity(&entry.source, entry.namespace.clone())
                .is_some_and(|name| direct_sources.contains(&name))
        {
            continue;
        }
        if meld_listed(st, &mut walk, entry, &toml_path, direct_sources)? {
            check_install_items(st, entry, &walk.super_source)?;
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
            // (handled by catalog::scan_source_at, their paths validated by
            // `into_entries`); only external entries need a recursive
            // sub-meld here.
            if matches!(entry.source, plugin_manifest::PluginSource::InRepo { .. }) {
                continue; // spec: MKT-14
            }
            meld_plugin(st, &mut walk, entry, &dir, direct_sources)?;
        }
    }

    reject_empty_curator(st, &walk)?;
    Ok(walk.added)
}

/// The name an entry's source registers under: `spec` resolved with `alias`
/// (STO-58), or `fallback` when it does not parse.
// spec: CLI-216 -- quiet: this names an entry whose reading is already taken;
// re-deriving it is answering a question, not deciding a reading.
fn registered_name(spec: &str, alias: Option<String>, fallback: &str) -> String {
    parse_spec_quiet(spec)
        .map(|mut s| {
            s.apply_alias(alias);
            s.name
        })
        .unwrap_or_else(|_| fallback.to_string())
}

/// Skip, with a warning, an entry whose relative local path names nothing in
/// mind's own sources tree. Returns whether it was skipped.
// spec: DSC-93 -- the absolute entry wins. DSC-92 resolves a relative local
// `source` against the directory the `mind.toml` was read from; for a CLONED
// curator that directory sits inside mind's own managed sources tree, so
// `../nested` names a sibling clone dir mind never created. Attempting it is a
// guaranteed clone failure, and for a curator with no items of its own DSC-80
// escalates that into a hard error that aborts the whole meld -- even when the
// caller (a `dump` reproduction, say) ALSO carries a correct absolute entry for
// that very source, which the walk simply had not reached yet. Skipping it lets
// the absolute reading get its turn. A LINKED curator is unaffected: its
// `mind.toml` is read from the user's own working tree, so its relative entries
// never resolve into the sources tree, and a genuine typo there still fails
// exactly as before (DSC-79/DSC-80).
fn skip_unresolvable(st: &mut MeldState<'_>, entry: &NestedSource, super_source: &str) -> bool {
    let paths = st.paths;
    let Some(missing) = unresolvable_managed_local_entry(paths, &entry.source) else {
        return false;
    };
    eprintln!(
        "warning: skipping nested source '{}' curated by '{super_source}': it \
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
    true
}

/// Meld one `[discover].sources` entry. Returns `false` when it was skipped.
fn meld_listed(
    st: &mut MeldState<'_>,
    walk: &mut Walk,
    entry: &NestedSource,
    toml_path: &std::path::Path,
    direct_sources: &HashSet<String>,
) -> Result<bool> {
    // DSC-59 DSC-65: lift this entry's curator-supplied configuration.
    // The pin directive is authoritative (DSC-65). Hooks and roots are
    // gated (DSC-60). All are resolved here against the super-source's
    // mind.toml path; the gate lives in the recursive call.
    // spec: DSC-100 -- an item-link entry's declared kind. Parsed here
    // (a bad word is a MindToml error naming the entry) and threaded
    // through as the instance's explicit kind, NOT through
    // `CuratedConfig`: that carries the DSC-60-gated configuration,
    // while a link's kind is what makes the entry installable at all.
    let entry_kind = entry.item_kind(toml_path)?;
    let curated = curated_config_for(entry, toml_path)?;
    // Nested sources from a curated super-source get no consumer pin or
    // root override; the curator config (when applied) supplies them.
    // No consumer roots, add-roots (DSC-88: the curator's is gated),
    // flat-skills, pin, install hook, or --yes for a nested source; it
    // inherits the walk's SSH preference and DSC-116 answer.
    let melded = meld_with_direct_sources(
        st,
        MeldRequest {
            alias: entry.namespace.clone(), // spec: DSC-39
            curated: Some(curated),
            // spec: DSC-100 -- the entry's own `kind =`, for an item-link entry.
            item_kind: entry_kind,
            // spec: STO-82 -- provenance for `curate` (CUR-7).
            curated_by: Some(walk.super_source.clone()),
            // spec: HOOK-142
            ..MeldRequest::new(&entry.source, &mut MeldProfiles::Curated(entry))
        },
        direct_sources,
    );
    let e = match melded {
        Ok(n) => {
            walk.added += n;
            return Ok(true);
        }
        Err(e) => e,
    };
    let entry_name = || registered_name(&entry.source, entry.namespace.clone(), &entry.source);
    // DSC-68/DSC-69: an auth failure is governed by on-auth-failure when
    // present; without it, it stays a generic git error.
    if git::is_auth_failure(&e) {
        let entry_name = entry_name();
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
        if cfg.action != AuthFailureAction::Skip {
            return Err(e);
        }
        // The source is not registered; its transitive chain is
        // unreachable and therefore also skipped.
        st.skipped.push(SkippedEntry {
            source: entry_name,
            reason: "auth_failure".into(),
        });
        return Ok(false);
    }
    // spec: HOOK-172 -- the nested source's own install hook failing (or a
    // Ctrl-C in it) is not a clone failure: it stops the meld, before the
    // source is registered.
    if e.is_hook_stop() {
        return Err(e);
    }
    skip_failed_clone(st, walk, entry_name(), e)?;
    Ok(false)
}

/// Skip a nested source whose clone failed, with a warning.
// spec: DSC-79 -- a non-auth clone failure (network error, not-found, etc.) of
// a nested entry is skipped rather than hard-failing the whole meld.
fn skip_failed_clone(
    st: &mut MeldState<'_>,
    walk: &mut Walk,
    name: String,
    e: MindError,
) -> Result<()> {
    // spec: DSC-79/DSC-70 -- if the entry is already registered it cloned fine
    // and the error came from a descendant; propagate it unchanged rather than
    // misattributing it to this entry. The primary's own clone failure exits
    // before the walk is reached (parse/clone of the primary happens in the
    // top-level meld_recursive call), so this only sees nested failures.
    if st.registry.find(&name).is_some() {
        return Err(e);
    }
    for line in clone_failure_lines(&name, &e) {
        eprintln!("{line}");
    }
    st.skipped.push(SkippedEntry {
        source: name,
        reason: nested_skip_reason(&e),
    });
    walk.clone_failures += 1;
    Ok(())
}

/// DSC-63: validate each `install_items` ref against the nested source's offered
/// bare names. A ref that names a non-existent item is an error at meld, not a
/// silent skip.
fn check_install_items(st: &MeldState<'_>, entry: &NestedSource, super_source: &str) -> Result<()> {
    let Some(refs) = entry.install_items.as_ref().filter(|r| !r.is_empty()) else {
        return Ok(());
    };
    // spec: CLI-216 -- an identity lookup for the DSC-63 validation, not a
    // decision to clone: quiet.
    let Ok(mut spec) = parse_spec_quiet(&entry.source) else {
        return Ok(());
    };
    // spec: STO-58 -- the nested source is registered under its effective
    // alias; resolve against that identity to find it.
    spec.apply_alias(entry.namespace.clone());
    let Some(nested_src) = st.registry.find(&spec.name) else {
        return Ok(());
    };
    match unoffered_install_items(st.paths, nested_src, refs, super_source)?
        .into_iter()
        .next()
    {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

/// One `BadReference` per `install-items` ref of `curator`'s entry for `source`
/// that names no item the source offers, by the matcher the install uses.
pub(crate) fn unoffered_install_items(
    paths: &Paths,
    source: &crate::source::Source,
    refs: &[String],
    curator: &str,
) -> Result<Vec<MindError>> {
    let items = catalog::scan(paths, &single(source))?;
    Ok(refs
        .iter()
        .filter(|r| crate::resolve::select_by_bare_refs(&items, std::slice::from_ref(r)).is_empty())
        // spec: DSC-94 -- the ref is the curator's source-controlled text.
        .map(|r| MindError::BadReference {
            item: format!("install-items in '{}'", strip_ansi(curator)),
            referent: strip_ansi(r),
            reason: crate::error::BadRefReason::NoMatch,
            in_source: strip_ansi(&source.name),
        })
        .collect())
}

/// Meld one external marketplace entry as a sub-source, then apply the entry's
/// metadata to it. `dir` is the catalog's clone.
fn meld_plugin(
    st: &mut MeldState<'_>,
    walk: &mut Walk,
    entry: plugin_manifest::MarketplaceEntry,
    dir: &std::path::Path,
    direct_sources: &HashSet<String>,
) -> Result<()> {
    let entry_name = entry.name.clone();
    let Some(repo_spec) = marketplace_entry_spec(&entry, dir) else {
        skip_unsupported(st, &entry);
        return Ok(());
    };
    if !direct_sources.is_empty()
        && curated_identity(&repo_spec, Some(entry_name.clone()))
            .is_some_and(|name| direct_sources.contains(&name))
    {
        return Ok(());
    }
    // Recurse exactly like [discover].sources: cycle-safe via visited, no
    // consumer pin or roots, no install hook.
    let melded = meld_with_direct_sources(
        st,
        MeldRequest {
            alias: Some(entry_name.clone()),
            curated: Some(plugin_config(&entry)),
            roots: plugin_roots(&entry),
            // spec: STO-82 -- a marketplace catalog curates too (MKT-7).
            curated_by: Some(walk.super_source.clone()),
            ..MeldRequest::new(&repo_spec, &mut MeldProfiles::None)
        },
        direct_sources,
    );
    match melded {
        Ok(n) => walk.added += n,
        // No on_auth_failure is defined for marketplace entries (no curator
        // config); an auth failure propagates as a generic error.
        // spec: HOOK-172 -- as for a listed entry, a hook stop is not a clone
        // failure.
        Err(e) if git::is_auth_failure(&e) || e.is_hook_stop() => return Err(e),
        Err(e) => {
            let sub_name = registered_name(&repo_spec, Some(entry_name.clone()), &entry_name);
            return skip_failed_clone(st, walk, sub_name, e);
        }
    }
    label_plugin(st.registry, &repo_spec, &entry);
    Ok(())
}

/// Report a marketplace entry whose source kind mind cannot fetch, and go on.
// spec: MKT-20
fn skip_unsupported(st: &mut MeldState<'_>, entry: &plugin_manifest::MarketplaceEntry) {
    let plugin_manifest::PluginSource::Unsupported { kind } = &entry.source else {
        return;
    };
    let name = strip_ansi(&entry.name);
    eprintln!(
        "warning: skipping plugin '{name}': mind cannot fetch a plugin from '{}', only from a git \
         repo",
        strip_ansi(kind)
    );
    st.skipped.push(SkippedEntry {
        source: name,
        reason: "unsupported_source".into(),
    });
}

/// The configuration an external marketplace entry gives its sub-source.
// spec: MKT-9 -- the entry's pin applies like a curator pin (DSC-65), whether
// or not the plugin ships a mind.toml.
pub(in crate::commands) fn plugin_config(
    entry: &plugin_manifest::MarketplaceEntry,
) -> CuratedConfig {
    CuratedConfig {
        pin: match &entry.source {
            plugin_manifest::PluginSource::External { pin, .. } => pin.clone(),
            _ => None,
        },
        ..CuratedConfig::default()
    }
}

/// The scan roots of an external entry's sub-source: the plugin's directory in
/// its repo, when it names one.
// spec: MKT-19
pub(in crate::commands) fn plugin_roots(entry: &plugin_manifest::MarketplaceEntry) -> Vec<String> {
    match &entry.source {
        plugin_manifest::PluginSource::External { subdir, .. } => subdir.iter().cloned().collect(),
        _ => Vec::new(),
    }
}

/// Apply an entry's metadata to the sub-source `repo_spec` just registered for
/// it. The entry's fields win over the sub-source's own plugin.json.
// spec: MKT-8
pub(in crate::commands) fn label_plugin(
    registry: &mut Registry,
    repo_spec: &str,
    entry: &plugin_manifest::MarketplaceEntry,
) {
    // spec: STO-58 -- the sub-source was melded under the entry name as its
    // alias, so its identity is `@<name>`.
    let Some(name) = curated_identity(repo_spec, Some(entry.name.clone())) else {
        return;
    };
    if let Some(sub) = registry.sources.iter_mut().find(|s| s.name == name) {
        // Always tag as ClaudeMarketplace regardless of what the
        // sub-source's own plugin.json says.
        sub.origin = Some(ManifestOrigin::ClaudeMarketplace);
        if let Some(version) = &entry.version {
            sub.plugin_version = Some(version.clone());
        }
        if let Some(description) = &entry.description {
            sub.description = Some(strip_ansi(description));
        }
    }
}

/// DSC-80: when the primary source is exclusively a curator (a catalog scan of
/// its own directory yields zero items) and every nested source failed to
/// register, registering a source with no discoverable items is not useful;
/// hard-fail. Only relevant when at least one nested source failed to clone; a
/// primary with its own items, or with any nested source that registered
/// (added > 1), succeeds. The primary/top-level source's own clone failure is a
/// separate hard error handled before the nested walk.
fn reject_empty_curator(st: &MeldState<'_>, walk: &Walk) -> Result<()> {
    if walk.clone_failures > 0
        && walk.added == 1
        && let Some(primary) = st.registry.find(&walk.super_source)
        // spec: CLI-213 -- a single-source lookup, so it must not degrade: a
        // `LinkedSourceGone` primary would scan as empty here and be reported as
        // "every nested source failed and the curator has nothing of its own",
        // which names the wrong cause.
        && scan_one(st.paths, primary)?.is_empty()
    {
        return Err(MindError::CuratorAllNestedFailed {
            super_source: walk.super_source.clone(),
        });
    }
    Ok(())
}
