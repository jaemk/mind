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

/// What came of melding a listed source.
pub(in crate::commands) enum ListedMeld {
    /// It is registered; melding it added this many sources.
    Registered(usize),
    /// Its remote refused the consumer's credentials, and it was skipped
    /// (DSC-68).
    AuthSkipped,
    /// It failed for another reason, and it was skipped (DSC-79).
    Skipped,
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
    // spec: LNK-8 MKT-19 -- one item or plugin of a repo curates nothing.
    let mut listed = Vec::new();
    if source.is_whole_repo() {
        listed = ListedSource::from_mindfile(mindfile, &toml_path);
        // spec: MKT-7 MKT-16 -- a marketplace curates its external plugins,
        // after the sources the `mind.toml` lists.
        if !is_authoritative && let Some(path) = plugin_manifest::find_marketplace_manifest(&dir) {
            for plugin in plugin_manifest::load_marketplace_manifest(&path)?.into_entries() {
                match &plugin.source {
                    // spec: MKT-20
                    plugin_manifest::PluginSource::Unsupported { kind } => {
                        let why = format!(
                            "mind cannot fetch a plugin from '{kind}', only from a git repo"
                        );
                        skip_plugin(st, &plugin.name, &why, "unsupported-source");
                    }
                    // spec: MKT-29
                    plugin_manifest::PluginSource::Invalid { why } => {
                        skip_plugin(st, &plugin.name, why, "entry-invalid");
                    }
                    _ => listed.extend(ListedSource::from_plugin(plugin, &path)),
                }
            }
        }
    }
    st.registry.sources.push(source);

    // The install walk already handles direct entries before descendants.
    // Reserve the same identities here so their registration uses the same
    // entries, including any pins recorded by `dump` (DSC-38). They are identity
    // keys: another spelling of one is the same source (STO-105).
    let own_sources: HashSet<String>;
    let direct_sources = if top_level {
        own_sources = listed
            .iter()
            .filter(|l| l.plugin.is_none())
            .filter_map(|l| Some(l.source().ok()?.identity_key()))
            .collect();
        &own_sources
    } else {
        direct_sources
    };
    for source in &listed {
        source.check()?;
        if skip_unresolvable(st, &source.entry, &walk.super_source) {
            continue;
        }
        // The top-level meld's own entries are the ones reserved. A plugin that
        // one of them names too is that entry's.
        let reserved = source
            .source()
            .is_ok_and(|s| direct_sources.contains(&s.identity_key()));
        if (!top_level || source.plugin.is_some()) && reserved {
            continue;
        }
        let profiles = &mut MeldProfiles::Curated(&source.entry); // spec: HOOK-142
        match meld_listed(
            st,
            &walk.super_source,
            source,
            profiles,
            false,
            direct_sources,
        )? {
            ListedMeld::Registered(added) => {
                walk.added += added;
                check_install_items(st, source, &walk.super_source)?;
            }
            ListedMeld::AuthSkipped => {}
            ListedMeld::Skipped => walk.clone_failures += 1,
        }
    }

    reject_empty_curator(st, &walk)?;
    Ok(walk.added)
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
    st.skipped
        .push(SkippedEntry::new(&entry.source, "unresolvable-local-path"));
    true
}

