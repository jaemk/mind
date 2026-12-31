//! Planning, applying, and previewing a profile install.

use super::*;

/// Resolve a profile install for `req` (PROF-5, PROF-6, PROF-15): the enabled
/// set, the expansion's members plus the `--learn` matches, which of them are
/// already installed, and each fresh member's dependency closure.
pub(in crate::commands) fn plan_profile_install(
    paths: &Paths,
    req: &ProfileInstall<'_>,
) -> Result<ProfilePlan> {
    let registry = Registry::load(paths)?;
    let Some(source) = registry.find(req.source_name) else {
        return Err(MindError::SourceNotFound {
            name: req.source_name.to_string(),
            near: Vec::new(),
        });
    };
    let table = source_profile_table(paths, source)?;
    // spec: PROF-14 -- an undeclared name is ProfileNotFound, after the clone.
    let enabled = crate::profile::enabled_set(table.as_ref(), req.selection, req.source_name)?;
    let items = catalog::scan_one_strict(paths, source)?;
    // spec: PROF-5 -- an exact member naming no item is BadReference here.
    let expansion = match &table {
        Some(t) if !enabled.is_empty() => {
            crate::profile::expand(t, &enabled, &items, req.source_name)?
        }
        _ => crate::profile::Expansion::default(),
    };
    let snapshot: BTreeSet<String> = if req.only_missing_from_snapshot {
        source
            .profile_snapshot
            .clone()
            .unwrap_or_default()
            .into_iter()
            .collect()
    } else {
        BTreeSet::new()
    };
    let bare = |it: &CatalogItem| format!("{}:{}", it.kind.as_str(), it.name);
    let manifest = Manifest::load(paths)?;
    let index = InstalledIndex::new(&manifest, &items);
    let installed_as = |it: &CatalogItem| index.holder(it).map(|m| m.key().into());
    let mut members: Vec<ProfileMember> = Vec::new();
    for (key, profiles) in &expansion.keys {
        if snapshot.contains(key) {
            continue;
        }
        // spec: MKT-23 -- two plugins of a marketplace can each have one.
        for it in items.iter().filter(|it| bare(it) == *key) {
            let target = LearnTarget {
                source: req.source_name.to_string(),
                key: it.key().as_str().to_string(),
            };
            members.push(ProfileMember {
                installed_as: installed_as(it),
                target,
                bare_key: Some(key.clone()),
                profiles: profiles.clone(),
                by_name: false,
            });
        }
    }
    // spec: PROF-15 -- the batch is the union of the expansion and the
    // `--learn` matches; a pattern matching nothing is still an error
    // (CLI-236).
    if !req.learn_patterns.is_empty() {
        let (matched, _fresh) = learn_targets(paths, req.source_name, req.learn_patterns)?;
        for t in matched {
            if let Some(m) = members.iter_mut().find(|m| m.target == t) {
                m.by_name = true;
                continue;
            }
            members.push(ProfileMember {
                installed_as: exact_index(&items, &t).and_then(|i| installed_as(&items[i])),
                target: t,
                bare_key: None,
                profiles: BTreeSet::new(),
                by_name: true,
            });
        }
    }
    let mut reasons: std::collections::BTreeMap<String, BTreeSet<String>> =
        std::collections::BTreeMap::new();
    let mut pending: Vec<String> = Vec::new();
    let mut trees: Vec<String> = Vec::new();
    let fresh: Vec<&ProfileMember> = members.iter().filter(|m| !m.is_installed()).collect();
    // spec: PROF-6 -- each member resolves through the ordinary learn path,
    // so its closure is DEP-30's. spec: PROF-35 -- one catalog scan serves
    // every member.
    let targets: Vec<&LearnTarget> = fresh.iter().map(|m| &m.target).collect();
    let plans = learn_plans(paths, &targets)?;
    for (m, plan) in fresh.into_iter().zip(plans) {
        for key in &plan.keys {
            reasons
                .entry(key.clone())
                .or_default()
                .extend(m.profiles.iter().cloned());
            if !pending.contains(key) {
                pending.push(key.clone());
            }
        }
        if plan.adds_dependencies {
            trees.push(plan.tree);
        }
    }
    let declared: Vec<String> = table
        .as_ref()
        .map(|t| t.keys().cloned().collect())
        .unwrap_or_default();
    let recorded = source.profiles.iter().flatten();
    let all_enabled: BTreeSet<&String> = recorded
        .filter(|p| !req.replace && declared.contains(p))
        .chain(&enabled)
        .collect();
    Ok(ProfilePlan {
        all_enabled: all_enabled.into_iter().cloned().collect(),
        declared,
        enabled,
        members,
        reasons,
        pending,
        trees,
        expansion,
        replace: req.replace,
    })
}

