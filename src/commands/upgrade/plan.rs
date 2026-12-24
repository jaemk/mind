//! Planning an upgrade: which sources and items are in scope and what changes.

use super::*;
use crate::manifest::InstalledItem;
use crate::resolve::ItemRef;
use crate::source::Source;

/// What an upgrade pass found pending, computed by [`plan_upgrade`] before
/// anything is confirmed, and consumed by [`preview_upgrade`] or
/// [`apply_upgrade`].
pub(super) struct UpgradePlan {
    pub(super) policy: Option<Policy>,
    pub(super) registry: Registry,
    pub(super) manifest: Manifest,
    pub(super) catalog: Vec<CatalogItem>,
    pub(super) unscannable: Vec<String>,
    pub(super) hook_scope: Option<HashSet<String>>,
    pub(super) multi_source_note: Option<String>,
    pub(super) source_plan: Vec<crate::hook::consent::PlannedHook>,
    pub(super) tracking: ProfileTracking,
    pub(super) whole: WholeTracking,
    pub(super) ignored: Vec<NewItem>,
    pub(super) pending: Vec<Upgrade>,
    pub(super) prunes: Vec<crate::manifest::InstalledItem>,
    pub(super) left_prunes: Vec<crate::manifest::InstalledItem>,
    pub(super) version_rows: Vec<SourceVersionJson>,
    pub(super) breaking_moves: Vec<BreakingMoveJson>,
    pub(super) home_moves: Vec<HomeMoveJson>,
    /// The sources whose items the pass left alone, and why.
    pub(super) skipped: Vec<SkippedEntry>,
}

/// The sources whose pending items hooks a plan lists (HOOK-198): the
/// HOOK-11 scope, or every source.
pub(super) fn sources_in_scope(
    registry: &Registry,
    hook_scope: Option<&HashSet<String>>,
) -> Vec<String> {
    registry
        .sources
        .iter()
        .map(|s| s.name.clone())
        .filter(|n| hook_scope.is_none_or(|s| s.contains(n)))
        .collect()
}

