//! Applying a planned upgrade: installs, removals, prunes, and manifest updates.

use super::*;
use crate::discovery::mindfile::ResolvedHook;
use crate::hook::consent::PlannedHook;
use crate::manifest::InstalledItem;

/// Confirm the plan (with its hooks), run the source hooks, then apply the
/// upgrades, prunes, and additions, and report the result.
pub(super) fn apply_upgrade(
    paths: &Paths,
    opts: &UpgradeOpts<'_>,
    plan: UpgradePlan,
) -> Result<Option<MutationResult>> {
    let out = crate::render::ctx();
    let UpgradeOpts { yes, accept, .. } = *opts;
    let UpgradePlan {
        policy,
        mut registry,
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
        home_moves: _,
        skipped,
    } = plan;
    let target = opts.target();
    let with_profiles = |mut r: MutationResult| {
        r.profile_additions = tracking.additions.clone();
        r.profile_departures = tracking.departures.clone();
        // spec: LIFE-56
        r.new_items = whole.additions.clone();
        r.ignored_new_items = ignored.clone();
        r.sources = version_rows.clone();
        r.breaking = breaking_moves.clone();
        r.skipped = skipped;
        r
    };

    if pending.is_empty()
        && prunes.is_empty()
        && left_prunes.is_empty()
        && !tracking.has_additions()
        && whole.targets.is_empty()
    {
        // spec: HOOK-182 -- no item to upgrade, but a source hook may still be
        // pending: a hooks-only plan, then the pass.
        // spec: HOOK-198 -- an items hook left pending earlier is caught up.
        let mut source_plan = source_plan;
        source_plan.extend(crate::hook::items::planned(
            paths,
            &registry,
            sources_in_scope(&registry, hook_scope.as_ref()),
            crate::hook::items::PlanWhen::Pending,
            accept,
        ));
        ask_plan(paths, None, source_plan)?;
        rerun_source_hooks(
            paths,
            &mut registry,
            accept,
            hook_scope.as_ref(),
            policy.as_ref(),
        )?;
        // spec: PROF-43
        let unchecked = [unscannable, tracking.unexpanded.clone()].concat();
        return Ok(report_nothing_pending(target, &unchecked).map(with_profiles));
    }

    if !out.json {
        print_upgrade_report(paths, &registry, &pending, &tracking);
        print_whole_additions(&whole);
        print_prunes(&prunes);
        print_left_prunes(&left_prunes);
    }

    validate_upgrade_collisions(&pending, &manifest)?;
    // spec: LIFE-67
    let batch = pending.iter().map(|up| &up.cat);
    refuse_link_conflicts(paths, &manifest, &catalog, batch, true)?;
    // spec: LIFE-68
    crate::install::refuse_item_symlinks(pending.iter().map(|up| &up.cat))?;

    if !yes && out.json {
        return Err(confirmation_required(multi_source_note.as_deref()));
    }
    // spec: PROF-39 HOOK-180 -- a leftover is still offered, so its uninstall
    // hooks run and are planned with the rest.
    let left = with_uninstall_hooks(&left_prunes, &catalog);
    let mut hooks = source_plan;
    let gates = crate::hook::Gates::load(paths, &registry)?;
    hooks.extend(item_hooks_plan(paths, &gates, &pending, &left, accept));
    hooks.extend(items_hooks_plan(
        paths,
        &registry,
        pending
            .iter()
            .map(|up| up.cat.source.as_str())
            .chain(prunes.iter().chain(&left_prunes).map(|i| i.source.as_str())),
        hook_scope.as_ref(),
        accept,
    ));
    // spec: CLI-60 CLI-259 HOOK-182 -- without `--yes` the upgrades are
    // confirmed with the hooks (off a TTY that refuses); `--yes` answers the
    // items, leaving a hooks-only plan.
    let items = (!yes).then(|| PlanItems {
        question: "apply these upgrades?",
        always: true,
        default_yes: true,
        removal: false,
        listing: Vec::new(),
    });
    match ask_plan(paths, items, hooks)? {
        PlanOutcome::Proceed => {}
        PlanOutcome::Cancel | PlanOutcome::Abort => {
            println!("aborted; nothing changed");
            return Ok(None);
        }
    }
    // spec: HOOK-183 -- the source hooks run after the answer, before items.
    rerun_source_hooks(
        paths,
        &mut registry,
        accept,
        hook_scope.as_ref(),
        policy.as_ref(),
    )?;

    let mut pass = Pass {
        paths,
        registry: &registry,
        accept,
        manifest,
        applied: Vec::new(),
        applied_keys: Vec::new(),
        pruned: Vec::new(),
        renamed: false,
    };
    for up in &pending {
        pass.upgrade(up, &catalog)?;
    }
    // spec: LIFE-57 -- after the upgrades, under the same answer. An item's
    // uninstall hooks are read from its source's catalog, which no longer
    // lists it, so none run, as with `forget` of a dropped item.
    for item in &prunes {
        pass.prune(item, &[])?;
    }
    // spec: PROF-39 -- the profile leftovers, under the same answer; each is
    // still offered, so its uninstall hooks run.
    for (item, item_hooks) in &left {
        pass.prune(item, item_hooks)?;
    }
    let Pass {
        manifest,
        mut applied,
        applied_keys,
        pruned,
        renamed,
        ..
    } = pass;
    manifest.save(paths)?;
    // spec: WF-24 WF-29 WF-30 WF-31 -- the same post-install warnings `learn`
    // emits, on the same terms: after the manifest is written, so they read the
    // store copies and compare against the whole installed set. Advisory only:
    // an upgrade is never failed or altered by one.
    warn_workflows(paths, &manifest, &applied_keys);
    applied.extend(install_additions(paths, &tracking, &whole, accept)?);
    // spec: DEP-65 -- after the additions, which can be what an upgraded item
    // now depends on.
    let installed = Manifest::load(paths)?;
    for m in missing_dependencies(&catalog, &installed, |m| {
        applied_keys.iter().any(|k| k == m.key().as_str())
    }) {
        eprintln!("warning: {m}");
    }
    if out.json {
        // spec: LIFE-58
        let outcome = if renamed {
            "renamed"
        } else if applied.is_empty() && !pruned.is_empty() {
            "pruned"
        } else {
            "upgraded"
        };
        let mut result = MutationResult::new("upgrade", target, outcome);
        result.installed = applied;
        result.removed = pruned;
        return Ok(Some(with_profiles(result)));
    }
    Ok(None)
}