/// Install a plan's fresh members, then record the outcome (PROF-19, PROF-20):
/// tag every installed key (closure items too) with its member's profiles,
/// tag each already-installed member (marking a by-name one explicit first),
/// mark `--learn` matches explicit, and union the enabled set and the applied
/// members' bare keys into the source's registry entry.
///
/// `collect` installs silently (the `--json` path); otherwise each member goes
/// through `learn`, which narrates. Either way `flow.yes` must already be set
/// by the caller's gate. A failure part-way still records what installed.
pub(in crate::commands) fn apply_profile_plan(
    paths: &Paths,
    source_name: &str,
    plan: &ProfilePlan,
    flow: InstallFlow,
    collect: bool,
) -> Result<Vec<String>> {
    let before: HashSet<String> = Manifest::load(paths)?.items.keys().cloned().collect();
    // spec: HOOK-141 -- hooks run by these installs see the enabled set this
    // install records (the recorded set plus the profiles being enabled) and
    // each item's profiles, before either is written.
    let recorded = Registry::load(paths)?
        .find(source_name)
        .and_then(|s| s.profiles.clone())
        .unwrap_or_default();
    let enabled: BTreeSet<String> = if plan.replace {
        plan.enabled.iter().cloned().collect()
    } else {
        recorded.into_iter().chain(plan.enabled.clone()).collect()
    };
    let _scope = crate::hook::scope_profiles(crate::hook::ProfileScope {
        source: source_name.to_string(),
        enabled: enabled.into_iter().collect(),
        reasons: plan.reasons.clone(),
    });
    // spec: PROF-35 -- every fresh member installs in one learn pass over
    // their combined closure, rather than one full learn per member.
    let targets: Vec<LearnTarget> = plan.fresh().map(|m| m.target.clone()).collect();
    let failure: Option<MindError> = if targets.is_empty() {
        None
    } else if collect {
        learn_collecting(paths, Selection::ExactMany(&targets), flow).err()
    } else {
        learn_selected(paths, Selection::ExactMany(&targets), false, flow).err()
    };
    let mut manifest = Manifest::load(paths)?;
    let installed_keys: Vec<String> = plan
        .pending
        .iter()
        .filter(|k| !before.contains(*k) && manifest.items.contains_key(*k))
        .cloned()
        .collect();
    // spec: PROF-20 -- a closure item carries the profiles of the member that
    // pulled it in (PROF-6).
    for key in &installed_keys {
        if let (Some(entry), Some(reasons)) = (manifest.items.get_mut(key), plan.reasons.get(key)) {
            crate::profile::tag_reasons(entry, reasons, false);
        }
    }
    let mut applied_keys: Vec<String> = Vec::new();
    for m in &plan.members {
        // Not there: it failed, or policy skipped it. An item of another source
        // may have its name.
        let Some(entry) = manifest
            .items
            .get_mut(m.manifest_key())
            .filter(|entry| entry.source == source_name)
        else {
            continue;
        };
        if m.is_installed() {
            crate::profile::tag_reasons(entry, &m.profiles, true);
        }
        if m.by_name {
            crate::profile::mark_explicit(entry);
        }
        if let Some(bare) = &m.bare_key {
            applied_keys.push(bare.clone());
        }
    }
    if plan.replace {
        // spec: PROF-40 PROF-41 -- the replaced set is the source's whole
        // enabled set. Every installed member of its expansion (a snapshotted
        // one `curate` did not offer too) is tagged with the profiles it is
        // in now; then names no longer enabled leave the reasons of items
        // that keep another, and the rest are left as leftovers (PROF-37).
        // A closure item carries the profiles of each member that reaches it
        // (PROF-6), so it is retagged along with its members.
        // Best effort: the installs already ran, so a scan error here must not
        // stop them from being recorded.
        let closure_reasons =
            replaced_closure_reasons(paths, source_name, &plan.expansion).unwrap_or_default();
        for entry in manifest.items.values_mut() {
            if entry.source != source_name {
                continue;
            }
            let bare = format!("{}:{}", entry.kind.as_str(), entry.bare_name);
            let pre_existing = !installed_keys.iter().any(|k| *k == entry.key().as_str());
            if let Some(profiles) = plan.expansion.keys.get(&bare) {
                crate::profile::tag_reasons(entry, profiles, pre_existing);
            }
            if let Some(profiles) = closure_reasons.get(&bare) {
                crate::profile::tag_reasons(entry, profiles, pre_existing);
            }
            crate::profile::strip_disabled_reasons(entry, &plan.enabled);
        }
        manifest.save(paths)?;
        let mut registry = Registry::load(paths)?;
        if let Some(source) = registry.sources.iter_mut().find(|s| s.name == source_name) {
            crate::profile::record_replaced(
                source,
                &plan.enabled,
                &plan.expansion.key_list(),
                &applied_keys,
            );
            registry.save(paths)?;
        }
        return match failure {
            Some(e) => Err(e),
            None => Ok(installed_keys),
        };
    }
    manifest.save(paths)?;
    if !plan.enabled.is_empty() {
        // spec: PROF-19 -- only keys actually present are snapshotted, so a
        // member that did not install is offered again later (PROF-21).
        let mut registry = Registry::load(paths)?;
        if let Some(source) = registry.sources.iter_mut().find(|s| s.name == source_name) {
            crate::profile::record_applied(source, &plan.enabled, &applied_keys);
            registry.save(paths)?;
        }
    }
    match failure {
        Some(e) => Err(e),
        None => Ok(installed_keys),
    }
}