/// Settle breaking releases, follow declared homes, track profiles and whole
/// sources, and compute each in-scope item's delta. Under `opts.preview`
/// nothing is saved.
pub(super) fn plan_upgrade(paths: &Paths, opts: &UpgradeOpts<'_>) -> Result<UpgradePlan> {
    let UpgradeOpts {
        yes,
        item_ref,
        no_sync,
        sources: source_scope,
        keys: key_scope,
        accept,
        preview,
        allow_breaking,
        new_items: mode,
    } = *opts;
    let out = crate::render::ctx();
    // POL-3: load the managed policy once (fail closed on Err; None = inert).
    let policy = paths.settings().policy()?;
    // spec: LIFE-53 -- before the fetch below can bring in new items, mark the
    // sources whose items are all installed, so those items read as new.
    if !preview {
        record_whole_sources(paths, None)?;
    }
    let mut registry = Registry::load(paths)?;

    let (source_scope, source_filter_desc): (Option<HashSet<String>>, Option<&str>) =
        match source_scope {
            SourceScope::All => (None, None),
            SourceScope::Names(names, desc) => (Some(names.iter().cloned().collect()), desc),
            // spec: CLI-244 -- the same filter `sync <source>` takes (CLI-231).
            SourceScope::Filter(sel) => {
                crate::resolve::validate_source_selector(sel)?;
                let names = select_sources(&registry, sel)?;
                (Some(names.into_iter().collect()), Some(sel))
            }
        };

    // spec: CLI-169 - sync each involved source before computing deltas, unless
    // --no-sync is given. Per-source failures are reported and skipped (CLI-54);
    // the upgrade pass runs on the sources that did succeed.
    // spec: CLI-244 -- a source scope narrows the fetch too, so `upgrade
    // --source <filter>` syncs only the sources it names.
    if !no_sync {
        sync_sources_for_upgrade_scoped(
            paths,
            &mut registry,
            item_ref,
            source_scope.as_ref(),
            &out,
        )?;
    }

    let manifest = Manifest::load(paths)?;

    let filter = item_ref.map(parse_item_ref).transpose()?;
    // spec: TUI-72 TUI-73 - the TUI's confirmed-key scope (exact `kind:name`
    // match), analogous to `source_scope` but by item identity rather than by
    // source or by `filter`'s glob.
    let key_scope: Option<HashSet<String>> = key_scope.map(|keys| keys.iter().cloned().collect());

    // HOOK-11 scope: a scoped `upgrade <item>` (or a scoped `sync <source>
    // --upgrade`, CLI-232, or a scoped TUI key-set apply, TUI-73) must not
    // re-run install hooks (arbitrary code) for sources unrelated to the
    // targeted item/source. When a filter is present, restrict the hook
    // re-run to sources that have at least one INSTALLED item matching the
    // filter (the same scoping the per-item loop uses via
    // `installed_matches_glob`); same for a key scope, restricted to sources
    // that have at least one installed item whose KEY is in the set; when a
    // source scope is present, intersect with it too (a `sync <source>
    // --upgrade` names the source directly). With none of the three, `None`
    // means every source is in scope, leaving the unscoped behavior unchanged.
    let from_filter: Option<HashSet<String>> = filter.as_ref().map(|f| {
        sources_with_item(&manifest, |it| {
            crate::resolve::installed_matches_glob(it, f)
        })
    });
    let from_keys: Option<HashSet<String>> = key_scope
        .as_ref()
        .map(|keys| sources_with_item(&manifest, |it| keys.contains(it.key().as_str())));

    // spec: VER-62 -- breaking releases are settled before the pass, so an
    // accepted source's items upgrade through the ordinary path below. The
    // `[item]`/`--source` scoping narrows it like the rest (VER-63).
    let breaking_scope = |name: &str| {
        [&source_scope, &from_filter, &from_keys]
            .iter()
            .all(|s| s.as_ref().is_none_or(|s| s.contains(name)))
    };
    // POL-12: a source the policy no longer allows is not moved.
    let blocked: HashSet<String> = registry
        .sources
        .iter()
        .filter(|s| !policy_admits(policy.as_ref(), s))
        .map(|s| s.name.clone())
        .collect();
    // spec: CLI-263 -- a preview lists them, unapplied.
    let breaking_moves = settle_breaking_moves(
        paths,
        &mut registry,
        &|name| breaking_scope(name) && !blocked.contains(name),
        yes,
        !preview && allow_breaking,
        preview,
        &out,
    )?;
    // Only an unscoped or source-scoped pass moves or tracks a source: an
    // `upgrade <item>` filter or the TUI's confirmed-key apply names items.
    let whole_pass = filter.is_none() && key_scope.is_none();
    // spec: HOME-15 -- with each clone at its new commit, a source whose own
    // `mind-home` now names another home moves there, and the pass below
    // reinstalls its items in that home (HOME-8) and links them into the lobe
    // now in effect (LOBE-5).
    let mut home_moves = Vec::new();
    if whole_pass {
        let admits = |s: &Source| {
            source_scope.as_ref().is_none_or(|sc| sc.contains(&s.name))
                && policy_admits(policy.as_ref(), s)
        };
        // spec: CLI-263 -- a preview reports the moves instead.
        let (moved, predicted) = follow_declared_homes(paths, &registry, &admits, accept, preview)?;
        home_moves = predicted;
        if moved {
            registry = Registry::load(paths)?;
        }
    }
    // spec: VER-91 -- the `--json` result carries each in-scope version-pinned
    // source's release state, and the breaking moves apart from the applied
    // changes.
    let version_rows = source_versions(&registry, &breaking_scope);

    let hook_scope = intersect_scopes([from_filter, source_scope.clone(), from_keys]);
    // spec: CLI-235 CLI-244 -- the raw filter TEXT to echo in the note (M19):
    // an `item_ref` (the `upgrade <item>` case) doubles as its own filter
    // text, and `source_filter_desc` is the `sync <source>` / `upgrade
    // --source` string; both are quoted when both shaped the scope. Neither
    // exists for the TUI's key-scoped apply, which has no text to echo.
    let filter_desc: Vec<&str> = [item_ref, source_filter_desc]
        .into_iter()
        .flatten()
        .collect();
    let multi_source_note = disclose_multi_source(hook_scope.as_ref(), &filter_desc);

    // HOOK-11, HOOK-121, HOOK-122: each source's pending source-level hooks
    // for this update -- its update hooks when it declares any, else its
    // recorded install hooks -- when the commit has advanced past the commit the
    // hook last ran at (or it was recorded but never run). This is a
    // source-level pass, separate from the per-item upgrade loop below.
    //
    // spec: HOOK-180 HOOK-183 -- they are listed in the plan and run only after
    // it is answered (`run_source_pass` below), never before the pending
    // upgrades are shown.
    let source_plan = source_hooks_plan(
        paths,
        &registry,
        accept,
        hook_scope.as_ref(),
        policy.as_ref(),
    );

    let (catalog, unscannable) = scan_for_upgrade(paths, &registry, hook_scope.as_ref(), preview);
    // The sources whose profiles, leftovers, and new items this pass tracks.
    let tracked: Vec<&Source> = registry
        .sources
        .iter()
        .filter(|s| {
            whole_pass
                && source_scope.as_ref().is_none_or(|sc| sc.contains(&s.name))
                && !unscannable.contains(&s.name)
                && policy_admits(policy.as_ref(), s)
        })
        .collect();
    // spec: PROF-21 PROF-22 PROF-23 PROF-24 -- re-expand each profile-tracked
    // source's enabled set.
    let profile_sources: Vec<String> = tracked
        .iter()
        .filter(|s| s.is_profile_tracked())
        .map(|s| s.name.clone())
        .collect();
    // spec: LIFE-54 -- the same for sources installed whole; a profile-tracked
    // source is tracked by its profiles instead.
    let whole_sources: Vec<String> = tracked
        .iter()
        .filter(|s| s.whole_snapshot.is_some() && !s.is_profile_tracked())
        .map(|s| s.name.clone())
        .collect();
    // spec: PROF-39 -- computed before the tracking so the departures it reports
    // can say they are being pruned.
    let leftover_keys = pruned_leftover_keys(paths, &tracked, &manifest, &catalog)?;
    let tracking = track_profiles_for_upgrade(
        paths,
        &profile_sources,
        &catalog,
        mode,
        &leftover_keys,
        preview,
    )?;
    let whole = track_whole_for_upgrade(paths, &whole_sources, &catalog, mode, preview)?;
    let ignored: Vec<NewItem> = tracking
        .ignored
        .iter()
        .chain(&whole.ignored)
        .cloned()
        .collect();
    if !out.json {
        note_unproposed_new_items(tracking.skipped + whole.skipped, &ignored, preview);
    }
    // Tracking may have persisted snapshot/tag changes; read them back so the
    // pass below (and its manifest save) starts from them.
    let manifest = if profile_sources.is_empty() && whole_sources.is_empty() {
        manifest
    } else {
        registry = Registry::load(paths)?;
        Manifest::load(paths)?
    };

    let delta = ItemScan {
        paths,
        filter: filter.as_ref(),
        source_scope: source_scope.as_ref(),
        key_scope: key_scope.as_ref(),
        policy: policy.as_ref(),
        registry: &registry,
        catalog: &catalog,
        unscannable: &unscannable,
        leftover_keys: &leftover_keys,
    };
    let Delta {
        pending,
        prunes,
        left_prunes,
        skipped,
    } = delta.run(&manifest)?;
    warn_apparent_breaks(
        &registry,
        &manifest,
        &catalog,
        hook_scope.as_ref(),
        &prunes,
        &out,
    );

    Ok(UpgradePlan {
        policy,
        registry,
        manifest,
        catalog,
        unscannable,
        hook_scope,
        multi_source_note,
        source_plan,
        tracking,
        whole,
        ignored,
        pending,
        prunes,
        left_prunes,
        version_rows,
        breaking_moves,
        home_moves,
        skipped,
    })
}

