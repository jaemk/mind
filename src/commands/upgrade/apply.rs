//! Applying a planned upgrade: installs, removals, prunes, and manifest updates.

use super::*;

/// Confirm the plan (with its hooks), run the source hooks, then apply the
/// upgrades, prunes, and additions, and report the result.
pub(super) fn apply_upgrade(
    paths: &Paths,
    opts: &UpgradeOpts<'_>,
    plan: UpgradePlan,
) -> Result<Option<MutationResult>> {
    let out = crate::render::ctx();
    let UpgradeOpts {
        yes,
        item_ref,
        accept,
        ..
    } = *opts;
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
    } = plan;
    let target = item_ref.unwrap_or("all");
    let with_profiles = |mut r: MutationResult| {
        r.profile_additions = tracking.additions.clone();
        r.profile_departures = tracking.departures.clone();
        // spec: LIFE-56
        r.new_items = whole.additions.clone();
        r.ignored_new_items = ignored.clone();
        r.sources = version_rows.clone();
        r.breaking = breaking_moves.clone();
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
        // spec: CLI-211 -- an unscannable source makes "up to date" a lie: the
        // items it would have contributed were never compared. Report the
        // sources that could not be checked instead of the plain up-to-date line.
        if !unscannable.is_empty() {
            if out.json {
                let mut result = MutationResult::new("upgrade", target, "incomplete");
                result.count = Some(unscannable.len());
                return Ok(Some(with_profiles(result)));
            }
            println!(
                "no pending upgrades among the source(s) that could be checked; {} source(s) could not be checked: {}",
                unscannable.len(),
                unscannable.join(", ")
            );
            return Ok(None);
        }
        if out.json {
            return Ok(Some(with_profiles(MutationResult::new(
                "upgrade",
                target,
                "up-to-date",
            ))));
        }
        println!("everything is up to date");
        return Ok(None);
    }

    if !out.json {
        print_upgrade_report(paths, &registry, &pending, &tracking);
        print_whole_additions(&whole);
        print_prunes(&prunes);
        print_left_prunes(&left_prunes);
    }

    validate_upgrade_collisions(&pending, &manifest)?;

    if !yes {
        // spec: LIFE-45 -- B1: `--json` is non-interactive (mirrors DEP-60): a
        // `--json` run without `--yes` refuses instead of silently applying the
        // upgrades. Unlike DEP-60's own gate, this does NOT also require a real
        // TTY: the text-mode prompt below reads stdin directly and already
        // treats EOF/no-input as a safe decline (`read_confirm`), so a
        // non-interactive *text*-mode run (e.g. piped stdin with no reply) was
        // never able to apply an upgrade unprompted -- only `--json` could
        // bypass it, by skipping the confirm call entirely.
        // spec: CLI-233 CLI-234 CLI-235 -- a filter (`sync <filter> --upgrade`,
        // or `upgrade <item>`) can match more sources than the caller
        // pictured; when it matched more than one, `multi_source_note` (built
        // above, and already disclosed once -- stdout in text mode, stderr
        // under `--json` -- before `rerun_source_hooks` ran) names them. The
        // `!yes` `--json` refusal still folds the SAME note into
        // `ConfirmationRequired.action`, so a `--json` caller without `--yes`
        // sees it there too, alongside the earlier stderr disclosure. Text
        // mode does NOT print it again here: CLI-235 already printed it once,
        // above, before the hooks it warns about ran.
        if out.json {
            // spec: CLI-232 CLI-233 CLI-234 CLI-235
            let action = match &multi_source_note {
                Some(note) => {
                    json_confirmation_action(format!("applying pending upgrades ({note})"), true)
                }
                None => json_confirmation_action("applying pending upgrades", true),
            };
            return Err(MindError::ConfirmationRequired { action });
        }
    }
    // spec: HOOK-180 HOOK-184 -- the plan lists the source hooks, then each
    // pending item's hooks: its build and install (or update, HOOK-125) hooks,
    // and for a rename the old item's uninstall hooks (HOOK-82).
    let mut hooks = source_plan;
    for up in &pending {
        let is_update = up.new_name == up.old.name;
        hooks.extend(item_install_plan(
            paths, &registry, &up.cat, is_update, accept,
        ));
        if !is_update {
            hooks.extend(item_uninstall_plan(
                paths,
                &up.old,
                &up.cat.uninstall_hooks(),
                &up.old.commit,
                accept,
            ));
        }
    }
    // spec: PROF-39 HOOK-180 -- a leftover is still offered, so its uninstall
    // hooks run and are planned with the rest.
    let left_hooks: Vec<Vec<&crate::discovery::mindfile::ResolvedHook>> = left_prunes
        .iter()
        .map(|item| {
            item_catalog_match(&catalog, item)
                .map(|c| c.uninstall_hooks())
                .unwrap_or_default()
        })
        .collect();
    // The hooks are read from the source's current catalog, so the plan names
    // its current commit, as the run below and `forget` do.
    for (item, item_hooks) in left_prunes.iter().zip(&left_hooks) {
        let commit = registry
            .find(&item.source)
            .and_then(|s| s.commit.clone())
            .unwrap_or_default();
        hooks.extend(item_uninstall_plan(
            paths, item, item_hooks, &commit, accept,
        ));
    }
    // spec: HOOK-198 -- last, the items hooks, in the order the settle offers
    // them: every one of a source this pass changes, and the pending ones of
    // any other source in scope.
    let touched: HashSet<&str> = pending
        .iter()
        .map(|up| up.cat.source.as_str())
        .chain(prunes.iter().map(|it| it.source.as_str()))
        .chain(left_prunes.iter().map(|it| it.source.as_str()))
        .collect();
    let scoped = sources_in_scope(&registry, hook_scope.as_ref());
    for source in &registry.sources {
        let when = if touched.contains(source.name.as_str()) {
            crate::hook::items::PlanWhen::Touched
        } else if scoped.contains(&source.name) {
            crate::hook::items::PlanWhen::Pending
        } else {
            continue;
        };
        hooks.extend(crate::hook::items::planned(
            paths,
            &registry,
            [source.name.as_str()],
            when,
            accept,
        ));
    }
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

    let mut manifest = manifest;
    let mut applied: Vec<String> = Vec::new();
    // The manifest keys (`kind:name`) of what this pass installed, as `learn`
    // collects them: `applied` holds DISPLAY keys, which do not index the
    // manifest. A rename (a prefix change) records the NEW key, since the old
    // entry is gone by the time the warnings run.
    let mut applied_keys: Vec<String> = Vec::new();
    let mut renamed = false;
    for up in &pending {
        let siblings = siblings_of(&catalog, &up.cat.source);
        // Build the new version first; the old copy is preserved until this
        // succeeds (transactional install). An upgrade never force-overwrites a
        // foreign target; that is for an explicit `learn --force`.
        //
        // spec: LIFE-48 -- H3: a failure partway through this batch must not
        // lose the manifest state for items already upgraded on disk (mirrors
        // `learn`/`forget`, which deliberately save on their failure path).
        // Each fallible step below therefore saves whatever has been applied
        // so far before propagating, instead of letting `?` unwind straight
        // out of the loop with an unsaved manifest.
        // spec: LNK-18 -- reconcile a link instance's unsatisfiable references
        // here too, so an upstream edit that adds a `requires` entry does not
        // turn every later `upgrade` of that link into a hard failure.
        let (cat, dropped_requires) = match link_reconciled(paths, &registry, &up.cat) {
            Ok(c) => c,
            Err(e) => {
                save_and_warn_workflows(paths, &manifest, &applied_keys);
                return Err(e);
            }
        };
        // spec: HOOK-125 -- an in-place upgrade re-installs over the existing
        // install, so the item's update hooks (if any) replace its install
        // hooks. A rename (a prefix change) is not: the old item is removed
        // with its uninstall hooks and the new name is a first install.
        let is_update = up.new_name == up.old.name;
        let mut installed = match install_item(
            paths,
            &cat,
            InstallOpts {
                commit: &up.new_commit,
                siblings: &siblings,
                force: false,
                accept,
                is_update,
            },
        ) {
            Ok(mut i) => {
                // spec: LNK-19 -- carry the LNK-18 drop record across the
                // upgrade too, so it reflects the version now on disk (an
                // upstream edit may have added or removed such an entry).
                i.dropped_requires = dropped_requires;
                i.version = release_version(&registry, &i);
                // spec: PROF-20 -- the install path builds a fresh entry, so
                // the old one's install reasons are carried over by hand.
                crate::profile::carry_reasons(&mut i, &up.old);
                i
            }
            Err(e) => {
                // spec: LIFE-48 -- persist what earlier items applied, but do not
                // let a save failure mask the root cause `e`.
                save_and_warn_workflows(paths, &manifest, &applied_keys);
                return Err(e);
            }
        };
        if up.new_name != up.old.name {
            // Rename: drop the old item (by its file registry) and re-key. The OLD
            // item is removed, so its uninstall hook fires (HOOK-82); the new
            // item's install hook already ran in install_item above.
            //
            // spec: LIFE-47 -- B3: strip any link the new install already owns
            // before removing the old ones. Agents link under the bare harness
            // name (NS-40) regardless of the item's effective name, so a
            // prefix-only rename can produce `old.links == installed.links`;
            // removing them unfiltered would delete the link the new install
            // just created, leaving the manifest claiming a link that no
            // longer exists (mirrors the in-place branch below).
            let mut old_for_uninstall = up.old.clone();
            old_for_uninstall
                .links
                .retain(|l| !installed.links.contains(l));
            if let Err(e) = uninstall_item(
                paths,
                &old_for_uninstall,
                &up.cat.uninstall_hooks(),
                &up.old.commit,
                accept,
            ) {
                // The new copy is already live on disk (install_item succeeded
                // above); record it before propagating. Recording it keeps the
                // manifest matching disk and makes it visible to `hooks run`
                // (HOOK-110); a later `upgrade` retry still re-runs install_item
                // (install hooks included), which is why the record is safe to
                // leave. The old key is left in place (it was never removed), so
                // both entries are recorded until this is resolved.
                applied_keys.push(installed.key().into());
                manifest.insert(installed);
                // spec: LIFE-48 -- a save failure here must not mask `e`.
                save_and_warn_workflows(paths, &manifest, &applied_keys);
                return Err(e);
            }
            manifest.items.remove(up.old.key().as_str());
            renamed = true;
            if !out.json {
                println!(
                    "{} upgraded {} -> {}",
                    out.ok(),
                    up.old.display_key(),
                    out.green(&installed.display_key())
                );
            }
        } else {
            // In-place upgrade (same effective name, so not a rename). The link
            // set can still change when an agent's harness name (its frontmatter
            // `name`, NS-40) changed: the new copy links under the new bare name,
            // so remove any old link the new install no longer owns, leaving no
            // orphaned symlink behind.
            let mut kept: Vec<String> = Vec::new();
            for old_link in &up.old.links {
                if installed.links.contains(old_link) {
                    continue;
                }
                let old_path = std::path::Path::new(old_link);
                // spec: LIFE-59 LIFE-44 -- journaled, so a rollback restores
                // the link along with the old store copy, and confined like
                // uninstall's removals.
                match install::remove_recorded_link(paths, &up.old, old_path) {
                    Ok(()) => continue,
                    // spec: LOBE-6 -- a stale link in a lobe that cannot be
                    // written stays recorded, so a run that can write there
                    // removes it.
                    Err(e) if e.is_unwritable() => {
                        install::note_unwritable_lobe_once(old_path.parent().unwrap_or(old_path));
                        kept.push(old_link.clone());
                        continue;
                    }
                    Err(e) => {
                        applied_keys.push(installed.key().into());
                        manifest.insert(installed);
                        // spec: LIFE-48 -- a save failure here must not mask `e`.
                        save_and_warn_workflows(paths, &manifest, &applied_keys);
                        return Err(e);
                    }
                }
            }
            installed.links.extend(kept);
            // spec: HOME-8 -- an item kept by `unmeld --keep-items` and
            // re-melded into another home moves there on its next upgrade.
            if let Err(e) = install::remove_moved_store(paths, &up.old, &installed) {
                applied_keys.push(installed.key().into());
                manifest.insert(installed);
                save_and_warn_workflows(paths, &manifest, &applied_keys);
                return Err(e);
            }
            if !out.json {
                println!(
                    "{} upgraded {}",
                    out.ok(),
                    out.green(&installed.display_key())
                );
            }
        }
        // spec: DSC-95
        applied.push(installed.display_key());
        applied_keys.push(installed.key().into());
        manifest.insert(installed);
    }
    // spec: LIFE-57 -- after the upgrades, under the same answer. An item's
    // uninstall hooks are read from its source's catalog, which no longer
    // lists it, so none run, as with `forget` of a dropped item.
    let mut pruned: Vec<String> = Vec::new();
    for item in &prunes {
        let commit = registry
            .find(&item.source)
            .and_then(|s| s.commit.clone())
            .unwrap_or_default();
        if let Err(e) = uninstall_item(paths, item, &[], &commit, accept) {
            save_and_warn_workflows(paths, &manifest, &applied_keys);
            return Err(e);
        }
        manifest.items.remove(item.key().as_str());
        let key = item.display_key();
        if !out.json {
            println!("{} pruned {key}", out.ok());
        }
        pruned.push(key);
    }
    // spec: PROF-39 -- the profile leftovers, under the same answer; each is
    // still offered, so its uninstall hooks run.
    for (item, item_hooks) in left_prunes.iter().zip(&left_hooks) {
        let commit = registry
            .find(&item.source)
            .and_then(|s| s.commit.clone())
            .unwrap_or_default();
        if let Err(e) = uninstall_item(paths, item, item_hooks, &commit, accept) {
            save_and_warn_workflows(paths, &manifest, &applied_keys);
            return Err(e);
        }
        manifest.items.remove(item.key().as_str());
        let key = item.display_key();
        if !out.json {
            println!("{} pruned {key}", out.ok());
        }
        pruned.push(key);
    }
    manifest.save(paths)?;
    // spec: WF-24 WF-29 WF-30 WF-31 -- the same post-install warnings `learn`
    // emits, on the same terms: after the manifest is written, so they read the
    // store copies and compare against the whole installed set. Advisory only:
    // an upgrade is never failed or altered by one.
    warn_workflows(paths, &manifest, &applied_keys);
    // spec: PROF-21 -- the profile additions install under the same gate,
    // through the learn path (so the dependency closure applies), and are
    // tagged and snapshotted as they land.
    for (source_name, plan) in &tracking.plans {
        let flow = InstallFlow {
            yes: true,
            clobber: Clobber::Prompt,
            accept,
        };
        let keys = apply_profile_plan(paths, source_name, plan, flow, out.json)?;
        applied.extend(keys.iter().map(|k| strip_ansi(k)));
    }
    // spec: LIFE-54 -- the same for items new to a source installed whole.
    if !whole.targets.is_empty() {
        let flow = InstallFlow {
            yes: true,
            clobber: Clobber::Prompt,
            accept,
        };
        let keys = apply_whole_additions(paths, &whole, flow, out.json)?;
        applied.extend(keys.iter().map(|k| strip_ansi(k)));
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