/// Report a pass with no item to change: the `--json` result to emit, or `None`
/// once the text line is printed.
fn report_nothing_pending(target: &str, unchecked: &[String]) -> Option<MutationResult> {
    let out = crate::render::ctx();
    // spec: CLI-211 -- an unscannable source makes "up to date" a lie: the
    // items it would have contributed were never compared. Report the sources
    // that could not be checked instead of the plain up-to-date line.
    if !unchecked.is_empty() {
        if out.json {
            let mut result = MutationResult::new("upgrade", target, "incomplete");
            result.count = Some(unchecked.len());
            return Some(result);
        }
        println!(
            "no pending upgrades among the source(s) that could be checked; {} source(s) could not be checked: {}",
            unchecked.len(),
            strip_ansi(&unchecked.join(", "))
        );
        return None;
    }
    if out.json {
        return Some(MutationResult::new("upgrade", target, "up-to-date"));
    }
    println!("everything is up to date");
    None
}

/// The refusal for a `--json` run without `--yes`.
// spec: LIFE-45 -- B1: `--json` is non-interactive (mirrors DEP-60): a `--json`
// run without `--yes` refuses instead of silently applying the upgrades. Unlike
// DEP-60's own gate, this does NOT also require a real TTY: the text-mode prompt
// reads stdin directly and already treats EOF/no-input as a safe decline
// (`read_confirm`), so a non-interactive *text*-mode run (e.g. piped stdin with
// no reply) was never able to apply an upgrade unprompted -- only `--json` could
// bypass it, by skipping the confirm call entirely.
// spec: CLI-232 CLI-233 CLI-234 CLI-235 -- a filter (`sync <filter> --upgrade`,
// or `upgrade <item>`) can match more sources than the caller pictured; when it
// matched more than one, `multi_source_note` (built by the plan, and already
// disclosed once -- stdout in text mode, stderr under `--json` -- before
// `rerun_source_hooks` ran) names them. This refusal folds the SAME note into
// `ConfirmationRequired.action`, so a `--json` caller sees it there too. Text
// mode does NOT print it again: CLI-235 already printed it once, before the
// hooks it warns about ran.
fn confirmation_required(multi_source_note: Option<&str>) -> MindError {
    let action = match multi_source_note {
        Some(note) => format!("applying pending upgrades ({note})"),
        None => "applying pending upgrades".to_string(),
    };
    MindError::ConfirmationRequired { action }
}