/// For a replacing install (PROF-40): each item of `source_name` that a
/// member of `expansion` reaches through its dependencies (DEP-1, DEP-4),
/// keyed by bare `kind:name`, with the profiles of every member reaching it.
pub(super) fn replaced_closure_reasons(
    paths: &Paths,
    source_name: &str,
    expansion: &crate::profile::Expansion,
) -> Result<std::collections::BTreeMap<String, BTreeSet<String>>> {
    let mut out: std::collections::BTreeMap<String, BTreeSet<String>> =
        std::collections::BTreeMap::new();
    if expansion.keys.is_empty() {
        return Ok(out);
    }
    let registry = Registry::load(paths)?;
    let Some(source) = registry.find(source_name) else {
        return Ok(out);
    };
    let catalog = catalog::scan(paths, &single(source))?;
    let bare = |c: &CatalogItem| format!("{}:{}", c.kind.as_str(), c.name);
    for (i, member) in catalog.iter().enumerate() {
        let Some(profiles) = expansion.keys.get(&bare(member)) else {
            continue;
        };
        for j in crate::deps::reachable(&catalog, &[i], catalog::read_item_text) {
            out.entry(bare(&catalog[j]))
                .or_default()
                .extend(profiles.iter().cloned());
        }
    }
    Ok(out)
}

/// The PROF-12 preview header: the enabled profiles (with this install's), the
/// other declared ones, and how to enable more.
pub(super) fn print_profile_header(source_name: &str, plan: &ProfilePlan) {
    if plan.declared.is_empty() {
        return;
    }
    let enabled = if plan.all_enabled.is_empty() {
        "none".to_string()
    } else {
        plan.all_enabled.join(", ")
    };
    println!("profiles of {}: enabled {enabled}", strip_ansi(source_name));
    let others: Vec<&str> = plan
        .declared
        .iter()
        .filter(|d| !plan.all_enabled.contains(d))
        .map(String::as_str)
        .collect();
    if !others.is_empty() {
        // spec: PROF-34 -- name commands that still work after the meld.
        let quoted = crate::sanitize::shell_quote(&strip_ansi(source_name));
        println!(
            "  not enabled: {}; list their items with `mind recall --profiles {quoted}`, \
             enable one with `mind learn {quoted} --profile <name>` (or --all-profiles)",
            others.join(", ")
        );
    }
}

/// The PROF-35 progress line printed before a profile install resolves, so a
/// large source does not look stuck. Not printed under `--json`.
pub(super) fn print_profile_progress(
    paths: &Paths,
    source_name: &str,
    selection: &crate::profile::Selection,
) {
    if json_mode() {
        return;
    }
    // Only the enabled set's names; an error here (an undeclared name) is
    // raised by the resolve that follows, so it is not reported twice.
    let Ok(registry) = Registry::load(paths) else {
        return;
    };
    let Some(source) = registry.find(source_name) else {
        return;
    };
    let Ok(table) = source_profile_table(paths, source) else {
        return;
    };
    let Ok(enabled) = crate::profile::enabled_set(table.as_ref(), selection, source_name) else {
        return;
    };
    if enabled.is_empty() {
        return;
    }
    println!(
        "{} resolving profile(s) {} of {} ...",
        crate::render::ctx().bullet(),
        enabled.join(", "),
        strip_ansi(source_name)
    );
}

/// The pasteable command that installs `plan` later (PROF-9, PROF-10).
pub(super) fn profile_remedy(source_name: &str, plan: &ProfilePlan) -> String {
    let quoted_source = crate::sanitize::shell_quote(&strip_ansi(source_name));
    let mut steps: Vec<String> = Vec::new();
    if plan.enabled.is_empty() {
        if plan.members.is_empty() {
            steps.push(format!("mind learn {quoted_source} --profile <name>"));
        }
    } else {
        steps.push(format!(
            "mind learn {quoted_source} --profile {}",
            plan.enabled.join(",")
        ));
    }
    for m in plan.fresh().filter(|m| m.profiles.is_empty()) {
        steps.push(format!(
            "mind learn {}",
            crate::sanitize::shell_quote(&m.target.display())
        ));
    }
    steps.join(" && ")
}

/// Print the batch preview (DEP-31 trees, then the union list) for a plan.
pub(super) fn print_profile_preview(paths: &Paths, plan: &ProfilePlan) -> Result<()> {
    let out = crate::render::ctx();
    for tree in &plan.trees {
        print!("{tree}");
    }
    println!("would learn {} item(s):", plan.pending.len());
    let registry = Registry::load(paths)?;
    let (items, _) = catalog::scan_melded(paths, &registry);
    let rows = plan
        .pending
        .iter()
        .map(|k| {
            let src = items
                .iter()
                .find(|i| i.key().as_str() == k)
                .map(|i| strip_ansi(&i.source))
                .unwrap_or_default();
            vec![strip_ansi(k), src]
        })
        .collect::<Vec<_>>();
    out.print_rows(&rows);
    Ok(())
}