/// The sources with at least one installed item that `matches`.
fn sources_with_item(
    manifest: &Manifest,
    matches: impl Fn(&InstalledItem) -> bool,
) -> HashSet<String> {
    manifest
        .items
        .values()
        .filter(|it| matches(it))
        .map(|it| it.source.clone())
        .collect()
}

/// The sources every scoping mechanism in play admits, or `None` when there is
/// no scope.
fn intersect_scopes(scopes: [Option<HashSet<String>>; 3]) -> Option<HashSet<String>> {
    scopes
        .into_iter()
        .flatten()
        .reduce(|acc, c| acc.intersection(&c).cloned().collect())
}

/// Print the multi-source disclosure when the scope spans more than one source,
/// and return it.
// spec: CLI-234 -- its scope covers every scoping mechanism in play (a filter, a
// source scope, or a key scope). `CLI-233`'s original form derived the note's
// names from `source_scope` alone (the `sync <filter> --upgrade` case only), so
// `upgrade '<suffix>#*'` -- an identical HOOK-11 blast radius, every matched
// source's items upgraded and its install hook possibly re-run -- never
// populated it.
// spec: CLI-244 -- `upgrade <item> --source <filter>` combines two mechanisms;
// the pass touches only the sources every one admits, so the note names their
// intersection (the same set the HOOK-11 re-run is scoped to), not the union,
// which would name a source the pass never touches.
// spec: CLI-235 -- printed above the source hooks and unconditional on
// `yes`/`pending` (M1: this used to print only from inside the `!yes`
// confirmation block, which is reached AFTER `rerun_source_hooks` already ran,
// and only when a pending upgrade existed).
fn disclose_multi_source(
    hook_scope: Option<&HashSet<String>>,
    filter_desc: &[&str],
) -> Option<String> {
    let mut names: Vec<String> = hook_scope.into_iter().flatten().cloned().collect();
    names.sort();
    let note = multi_source_upgrade_note(&names, filter_desc);
    // `--json`'s stdout carries exactly one JSON document
    // (tests/cli/json_stdout.rs), so the disclosure goes to stderr there (also
    // covers `--json --yes`, which has no `ConfirmationRequired` to carry it).
    // The `!yes` `--json` refusal still folds this same note into
    // `ConfirmationRequired.action` (CLI-233).
    if let Some(note) = &note {
        let out = crate::render::ctx();
        if out.json {
            eprintln!("{} {note}", out.warn());
        } else {
            println!("  {} {note}", out.warn());
        }
    }
    note
}

