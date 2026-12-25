//! Applying a curate plan: registrations, installs, pins, and unlistings.

use super::*;

/// Apply the plan in order, returning the applied change ids and anything the
/// registration path skipped, plus (under `--json`) the profile leftovers the
/// applied profile changes left.
pub(super) fn apply(
    paths: &Paths,
    ordered: Vec<&Change>,
    flags: &CurateFlags,
) -> Result<(Vec<String>, Vec<SkippedEntry>, Vec<String>)> {
    let out = crate::render::ctx();
    let flow = InstallFlow {
        yes: true,
        clobber: commands::Clobber::Prompt,
        accept: flags.accept,
    };
    let mut run = Applied::default();

    // spec: CUR-10 -- the upgrade pass runs before any removal.
    let (removals, others): (Vec<&Change>, Vec<&Change>) = ordered
        .into_iter()
        .filter(|c| applies(c, flags.prune))
        .partition(|c| matches!(c.action, Action::Unlist { .. }));
    for change in others {
        apply_change(paths, change, flags, flow, &mut run)
            .inspect_err(|_| run.note_stop(change.kind, &change.source))?;
    }
    if !run.upgrade_scope.is_empty() {
        // Already fetched by CUR-2 (or deliberately not, under --no-sync), so
        // the pass never re-fetches here.
        // spec: CUR-6 -- scoped to the curated set.
        commands::upgrade(
            paths,
            commands::UpgradeOpts {
                no_sync: true,
                sources: commands::SourceScope::Names(&run.upgrade_scope, None),
                ..commands::UpgradeOpts::new(true, flags.accept)
            },
        )
        .inspect_err(|_| run.note_stop("upgrade", &run.upgrade_scope.join(", ")))?;
        run.ids.append(&mut run.upgrades);
    }
    for change in removals {
        apply_change(paths, change, flags, flow, &mut run)
            .inspect_err(|_| run.note_stop(change.kind, &change.source))?;
    }
    let leftovers = profile_leftovers(paths, &run.noted, out.json);
    if !out.json && !run.ids.is_empty() {
        println!("{} applied {} change(s)", out.ok(), run.ids.len());
    }
    Ok((run.ids, run.skipped, leftovers))
}

/// Apply one change. An `upgrade` is only queued, for the run's one upgrade pass.
fn apply_change(
    paths: &Paths,
    change: &Change,
    flags: &CurateFlags,
    flow: InstallFlow,
    run: &mut Applied,
) -> Result<()> {
    match &change.action {
        Action::Register {
            curator,
            toml_path,
            entry,
        } => {
            let entry = commands::CuratedEntry {
                curator,
                toml_path,
                entry,
            };
            apply_register(paths, &change.source, entry, flow, run)?;
        }
        Action::Install { source, refs } => {
            match refs {
                Some(list) => commands::install_source_items_subset(paths, source, list, flow)?,
                None => commands::install_source_items(paths, source, flow)?,
            };
            run.ids.push(format!("install:{source}"));
        }
        Action::InstallProfiles {
            source,
            selection,
            install_items,
        } => {
            apply_profiles(paths, source, selection, install_items.as_ref(), flow, run)?;
        }
        Action::Repin { source, pin, url } => {
            let pin = match url {
                Some(url) => commands::resolve_link_ref(url, pin.clone())?,
                None => pin.clone(),
            };
            commands::repin_source(paths, source, PinRequest::Follow(pin))?;
            // spec: CUR-10 -- the repin moved the clone, so the source's
            // installed items join the upgrade pass even when they were
            // current at plan time and no `upgrade` change was planned.
            run.queue_upgrade(source);
            run.ids.push(format!("repin:{source}"));
        }
        Action::Upgrade { source } => {
            run.queue_upgrade(source);
            run.upgrades.push(format!("upgrade:{source}"));
        }
        Action::Unlist { source } => {
            // spec: CUR-7 -- `--prune` only (guarded by `applies`), and the
            // ordinary uninstall path: hooks, links, and store copies all
            // go through `unmeld`.
            // spec: CLI-28 -- `unmeld`'s selector is glob-aware, and a link
            // instance's identity embeds the linked repo path (LNK-4), so
            // `host/o/r#skills/pdf[x]` would be compiled as a PATTERN:
            // `unmeld` would drop whatever unrelated source that pattern
            // happens to match, or fail outright on an unbalanced bracket.
            // Escaping is a no-op for an identity with no metacharacters,
            // so the ordinary case is unchanged. Same idiom as
            // `link_meld_remedy`'s.
            commands::unmeld(
                paths,
                &glob::Pattern::escape(source),
                false,
                true,
                flags.accept,
                None,
            )?;
            run.ids.push(format!("unlist:{source}"));
        }
        Action::Advisory => {}
    }
    Ok(())
}

