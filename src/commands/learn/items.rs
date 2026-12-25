//! Provisioned items and the single-item install and uninstall.

use super::*;

/// Install all items from a provisioned source headlessly, for the policy
/// `auto_meld` `install = true` path (POL-58/59/60).
///
/// Each item from `source_name` that is not yet installed is attempted
/// independently via `learn` so a single failure does not abort installation of
/// the remaining items (POL-60). Build hooks are skipped unless `run_build_hooks`
/// is `true` (POL-59, same as `--accept-hooks=build`). Install
/// hooks follow the standard non-TTY path: they are skipped in a non-interactive
/// context (HOOK-72).
///
/// Returns `(installed_keys, failures)`: the effective keys installed in this
/// pass, and a `(item_key, error)` pair for each failed item so the caller can
/// apply POL-34/POL-60 soft-fail semantics (warn, record, continue, non-zero
/// exit). Empty failures means all items installed successfully (or there were
/// no items to install).
///
/// spec: CLI-217 -- under `--json` the per-item install runs through the SILENT
/// `learn_collecting`, and the keys ride back to `sync` to be folded into its
/// one result object. Calling `learn` there emitted one `learn` document per
/// provisioned item ahead of sync's own, which is N+1 documents on the stdout
/// of exactly the unattended fleet run `auto_meld` exists for.
// spec: POL-58 POL-59 POL-60
pub fn install_provisioned_items(
    paths: &Paths,
    source_name: &str,
    run_build_hooks: bool,
) -> (Vec<String>, Vec<(String, MindError)>) {
    let flow = InstallFlow {
        yes: true,
        clobber: Clobber::Prompt,
        accept: crate::hook::Accept {
            build: run_build_hooks,
            ..crate::hook::Accept::default()
        },
    };

    // Load the registry and scan items for this source only.
    let registry = match Registry::load(paths) {
        Ok(r) => r,
        Err(e) => return (vec![], vec![(source_name.to_string(), e)]),
    };
    let Some(source) = registry.find(source_name) else {
        return (vec![], vec![]);
    };
    // spec: CLI-213 POL-60 -- a single-source scan, so it must not degrade past a
    // `LinkedSourceGone` source: `catalog::scan` would return `Ok(vec![])` and this
    // function would report "nothing to install" for a source that could not be
    // read at all, so POL-60's warn-record-continue-nonzero accounting would record
    // nothing. A scan failure is a recorded `(source, err)` failure instead.
    let source_items = match scan_one(paths, source) {
        Ok(items) => items,
        Err(e) => return (vec![], vec![(source_name.to_string(), e)]),
    };
    if source_items.is_empty() {
        return (vec![], vec![]);
    }

    // Load the manifest once to know what is already installed; `learn` will
    // also check per call, but this avoids the overhead of starting `learn`
    // for items that are clearly already done.
    let manifest = match Manifest::load(paths) {
        Ok(m) => m,
        Err(e) => return (vec![], vec![(source_name.to_string(), e)]),
    };
    let installed: std::collections::HashSet<String> = manifest.items.keys().cloned().collect();

    // Install each not-yet-installed item independently so a failure on one
    // does not block the rest (POL-60).
    let json = json_mode();
    let mut failures = Vec::new();
    let mut installed_keys: Vec<String> = Vec::new();
    for item in &source_items {
        let key = item.key();
        if installed.contains(key.as_str()) {
            continue; // already installed; no-op
        }
        // spec: CLI-236 -- by identity: a name may hold glob characters or `#`.
        let target = LearnTarget {
            source: source_name.to_string(),
            key: key.as_str().to_string(),
        };
        let selection = Selection::Exact(&target);
        // spec: CLI-217 -- silent under `--json` (keys are returned instead of
        // a per-item document); the ordinary `learn` in text mode, so an
        // interactive `mind sync` still narrates what it installed.
        let outcome = if json {
            learn_collecting_selected(paths, selection, flow)
                .map(|keys| installed_keys.extend(keys))
        } else {
            learn_selected(paths, selection, false, flow)
        };
        if let Err(e) = outcome {
            // spec: DSC-95 -- `key` is source-controlled; sanitize before it
            // rides into the (source_name, key) pair that the `sync` caller
            // below prints raw otherwise.
            failures.push((key.display(), e));
        }
    }
    (installed_keys, failures)
}