/// Scan every source, returning the catalog and the sources that could not be
/// checked.
// spec: CLI-211 -- a source that cannot be scanned (missing clone, or any other
// per-source scan failure) must not silently drop its items out of the delta
// computation and leave the run reporting "up to date". Each is scanned
// independently and every failure named and remembered, so the final report
// cannot claim everything is up to date while a source was never checked.
fn scan_for_upgrade(
    paths: &Paths,
    registry: &Registry,
    hook_scope: Option<&HashSet<String>>,
    preview: bool,
) -> (Vec<CatalogItem>, Vec<String>) {
    let out = crate::render::ctx();
    let mut catalog: Vec<CatalogItem> = Vec::new();
    let mut unscannable: Vec<String> = Vec::new();
    for s in &registry.sources {
        // spec: LOBE-2 -- a lobe that is refused holds its source back like a
        // scan failure, so one source's lobe cannot stop the others' upgrades.
        let checked = catalog::scan_source(paths, s, &mut catalog)
            .and_then(|()| paths.source_lobe(&s.name).map(drop));
        if let Err(e) = checked {
            catalog.retain(|c| c.source != s.name);
            if preview && hook_scope.is_some_and(|scope| !scope.contains(&s.name)) {
                continue;
            }
            unscannable.push(s.name.clone());
            // spec: CLI-279 DSC-95
            eprintln!(
                "{} could not check {}: {}\n  run `mind sync` or `mind introspect` to diagnose",
                out.warn(),
                strip_ansi(&s.name),
                crate::sanitize::strip_ansi_lines(e.to_string().trim_end())
            );
        }
    }
    (catalog, unscannable)
}