/// The commit `source`'s clone is recorded at, empty when it has none.
fn source_commit(registry: &Registry, source: &str) -> String {
    registry
        .find(source)
        .and_then(|s| s.commit.clone())
        .unwrap_or_default()
}

/// Each of `left` with the uninstall hooks its source declares for it now.
pub(super) fn with_uninstall_hooks<'a>(
    left: &'a [InstalledItem],
    catalog: &'a [CatalogItem],
) -> Vec<(&'a InstalledItem, Vec<&'a ResolvedHook>)> {
    left.iter()
        .map(|item| {
            let hooks = item
                .in_catalog(catalog)
                .map(|c| c.uninstall_hooks())
                .unwrap_or_default();
            (item, hooks)
        })
        .collect()
}

/// The item hooks the plan lists: each pending item's build and install (or
/// update, HOOK-125) hooks, for a rename the old item's uninstall hooks
/// (HOOK-82), and the uninstall hooks of each profile leftover.
// spec: HOOK-180 HOOK-184
pub(super) fn item_hooks_plan(
    paths: &Paths,
    gates: &crate::hook::Gates<'_>,
    pending: &[Upgrade],
    left: &[(&InstalledItem, Vec<&ResolvedHook>)],
    accept: crate::hook::Accept,
) -> Vec<PlannedHook> {
    let mut hooks = Vec::new();
    for up in pending {
        let is_update = up.new_name == up.old.name;
        hooks.extend(item_install_plan(paths, gates, &up.cat, is_update, accept));
        if !is_update {
            hooks.extend(item_uninstall_plan(
                paths,
                gates,
                &up.old,
                &up.cat.uninstall_hooks(),
                &up.old.commit,
                accept,
            ));
        }
    }
    // The hooks are read from the source's current catalog, so the plan names
    // its current commit, as the run and `forget` do.
    for (item, item_hooks) in left {
        let commit = source_commit(gates.registry, &item.source);
        hooks.extend(item_uninstall_plan(
            paths, gates, item, item_hooks, &commit, accept,
        ));
    }
    hooks
}

/// The items hooks the plan lists last, in the order the settle offers them:
/// every one of a source in `changed`, and the pending ones of any other source
/// in scope.
// spec: HOOK-198
pub(super) fn items_hooks_plan<'a>(
    paths: &Paths,
    registry: &Registry,
    changed: impl Iterator<Item = &'a str>,
    hook_scope: Option<&HashSet<String>>,
    accept: crate::hook::Accept,
) -> Vec<PlannedHook> {
    let changed: HashSet<&str> = changed.collect();
    let scoped = sources_in_scope(registry, hook_scope);
    let mut hooks = Vec::new();
    for source in &registry.sources {
        let when = if changed.contains(source.name.as_str()) {
            crate::hook::items::PlanWhen::Touched
        } else if scoped.contains(&source.name) {
            crate::hook::items::PlanWhen::Pending
        } else {
            continue;
        };
        hooks.extend(crate::hook::items::planned(
            paths,
            registry,
            [source.name.as_str()],
            when,
            accept,
        ));
    }
    hooks
}

/// The item changes of a confirmed pass: the manifest being rewritten, and what
/// has been installed and removed so far.
// spec: LIFE-48 -- H3: a failure partway through the batch must not lose the
// manifest state for items already changed on disk (mirrors `learn`/`forget`,
// which deliberately save on their failure path). Each fallible step therefore
// saves whatever has been applied so far before propagating, and a save failure
// never masks the root cause.
struct Pass<'a> {
    paths: &'a Paths,
    registry: &'a Registry,
    accept: crate::hook::Accept,
    manifest: Manifest,
    /// DISPLAY keys of what this pass installed, which do not index the
    /// manifest.
    applied: Vec<String>,
    /// The manifest keys (`kind:name`) of the same, as `learn` collects them. A
    /// rename (a prefix change) records the NEW key, since the old entry is
    /// gone by the time the warnings run.
    applied_keys: Vec<String>,
    pruned: Vec<String>,
    renamed: bool,
}