/// Meld one source `curator` lists, register-only, or skip it with a warning
/// when it cannot be had. `yes` is the answer to a collision prompt (NS-45).
///
/// The one path for every reader of a curator's list: a meld, `sync`'s DSC-57
/// re-walk, and `curate` (CUR-3).
// spec: DSC-59 DSC-65 DSC-88 -- the entry supplies the pin, and the roots and
// hooks the nested source's own `mind.toml` may turn off (DSC-60). There are no
// consumer overrides; the walk's SSH preference and DSC-116 answer apply.
pub(in crate::commands) fn meld_listed(
    st: &mut MeldState<'_>,
    curator: &str,
    listed: &ListedSource,
    profiles: &mut MeldProfiles<'_>,
    yes: bool,
    direct_sources: &HashSet<String>,
) -> Result<ListedMeld> {
    let ListedSource {
        entry,
        plugin,
        manifest,
    } = listed;
    // spec: DSC-100 -- an item-link entry's declared kind goes through as the
    // instance's own, not in `CuratedConfig`, which carries what DSC-60 gates.
    let item_kind = entry.item_kind(manifest)?;
    let curated = curated_config_for(entry, manifest)?;
    let melded = meld_with_direct_sources(
        st,
        MeldRequest {
            alias: entry.namespace.clone(), // spec: DSC-39 MKT-8
            yes,
            curated: Some(curated),
            item_kind,
            // spec: STO-82 -- provenance for `curate` (CUR-7).
            curated_by: Some(curator.to_string()),
            plugin: plugin.as_ref(), // spec: MKT-19 MKT-22
            ..MeldRequest::new(&entry.source, profiles)
        },
        direct_sources,
    );
    match melded {
        Ok(added) => Ok(ListedMeld::Registered(added)),
        Err(e) => skip_failed(st, listed, e),
    }
}

/// Skip a listed source that failed to meld, with a warning, or return the
/// error when it is not the entry's own to skip.
fn skip_failed(st: &mut MeldState<'_>, listed: &ListedSource, e: MindError) -> Result<ListedMeld> {
    let name = listed.name();
    // spec: HOOK-172 -- the source's own install hook failing (or a Ctrl-C in
    // it) is not a clone failure: it stops the run, before the source is
    // registered.
    // spec: DSC-70 DSC-79 -- an entry already in the registry cloned fine, so
    // the failure came from a descendant and is not misattributed to it.
    let registered = listed
        .source()
        .is_ok_and(|s| st.registry.find_same(&s).is_some());
    if e.is_hook_stop() || registered {
        return Err(e);
    }
    if !git::is_auth_failure(&e) {
        // spec: DSC-79
        for line in clone_failure_lines(&name, &e) {
            eprintln!("{line}");
        }
        st.skipped
            .push(SkippedEntry::new(name, nested_skip_reason(&e)));
        return Ok(ListedMeld::Skipped);
    }
    // spec: DSC-68 -- without on-auth-failure it stays a generic git error.
    let Some(policy) = &listed.entry.on_auth_failure else {
        return Err(e);
    };
    // spec: DSC-69 -- always warn to stderr regardless of --json mode; --json
    // controls the outer result format, not warning visibility.
    for line in auth_failure_lines(&name, policy) {
        eprintln!("{line}");
    }
    if policy.action != AuthFailureAction::Skip {
        return Err(e);
    }
    // The source is not registered; its transitive chain is unreachable and
    // therefore also skipped.
    st.skipped.push(SkippedEntry::new(name, "auth-failure"));
    Ok(ListedMeld::AuthSkipped)
}

/// DSC-63: validate each `install_items` ref against the nested source's offered
/// bare names. A ref that names a non-existent item is an error at meld, not a
/// silent skip.
fn check_install_items(st: &MeldState<'_>, listed: &ListedSource, curator: &str) -> Result<()> {
    let install_items = listed.entry.install_items.as_ref();
    let Some(refs) = install_items.filter(|r| !r.is_empty()) else {
        return Ok(());
    };
    let nested = listed.source().ok();
    let Some(nested_src) = nested.and_then(|s| st.registry.listed_by(curator, &s)) else {
        return Ok(());
    };
    match unoffered_install_items(st.paths, nested_src, refs, curator)?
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

/// Report a marketplace entry that mind cannot use, and go on.
fn skip_plugin(st: &mut MeldState<'_>, name: &str, why: &str, reason: &'static str) {
    let name = strip_ansi(name);
    eprintln!("warning: skipping plugin '{name}': {}", strip_ansi(why));
    st.skipped.push(SkippedEntry::new(name, reason));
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
        && catalog::scan_one_strict(st.paths, primary)?.is_empty()
    {
        return Err(MindError::CuratorAllNestedFailed {
            super_source: walk.super_source.clone(),
        });
    }
    Ok(())
}