/// What the changes applied so far have accumulated.
#[derive(Default)]
struct Applied {
    /// The applied change ids.
    ids: Vec<String>,
    skipped: Vec<SkippedEntry>,
    // spec: CUR-6 -- the upgrade pass runs once over every source that needs it,
    // not once per source: one report, one hook re-run pass.
    upgrade_scope: Vec<String>,
    /// The ids of the queued `upgrade` changes, applied once that pass is done.
    upgrades: Vec<String>,
    /// Sources whose profile install was applied, for the PROF-40 leftovers
    /// note after the upgrade pass.
    noted: Vec<String>,
}

impl Applied {
    /// Add `source` to the run's upgrade pass, once.
    fn queue_upgrade(&mut self, source: &String) {
        if !self.upgrade_scope.contains(source) {
            self.upgrade_scope.push(source.clone());
        }
    }

    /// Name on stderr the change whose error is about to end the run.
    // spec: CUR-10
    fn note_stop(&self, kind: &str, source: &str) {
        eprintln!(
            "note: `curate` stopped at `{kind}` for {}; {} change(s) before it stay applied",
            strip_ansi(source),
            self.ids.len()
        );
    }
}

/// Register a newly listed entry and install what it declares.
fn apply_register(
    paths: &Paths,
    source: &str,
    entry: commands::CuratedEntry,
    flow: InstallFlow,
    run: &mut Applied,
) -> Result<()> {
    let (curator, nested) = (entry.curator, entry.entry);
    let policy = paths.settings().policy()?;
    let prefer_ssh = paths.settings().config()?.ssh;
    let mut registry = Registry::load(paths)?;
    let added = commands::meld_curated_entry(
        paths,
        &mut registry,
        entry,
        policy.as_ref(),
        prefer_ssh,
        flow.accept,
        &mut run.skipped,
    )?;
    registry.save(paths)?;
    if added == 0 {
        return Ok(());
    }
    // spec: CUR-3 -- and install what the entry declares, in the same run. This
    // is the half `sync`'s re-walk does not do.
    install_declared(
        paths,
        source,
        curator,
        nested,
        flow,
        &mut run.skipped,
        &mut run.noted,
    )?;
    if let Some(reg) = registry.find(source) {
        run.skipped
            .extend(report_unoffered_items(paths, curator, reg, nested));
    }
    run.ids.push(format!("register:{source}"));
    Ok(())
}

/// Install a changed profile selection on a registered source.
fn apply_profiles(
    paths: &Paths,
    source: &String,
    selection: &crate::profile::Selection,
    install_items: Option<&Vec<String>>,
    flow: InstallFlow,
    run: &mut Applied,
) -> Result<()> {
    // spec: PROF-27 -- the profile install, recording the enabled set; only
    // members missing from the snapshot are offered.
    let registry = Registry::load(paths)?;
    if let Some(reg) = registry.find(source) {
        match install_entry_profiles(paths, reg, selection, install_items, flow, true) {
            Ok(applied) => {
                if applied && !run.noted.contains(source) {
                    run.noted.push(source.clone());
                }
            }
            Err(e) => {
                // spec: HOOK-172 -- a member's hook failing is not a bad
                // selection: it stops the run.
                if e.is_hook_stop() {
                    return Err(e);
                }
                warn_skip(source, "could not install the entry's profiles", &e);
                run.skipped.push(SkippedEntry::new(
                    source.clone(),
                    "profile_selection_invalid",
                ));
                return Ok(());
            }
        }
    }
    // spec: PROF-41 PROF-39 -- a change that disabled a profile of a source
    // declaring `prune` puts the source in this run's upgrade pass, which prunes
    // the leftovers.
    let before: Vec<String> = registry
        .find(source)
        .and_then(|s| s.profiles.clone())
        .unwrap_or_default();
    let after_registry = Registry::load(paths)?;
    let after: Vec<String> = after_registry
        .find(source)
        .and_then(|s| s.profiles.clone())
        .unwrap_or_default();
    if before.iter().any(|p| !after.contains(p))
        && after_registry
            .find(source)
            .is_some_and(|s| commands::declares_prune(paths, s))
    {
        run.queue_upgrade(source);
    }
    run.ids.push(format!("install:{source}"));
    Ok(())
}