/// The profile leftovers of each tracked source that declares `prune`.
// spec: PROF-39
fn pruned_leftover_keys(
    paths: &Paths,
    tracked: &[&Source],
    manifest: &Manifest,
    catalog: &[CatalogItem],
) -> Result<Vec<String>> {
    let candidates: Vec<&Source> = tracked
        .iter()
        .copied()
        .filter(|s| {
            manifest
                .items
                .values()
                .any(|m| m.source == s.name && !m.profiles.is_empty())
                && clone_dir_checked(paths, s).is_ok_and(|d| d.is_dir())
                && declares_prune(paths, s)
        })
        .collect();
    let mut keys: Vec<String> = Vec::new();
    if !candidates.is_empty() {
        let graph = manifest_graph(catalog, manifest);
        for s in candidates {
            match profile_leftovers(paths, catalog, manifest, &graph, s) {
                Ok(found) => keys.extend(found),
                // spec: PROF-43 -- the tracking warns about it.
                Err(MindError::BadReference { .. }) => {}
                Err(e) => return Err(e),
            }
        }
    }
    Ok(keys)
}

/// What the item pass found.
#[derive(Default)]
struct Delta {
    pending: Vec<Upgrade>,
    /// spec: LIFE-57 -- installed items of a source that declares `prune` and no
    /// longer offers them.
    prunes: Vec<InstalledItem>,
    /// spec: PROF-39 -- installed items its enabled profiles no longer want, of a
    /// source that declares `prune`.
    left_prunes: Vec<InstalledItem>,
    /// The sources with an item in scope that is left alone, each once.
    skipped: Vec<SkippedEntry>,
}

/// What the item pass reads: the scopes, and the sources as they stand.
struct ItemScan<'a> {
    paths: &'a Paths,
    filter: Option<&'a ItemRef>,
    source_scope: Option<&'a HashSet<String>>,
    key_scope: Option<&'a HashSet<String>>,
    policy: Option<&'a Policy>,
    registry: &'a Registry,
    catalog: &'a [CatalogItem],
    unscannable: &'a [String],
    leftover_keys: &'a [String],
}