/// If two selected items would install under the same `kind:name`, return that
/// key and the sources that collide on it.
pub(in crate::commands) fn colliding_install(
    targets: &[&CatalogItem],
) -> Option<(String, Vec<String>)> {
    let mut by_key: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    for t in targets {
        // Group by the raw (identity) key: sanitizing before grouping could
        // merge two distinct identities that differ only by a stripped
        // character, silently changing which items are reported as colliding.
        by_key
            .entry(t.key().as_str().to_string())
            .or_default()
            .push(t.source.clone());
    }
    by_key
        .into_iter()
        .find(|(_, sources)| sources.len() > 1)
        .map(|(key, sources)| {
            // spec: DSC-95 -- sanitize for display here, at the boundary:
            // both callers feed this straight into `MindError::AmbiguousItem`,
            // whose `#[error(...)]` Display joins `candidates` (and interpolates
            // `query`) verbatim, with no sanitizing step of its own.
            (
                crate::sanitize::strip_ansi(&key),
                sources
                    .iter()
                    .map(|s| crate::sanitize::strip_ansi(s))
                    .collect(),
            )
        })
}

/// How [`install_item`] installs one item.
#[derive(Clone, Copy)]
pub(in crate::commands) struct InstallOpts<'a> {
    /// The source commit the item is installed from.
    pub commit: &'a str,
    /// The item's siblings in its source, for `{{ns:}}` expansion.
    pub siblings: &'a [CatalogItem],
    /// Overwrite a conflicting non-mind link target.
    pub force: bool,
    pub accept: crate::hook::Accept,
    /// This install replaces an existing install of the same effective name.
    pub is_update: bool,
}

/// Install one item, then run its install hook (HOOK-81) as the final step. On a
/// hook failure, roll the just-installed item back (remove its links and store
/// copy via the file registry) so it is left not installed, then propagate the
/// error. `accept` names the item hook events (HOOK-83) and the build hook
/// (HOOK-74) that run unattended.
///
/// `is_update` says this install replaces an existing install of the same
/// effective name, in which case the item's update hooks run in place of its
/// install hooks when it declares any (HOOK-125). In practice that is
/// `upgrade`'s in-place swap: the `learn` paths drop already-installed items
/// from the closure before reaching here (CLI-157, DEP-23), and an upgrade
/// RENAME is a removal plus a first install, not a re-install.
pub(in crate::commands) fn install_item(
    paths: &Paths,
    item: &CatalogItem,
    opts: InstallOpts<'_>,
) -> Result<crate::manifest::InstalledItem> {
    let InstallOpts {
        commit,
        siblings,
        force,
        accept,
        is_update,
    } = opts;
    // spec: LIFE-50 -- refuse cleanly on a platform mind's symlink model does not
    // support, before creating (or reusing) any link.
    require_link_platform(paths)?;
    // spec: LOBE-8 -- every install path (the `--json` and profile installs
    // do not pass through the `learn` preview) names the lobe before the
    // first link; once per source and lobe, so a preview's callout stands.
    call_out_lobes(paths, std::iter::once(item));
    // spec: HOOK-125 -- on a re-install the item's update hooks replace them.
    let install_hooks = item.install_time_hooks(is_update);
    let hook_env = if item.build.is_some() || !install_hooks.is_empty() {
        catalog_item_hook_env(paths, item)?
    } else {
        crate::hook::HookEnv::default()
    };
    let mut installed = install::install(
        paths,
        item,
        commit,
        siblings,
        force,
        accept.build,
        &hook_env,
    )?;
    // HOOK-86: run every resolved install hook in declaration order (the scalar
    // shorthand is folded in as the first required hook). On a hook failure, roll
    // the just-installed item back.
    if !install_hooks.is_empty() {
        let store = paths.mind_home.join(&installed.store);
        match install::run_item_install_hooks(
            item,
            &install_hooks,
            &store,
            commit,
            accept,
            &hook_env,
        ) {
            // spec: HOOK-110 -- persist the ran/skipped outcome on the item's
            // manifest record so a later `hooks run` (HOOK-102) does not treat
            // an already-run (or already-offered) hook as never having been
            // offered.
            Ok(recorded) => installed.install_hooks = recorded,
            Err(e) => {
                let _ = install::uninstall(paths, &installed);
                return Err(e);
            }
        }
    }
    Ok(installed)
}

/// Run an item's uninstall hooks (HOOK-82, HOOK-86) in declaration order if any
/// are declared, then remove the item via its file registry. `uninstall_hooks`
/// come from the live source catalog (nothing is recorded for them, HOOK-84) and
/// are empty when the source or item is no longer available, in which case removal
/// proceeds with no hook. A hook failure propagates BEFORE removal, leaving the
/// item installed.
pub(in crate::commands) fn uninstall_item(
    paths: &Paths,
    item: &crate::manifest::InstalledItem,
    uninstall_hooks: &[&crate::discovery::mindfile::ResolvedHook],
    commit: &str,
    accept: crate::hook::Accept,
) -> Result<()> {
    if !uninstall_hooks.is_empty() {
        let store = paths.mind_home.join(&item.store);
        if store.exists() {
            let hook_env = item_hook_env(paths, &item.source, item.profiles.clone())?;
            install::run_item_uninstall_hooks(
                item,
                uninstall_hooks,
                &store,
                commit,
                accept,
                &hook_env,
            )?;
        }
    }
    install::uninstall(paths, item)
}