/// Report the profile leftovers of the noted sources: printed in text mode,
/// returned sorted and sanitized under `--json`.
// spec: PROF-41 PROF-39 -- read after the upgrade pass, so a pruning source the
// pass cleaned up prints nothing.
fn profile_leftovers(paths: &Paths, noted: &[String], json: bool) -> Vec<String> {
    let mut leftovers: Vec<String> = Vec::new();
    for source in noted {
        if json {
            leftovers.extend(commands::source_profile_leftovers(paths, source).0);
        } else {
            commands::note_profile_leftovers(paths, source);
        }
    }
    leftovers.sort();
    leftovers.dedup();
    leftovers.iter().map(|k| strip_ansi(k)).collect()
}

/// Install what a curator entry declares for an already-registered source
/// (CUR-4): the DSC-62 subset when it names one, else everything when DSC-58
/// `install = true`, else nothing.
pub(super) fn install_declared(
    paths: &Paths,
    source: &str,
    curator: &str,
    entry: &NestedSource,
    flow: InstallFlow,
    skipped: &mut Vec<SkippedEntry>,
    noted: &mut Vec<String>,
) -> Result<()> {
    // spec: PROF-26 -- an entry routed to profiles installs through them, the
    // same rule `meld` applies to the entry.
    let registry = Registry::load(paths)?;
    if let Some(reg) = registry.find(source) {
        match commands::curated_profile_route(paths, reg, entry, curator) {
            Ok(Some((selection, _))) => {
                return match install_entry_profiles(
                    paths,
                    reg,
                    &selection,
                    entry.install_items.as_ref(),
                    flow,
                    false,
                ) {
                    Ok(applied) => {
                        if applied {
                            noted.push(source.to_string());
                        }
                        Ok(())
                    }
                    // spec: HOOK-172 -- a member's hook failing is not a bad
                    // selection: it stops the run.
                    Err(e) if e.is_hook_stop() => Err(e),
                    Err(e) => {
                        warn_skip(source, "could not install the entry's profiles", &e);
                        skipped.push(SkippedEntry::new(
                            source.to_string(),
                            "profile_selection_invalid",
                        ));
                        Ok(())
                    }
                };
            }
            Ok(None) => {}
            Err(e) => {
                warn_skip(source, "could not install the entry's profiles", &e);
                skipped.push(SkippedEntry::new(
                    source.to_string(),
                    "profile_selection_invalid",
                ));
                return Ok(());
            }
        }
    }
    match declared_installs(entry) {
        Some(Some(refs)) => {
            commands::install_source_items_subset(paths, source, &refs, flow).map(drop)
        }
        Some(None) => commands::install_source_items(paths, source, flow).map(drop),
        None => Ok(()),
    }
}

/// What an entry declares for install: `Some(Some(refs))` for a DSC-62 subset,
/// `Some(None)` for DSC-58 "all", `None` for a register-only entry.
pub(super) fn declared_installs(entry: &NestedSource) -> Option<Option<Vec<String>>> {
    match &entry.install_items {
        Some(refs) if !refs.is_empty() => Some(Some(refs.clone())),
        Some(_) => None, // an empty list is "offer nothing" (DSC-62)
        None if entry.install => Some(None),
        None => None,
    }
}