impl Pass<'_> {
    /// Save what has been applied if `step` failed.
    fn saving_on_error<T>(&self, step: Result<T>) -> Result<T> {
        if step.is_err() {
            save_and_warn_workflows(self.paths, &self.manifest, &self.applied_keys);
        }
        step
    }

    fn record(&mut self, installed: InstalledItem) {
        self.applied_keys.push(installed.key().into());
        self.manifest.insert(installed);
    }

    /// Install the new version of one item, then clear away the old one.
    fn upgrade(&mut self, up: &Upgrade, catalog: &[CatalogItem]) -> Result<()> {
        let out = crate::render::ctx();
        // Build the new version first; the old copy is preserved until this
        // succeeds (transactional install).
        let built = self.build(up, catalog);
        let mut installed = self.saving_on_error(built)?;
        let rename = up.new_name != up.old.name;
        let cleared = if rename {
            self.retire_old_name(up, &installed)
        } else {
            self.replace_in_place(up, &mut installed)
        };
        if let Err(e) = cleared {
            // The new copy is already live on disk; recording it keeps the
            // manifest matching disk and makes it visible to `hooks run`
            // (HOOK-110). A later `upgrade` retry still re-runs the install
            // (hooks included), which is why the record is safe to leave. On a
            // rename the old key was never removed, so both are recorded until
            // this is resolved.
            self.record(installed);
            return self.saving_on_error(Err(e));
        }
        if !out.json {
            if rename {
                println!(
                    "{} upgraded {} -> {}",
                    out.ok(),
                    up.old.display_key(),
                    out.green(&installed.display_key())
                );
            } else {
                println!(
                    "{} upgraded {}",
                    out.ok(),
                    out.green(&installed.display_key())
                );
            }
        }
        // spec: DSC-95
        self.applied.push(installed.display_key());
        self.record(installed);
        Ok(())
    }

    /// Install the new version. An upgrade never force-overwrites a foreign
    /// target; that is for an explicit `learn --force`.
    fn build(&self, up: &Upgrade, catalog: &[CatalogItem]) -> Result<InstalledItem> {
        let siblings = siblings_of(catalog, &up.cat.source);
        // spec: LNK-18 -- reconcile a link instance's unsatisfiable references
        // here too, so an upstream edit that adds a `requires` entry does not
        // turn every later `upgrade` of that link into a hard failure.
        let (cat, dropped_requires) = link_reconciled(self.paths, self.registry, &up.cat)?;
        // spec: HOOK-125 -- an in-place upgrade re-installs over the existing
        // install, so the item's update hooks (if any) replace its install
        // hooks. A rename (a prefix change) is not: the old item is removed
        // with its uninstall hooks and the new name is a first install.
        let is_update = up.new_name == up.old.name;
        let mut installed = install_item(
            self.paths,
            &cat,
            InstallOpts {
                commit: &up.new_commit,
                siblings: &siblings,
                force: false,
                accept: self.accept,
                is_update,
            },
        )
        .map_err(MindError::without_force)?;
        // spec: LNK-19 -- carry the LNK-18 drop record across the upgrade too,
        // so it reflects the version now on disk (an upstream edit may have
        // added or removed such an entry).
        installed.dropped_requires = dropped_requires;
        installed.version = release_version(self.registry, &installed);
        // spec: PROF-20 -- the install path builds a fresh entry, so the old
        // one's install reasons are carried over by hand.
        crate::profile::carry_reasons(&mut installed, &up.old);
        Ok(installed)
    }

    /// A rename: drop the old item (by its file registry) and its manifest key.
    /// The OLD item is removed, so its uninstall hook fires (HOOK-82); the new
    /// item's install hook already ran.
    fn retire_old_name(&mut self, up: &Upgrade, installed: &InstalledItem) -> Result<()> {
        // spec: LIFE-47 -- B3: strip any link the new install already owns
        // before removing the old ones. Agents link under the bare harness name
        // (NS-40) regardless of the item's effective name, so a prefix-only
        // rename can produce `old.links == installed.links`; removing them
        // unfiltered would delete the link the new install just created,
        // leaving the manifest claiming a link that no longer exists (mirrors
        // the in-place case).
        let mut old = up.old.clone();
        old.links
            .retain(|l| !install::names_one_of(std::path::Path::new(l), &installed.links));
        let managed = install::ManagedLobes::of(self.paths, &up.old)?;
        let dropped: Vec<std::path::PathBuf> = old
            .links
            .iter()
            .map(std::path::PathBuf::from)
            .filter(|l| std::fs::symlink_metadata(l).is_ok() && !managed.holds(l))
            .collect();
        uninstall_item(
            self.paths,
            &old,
            &up.cat.uninstall_hooks(),
            &up.old.commit,
            self.accept,
        )?;
        for link in &dropped {
            note_dropped_link(&up.old, link);
        }
        self.manifest.items.remove(up.old.key().as_str());
        self.renamed = true;
        Ok(())
    }

    /// An in-place upgrade (same effective name). The link set can still change
    /// when an agent's harness name (its frontmatter `name`, NS-40) changed:
    /// the new copy links under the new bare name, so remove any old link the
    /// new install no longer owns, leaving no orphaned symlink behind.
    fn replace_in_place(&self, up: &Upgrade, installed: &mut InstalledItem) -> Result<()> {
        let mut kept: Vec<String> = Vec::new();
        let managed = install::ManagedLobes::of(self.paths, &up.old)?;
        for old_link in &up.old.links {
            let old_path = std::path::Path::new(old_link);
            if install::names_one_of(old_path, &installed.links) {
                continue;
            }
            // spec: HARN-28
            if install::keeps_old_link(self.paths, &managed, old_path, installed) {
                kept.push(old_link.clone());
                continue;
            }
            let was_there = std::fs::symlink_metadata(old_path).is_ok();
            // spec: LIFE-59 LIFE-44 -- journaled, so a rollback restores the
            // link along with the old store copy, and confined like
            // uninstall's removals.
            match install::remove_recorded_link(self.paths, &up.old, old_path) {
                Ok(()) => {
                    if was_there && !managed.holds(old_path) {
                        note_dropped_link(&up.old, old_path);
                    }
                }
                // spec: LOBE-6 -- a stale link in a lobe that cannot be written
                // stays recorded, so a run that can write there removes it.
                Err(e) if e.is_unwritable() => {
                    install::note_recorded_link_left_once(old_path.parent().unwrap_or(old_path));
                    kept.push(old_link.clone());
                }
                Err(e) => return Err(e),
            }
        }
        installed.links.extend(kept);
        // spec: HOME-8 -- an item kept by `unmeld --keep-items` and re-melded
        // into another home moves there on its next upgrade.
        install::remove_moved_store(self.paths, &up.old, installed)
    }

    /// Uninstall an item its source no longer offers or no profile wants.
    fn prune(&mut self, item: &InstalledItem, hooks: &[&ResolvedHook]) -> Result<()> {
        let out = crate::render::ctx();
        let commit = source_commit(self.registry, &item.source);
        let removed = uninstall_item(self.paths, item, hooks, &commit, self.accept);
        self.saving_on_error(removed)?;
        self.manifest.items.remove(item.key().as_str());
        let key = item.display_key();
        if !out.json {
            println!("{} pruned {key}", out.ok());
        }
        self.pruned.push(key);
        Ok(())
    }
}