impl ItemScan<'_> {
    /// Sort every installed item into an upgrade, a prune, or neither.
    fn run(&self, manifest: &Manifest) -> Result<Delta> {
        let mut delta = Delta::default();
        // Whether each source declares `prune`, asked once per source.
        let mut prune_sources: std::collections::HashMap<String, bool> =
            std::collections::HashMap::new();

        for installed in manifest.items.values() {
            if !self.considers(installed, &mut delta.skipped) {
                continue;
            }
            // spec: PROF-39 -- a profile leftover is pruned, not upgraded.
            if self
                .leftover_keys
                .iter()
                .any(|k| *k == installed.key().as_str())
            {
                delta.left_prunes.push(installed.clone());
                continue;
            }
            // Match on stable identity (source, kind, bare_name) so a prefix
            // change is seen as a rename of the same item, not an
            // orphan-plus-new-item.
            let Some(cat) = self.catalog.iter().find(|c| {
                c.kind == installed.kind
                    && c.name == installed.bare_name
                    && c.source == installed.source
            }) else {
                // Source dropped or item removed upstream; reported by
                // introspect, and pruned here when the source declares `prune`
                // (LIFE-57). A source that could not be scanned, or has no
                // clone, says nothing about what it dropped.
                if let Some(s) = self.registry.find(&installed.source)
                    && !self.unscannable.contains(&s.name)
                    // spec: DSC-123 -- skipped for an unreadable manifest, so
                    // still shipped.
                    && !catalog::dropped_as_unreadable(
                        &installed.source,
                        installed.kind,
                        &installed.bare_name,
                    )
                    && clone_dir_checked(self.paths, s).is_ok_and(|d| d.is_dir())
                    && *prune_sources
                        .entry(s.name.clone())
                        .or_insert_with(|| declares_prune(self.paths, s))
                {
                    delta.prunes.push(installed.clone());
                }
                continue;
            };
            delta.pending.extend(self.pending_upgrade(installed, cat)?);
        }
        delta.prunes.sort_by_key(|i| i.key());
        delta.left_prunes.sort_by_key(|i| i.key());
        Ok(delta)
    }

    /// Whether the pass looks at `installed`. Says why when an in-scope item is
    /// skipped, and records its source in `skipped`.
    fn considers(&self, installed: &InstalledItem, skipped: &mut Vec<SkippedEntry>) -> bool {
        let (why, entry) = match upgrade_item_disposition(
            installed,
            self.filter,
            self.source_scope,
            self.key_scope,
            self.policy,
            self.registry,
        ) {
            UpgradeDisposition::Consider => return true,
            // Out of the scoped selection: silent skip, no output.
            UpgradeDisposition::OutOfScope => return false,
            // POL-12: in-scope but the source is no longer allowed by the locked
            // allowlist. The item-ref filter is checked first, so a scoped
            // upgrade never emits skip lines for out-of-scope sources the user
            // never selected.
            UpgradeDisposition::PolicyBlocked => {
                (NOT_ALLOWED, SkippedEntry::not_allowed(&installed.source))
            }
            // spec: POL-69 -- the item's recorded source isn't registered at all
            // (it was unmelded, or never melded under that name); say so instead
            // of the misleading "not permitted by the allowlist", and point at
            // `introspect` to diagnose the drift.
            UpgradeDisposition::SourceNotRegistered => (
                "source is not registered (not currently melded); run `mind introspect` to check for drift",
                SkippedEntry::new(&installed.source, "source_not_registered"),
            ),
        };
        // spec: DSC-95
        crate::render::warn(format!(
            "skipping {} from {}: {why}",
            installed.display_key(),
            strip_ansi(&installed.source)
        ));
        if !skipped.contains(&entry) {
            skipped.push(entry);
        }
        false
    }

    /// The upgrade `installed` needs against its catalog entry, if any.
    fn pending_upgrade(
        &self,
        installed: &InstalledItem,
        cat: &CatalogItem,
    ) -> Result<Option<Upgrade>> {
        let paths = self.paths;
        let new_hash = cat.content_hash()?;
        let new_name = cat.effective_name();
        let new_commit = self
            .registry
            .find(&installed.source)
            .and_then(|s| s.commit.clone())
            .unwrap_or_default();
        let renamed = new_name != installed.name;
        // spec: HOME-8 -- an item whose source moved homes is reinstalled in the
        // new one even when its content is unchanged.
        let home_move = item_in_other_home(paths, installed).then(|| {
            (
                paths.home_of_item_store(&installed.store),
                paths.home_of(&installed.source),
            )
        });
        // spec: LOBE-5 -- links not where the source's lobe puts them.
        let relink = links_misplaced(paths, installed, cat)?;
        // spec: CLI-271 -- nothing is left to link to, so reinstall it.
        let restore = paths.store_copy_missing(installed);
        let changed = new_hash != installed.hash
            || renamed
            || home_move.is_some()
            || relink.is_some()
            || restore;
        Ok(changed.then(|| Upgrade {
            cat: cat.clone(),
            old: installed.clone(),
            new_commit,
            new_hash,
            new_name,
            home_move,
            relink,
            restore,
        }))
    }
}
