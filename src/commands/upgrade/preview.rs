//! The upgrade preview shown before applying.

use super::*;

/// Report what [`plan_upgrade`] found, with the hooks and dependencies the
/// pass would run and install (CLI-263). Changes nothing.
pub(super) fn preview_upgrade(
    paths: &Paths,
    opts: &UpgradeOpts<'_>,
    plan: UpgradePlan,
) -> Result<()> {
    let out = crate::render::ctx();
    let accept = opts.accept;
    let UpgradePlan {
        registry,
        manifest,
        catalog,
        unscannable,
        hook_scope,
        source_plan,
        tracking,
        whole,
        ignored,
        pending,
        prunes,
        left_prunes,
        breaking_moves,
        home_moves,
        skipped,
        ..
    } = plan;
    // spec: PROF-43
    let unscannable = [unscannable, tracking.unexpanded.clone()].concat();
    validate_upgrade_collisions(&pending, &manifest)?;
    // spec: LIFE-67
    refuse_link_conflicts(paths, &manifest, pending.iter().map(|up| &up.cat), true)?;
    // spec: LIFE-68
    crate::install::refuse_item_symlinks(pending.iter().map(|up| &up.cat))?;
    let gates = crate::hook::Gates::load(paths, &registry)?;
    let mut hooks = source_plan.clone();
    for up in &pending {
        let is_update = up.new_name == up.old.name;
        hooks.extend(item_install_plan(paths, &gates, &up.cat, is_update, accept));
        if !is_update {
            hooks.extend(item_uninstall_plan(
                paths,
                &gates,
                &up.old,
                &up.cat.uninstall_hooks(),
                &up.old.commit,
                accept,
            ));
        }
    }
    for item in &left_prunes {
        let item_hooks = item_catalog_match(&catalog, item)
            .map(|c| c.uninstall_hooks())
            .unwrap_or_default();
        let commit = registry
            .find(&item.source)
            .and_then(|s| s.commit.clone())
            .unwrap_or_default();
        hooks.extend(item_uninstall_plan(
            paths,
            &gates,
            item,
            &item_hooks,
            &commit,
            accept,
        ));
    }
    // spec: CLI-263 -- the additions install through the learn path, so
    // their dependency closures and install hooks are predicted from it.
    let mut closure: Vec<CatalogItem> = Vec::new();
    {
        let mut seen: HashSet<(String, String)> = HashSet::new();
        let mut take = |it: CatalogItem| {
            if seen.insert((it.source.clone(), it.key().as_str().to_string())) {
                closure.push(it);
            }
        };
        let targets: Vec<&LearnTarget> = whole.targets.iter().flat_map(|(_, t)| t.iter()).collect();
        for plan in learn_plans(paths, &targets)? {
            plan.items.into_iter().for_each(&mut take);
        }
        for (source_name, plan) in &tracking.plans {
            for key in &plan.pending {
                if let Some(it) = catalog
                    .iter()
                    .find(|c| c.source == *source_name && c.key().as_str() == key)
                {
                    take(it.clone());
                }
            }
        }
    }
    let named: HashSet<(&str, &str)> = whole
        .additions
        .iter()
        .map(|a| (a.source.as_str(), a.key.as_str()))
        .chain(
            tracking
                .additions
                .iter()
                .map(|a| (a.source.as_str(), a.key.as_str())),
        )
        .collect();
    let dependencies: Vec<String> = closure
        .iter()
        .filter(|it| !named.contains(&(it.source.as_str(), it.key().as_str())))
        .map(CatalogItem::display_key)
        .collect();
    for it in &closure {
        hooks.extend(item_install_plan(paths, &gates, it, false, accept));
    }
    let touched: HashSet<&str> = pending
        .iter()
        .map(|u| u.cat.source.as_str())
        .chain(prunes.iter().chain(&left_prunes).map(|i| i.source.as_str()))
        .chain(closure.iter().map(|it| it.source.as_str()))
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
    if out.json {
        let items: Vec<_> = pending.iter().map(|u| serde_json::json!({
            "key": u.old.display_key(), "source": strip_ansi(&u.old.source),
            "new_name": strip_ansi(&u.new_name), "links": u.old.links.iter().map(|s| strip_ansi(s)).collect::<Vec<_>>()
        })).collect();
        let hook_rows: Vec<_> = hooks.iter().map(|h| h.preview_row()).collect();
        print_json(
            &serde_json::json!({"schema": 1, "action": "upgrade", "target": opts.target(),
            "outcome": "dry-run", "basis": "current checkouts", "upgrades": items,
            "prunes": prunes.iter().chain(&left_prunes).map(|i| i.display_key()).collect::<Vec<_>>(),
            "profile_additions": tracking.additions, "profile_departures": tracking.departures,
            "new_items": whole.additions, "ignored_new_items": ignored, "unscannable": unscannable.iter().map(|s| strip_ansi(s)).collect::<Vec<_>>(),
            "dependencies": dependencies, "breaking": breaking_moves, "home_moves": home_moves,
            "hooks": hook_rows, "skipped": skipped,
            "limitations": "No fetch, content diff or build output is predicted."}),
        )?;
    } else {
        println!("Preview based on current checkouts; no fetch or hooks run.");
        print_upgrade_report(paths, &registry, &pending, &tracking);
        print_whole_additions(&whole);
        print_prunes(&prunes);
        print_left_prunes(&left_prunes);
        if !dependencies.is_empty() {
            println!(
                "Dependencies the additions would also install: {}",
                dependencies.join(", ")
            );
        }
        if !hooks.is_empty() {
            print!("{}", crate::hook::consent::render(&hooks));
        }
        if !unscannable.is_empty() {
            println!(
                "Could not check: {}",
                unscannable
                    .iter()
                    .map(|s| strip_ansi(s))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        if pending.is_empty()
            && prunes.is_empty()
            && left_prunes.is_empty()
            && !tracking.has_additions()
            && whole.targets.is_empty()
            && home_moves.is_empty()
            && hooks.is_empty()
            && unscannable.is_empty()
        {
            println!("everything is up to date");
        }
        println!("Not predicted: content diffs or build output.");
    }
    Ok(())
}