/// The members a profile-routed entry would install now (PROF-27): the
/// expansion of its enabled set minus the source's snapshot (PROF-23: a member
/// the consumer forgot stays in the snapshot and is not re-proposed) minus what
/// is installed, plus any `install-items` the entry names that are not
/// installed. `None` when the entry is not routed to profiles; the second
/// element is the enabled profile names.
pub(super) fn pending_profile_installs(
    paths: &Paths,
    manifest: &Manifest,
    source: &Source,
    entry: &NestedSource,
    curator: &str,
) -> Result<Option<(Vec<String>, Vec<String>)>> {
    let Some((_, enabled)) = commands::curated_profile_route(paths, source, entry, curator)? else {
        return Ok(None);
    };
    let items = catalog::scan(paths, &commands::single(source))?;
    let table = commands::source_profile_table(paths, source)?;
    let expansion = match &table {
        Some(t) if !enabled.is_empty() => {
            // spec: PROF-5 -- an exact member naming no item is BadReference.
            crate::profile::expand(t, &enabled, &items, &source.name)?
        }
        _ => crate::profile::Expansion::default(),
    };
    let snapshot = source.profile_snapshot.clone().unwrap_or_default();
    let diff = crate::profile::diff(&snapshot, &expansion);
    let mut pending: Vec<String> = Vec::new();
    for (key, _) in &diff.additions {
        if let Some(it) = items
            .iter()
            .find(|it| format!("{}:{}", it.kind.as_str(), it.name) == *key)
            && !manifest.items.contains_key(it.key().as_str())
        {
            pending.push(it.display_key());
        }
    }
    if let Some(refs) = entry.install_items.as_ref().filter(|r| !r.is_empty()) {
        pending.extend(pending_installs(
            paths,
            manifest,
            source,
            &Some(refs.clone()),
        )?);
    }
    pending.sort();
    pending.dedup();
    Ok(Some((pending, enabled)))
}

/// Whether two profile-name lists hold the same names, in any order.
pub(super) fn same_names(a: &[String], b: &[String]) -> bool {
    let a: std::collections::BTreeSet<&String> = a.iter().collect();
    let b: std::collections::BTreeSet<&String> = b.iter().collect();
    a == b
}

/// The recorded profile names `enabled` leaves out, comma-joined (PROF-41).
pub(super) fn disabled_names(recorded: Option<&[String]>, enabled: &[String]) -> String {
    recorded
        .unwrap_or_default()
        .iter()
        .filter(|p| !enabled.contains(p))
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ")
}

/// Apply a profile-routed entry (PROF-27): the profile install with
/// `only_missing_from_snapshot` and the entry's selection, recording the
/// entry's profiles on the source. `only_missing` is false at first
/// registration, when there is no snapshot to honor. Returns whether the
/// install was applied; the PROF-40 leftovers note is the caller's, printed
/// after the run's upgrade pass so it never names items that pass pruned.
pub(super) fn install_entry_profiles(
    paths: &Paths,
    source: &Source,
    selection: &crate::profile::Selection,
    install_items: Option<&Vec<String>>,
    flow: InstallFlow,
    only_missing: bool,
) -> Result<bool> {
    // `install-items` joins the batch as bare patterns (DSC-62 silent-skip).
    let mut patterns: Vec<String> = Vec::new();
    if let Some(refs) = install_items.filter(|r| !r.is_empty()) {
        let items = catalog::scan(paths, &commands::single(source))?;
        patterns = crate::resolve::select_by_bare_refs(&items, refs)
            .into_iter()
            .map(|it| format!("{}:{}", it.kind.as_str(), it.name))
            .collect();
    }
    let req = commands::ProfileInstall {
        source_name: &source.name,
        selection,
        learn_patterns: &patterns,
        only_missing_from_snapshot: only_missing,
        // spec: PROF-41 -- the entry's selection is the source's whole set.
        replace: true,
    };
    Ok(commands::install_source_profiles_once(paths, &req, flow)?.applied)
}