/// Say that upgrading `old` removed `link` from a directory that is no longer
/// a lobe, where the new version is not linked. Silent when the link is still
/// there (its removal was refused, with its own warning, or skipped).
// spec: HARN-28
fn note_dropped_link(old: &InstalledItem, link: &std::path::Path) {
    if std::fs::symlink_metadata(link).is_ok() {
        return;
    }
    crate::render::note(format!(
        "note: upgrading {} removed its link in '{}', which is not a configured lobe",
        old.display_key(),
        crate::sanitize::display_path(link.parent().unwrap_or(link))
    ));
}

/// Install what the pass adds rather than upgrades: new profile items and items
/// new to a source installed whole. Returns their keys.
fn install_additions(
    paths: &Paths,
    tracking: &ProfileTracking,
    whole: &WholeTracking,
    accept: crate::hook::Accept,
) -> Result<Vec<String>> {
    let json = crate::render::ctx().json;
    let flow = || InstallFlow {
        yes: true,
        clobber: Clobber::Prompt,
        accept,
    };
    let mut added: Vec<String> = Vec::new();
    // spec: PROF-21 -- the profile additions install under the same gate,
    // through the learn path (so the dependency closure applies), and are
    // tagged and snapshotted as they land.
    for (source_name, plan) in &tracking.plans {
        let keys = apply_profile_plan(paths, source_name, plan, flow(), json)?;
        added.extend(keys.iter().map(|k| strip_ansi(k)));
    }
    // spec: LIFE-54 -- the same for items new to a source installed whole.
    if !whole.targets.is_empty() {
        let keys = apply_whole_additions(paths, whole, flow(), json)?;
        added.extend(keys.iter().map(|k| strip_ansi(k)));
    }
    Ok(added)
}
