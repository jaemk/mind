//! Installing a source's profiles, including the leftovers note.

use super::*;

/// Install a source's enabled profiles (PROF-9..15) under the CLI-23 meld
/// gate, in place of the install-all offer: one preview and one prompt on a
/// TTY, `--yes` installs unprompted, a non-TTY run without `--yes` installs
/// nothing and names `mind learn <source> --profile <name>`. Each member goes
/// through the ordinary `learn` path (PROF-6); an already-installed member is
/// tagged, not reinstalled. The enabled set and snapshot are recorded only
/// when the install is applied (PROF-19).
// spec: PROF-9 PROF-10 PROF-12 PROF-15
pub(crate) fn install_source_profiles(
    paths: &Paths,
    req: &ProfileInstall<'_>,
    flow: InstallFlow,
) -> Result<ProfileInstallOutcome> {
    let outcome = install_source_profiles_once(paths, req, flow)?;
    // spec: PROF-40 PROF-41 -- a replaced set can leave items behind; name
    // the command that removes them.
    if req.replace && outcome.applied && !json_mode() {
        note_profile_leftovers(paths, req.source_name);
    }
    Ok(outcome)
}

/// The profile leftovers (PROF-37) `source_name` has now, and whether it
/// declares `prune`. Empty when they cannot be computed: the caller only
/// reports them.
pub(crate) fn source_profile_leftovers(paths: &Paths, source_name: &str) -> (Vec<String>, bool) {
    (|| -> Result<(Vec<String>, bool)> {
        let registry = Registry::load(paths)?;
        let Some(source) = registry.find(source_name) else {
            return Ok((Vec::new(), false));
        };
        let manifest = Manifest::load(paths)?;
        let (catalog, _) = catalog::scan_melded(paths, &registry);
        let graph = manifest_graph(&catalog, &manifest);
        Ok((
            profile_leftovers(paths, &catalog, &manifest, &graph, source)?,
            declares_prune(paths, source),
        ))
    })()
    .unwrap_or_default()
}

/// Print how many profile leftovers (PROF-37) `source_name` has and the
/// `mind prune <source>` that removes them. Silent when there are none or
/// they cannot be computed.
pub(crate) fn note_profile_leftovers(paths: &Paths, source_name: &str) {
    let (found, prunes) = source_profile_leftovers(paths, source_name);
    if found.is_empty() {
        return;
    }
    let safe = strip_ansi(source_name);
    // spec: PROF-39 -- a pruning source's next upgrade removes them too.
    let also = if prunes {
        " (or `mind upgrade`, since the source declares `prune`)"
    } else {
        ""
    };
    println!(
        "note: {} item(s) of {safe} are no longer in its enabled profiles: {}; run `mind prune {}` \
         to remove them{also}",
        found.len(),
        found
            .iter()
            .map(|k| strip_ansi(k))
            .collect::<Vec<_>>()
            .join(", "),
        crate::sanitize::shell_quote(&safe)
    );
}

/// [`install_source_profiles`] without the leftovers note, for a caller that
/// prints it later (`curate`, after its upgrade pass may have pruned them).
///
/// Under `--json` it prints nothing and never prompts: `--yes` installs, and
/// without it the outcome carries the pending count (CLI-156, PROF-18).
/// Nothing is recorded without `--yes`.
// spec: PROF-18 CLI-156
pub(crate) fn install_source_profiles_once(
    paths: &Paths,
    req: &ProfileInstall<'_>,
    flow: InstallFlow,
) -> Result<ProfileInstallOutcome> {
    // spec: PROF-35
    print_profile_progress(paths, req.source_name, req.selection);
    let plan = plan_profile_install(paths, req)?;
    let mut outcome = ProfileInstallOutcome {
        enabled: plan.enabled.clone(),
        ..ProfileInstallOutcome::default()
    };
    let json = json_mode();
    if !json {
        print_profile_header(req.source_name, &plan);
    }
    if plan.members.is_empty() {
        if plan.enabled.is_empty() {
            // spec: PROF-40 -- a replacing selection that enables nothing
            // still clears the recorded set.
            if plan.replace {
                apply_profile_plan(paths, req.source_name, &plan, flow, json)?;
                outcome.applied = true;
            }
            // spec: PROF-10 -- nothing enabled, nothing offered.
            if !json {
                println!(
                    "note: no profile enabled; nothing installed from {}; run `{}` to install a \
                     profile later",
                    strip_ansi(req.source_name),
                    profile_remedy(req.source_name, &plan)
                );
            }
        } else {
            // Every member was in the snapshot (curate): nothing to propose.
            // Applying still records the enabled set.
            apply_profile_plan(paths, req.source_name, &plan, flow, json)?;
            outcome.applied = true;
        }
        return Ok(outcome);
    }
    if plan.pending.is_empty() {
        // Every member is installed already (CLI-157): tag and record.
        if !json {
            println!(
                "already installed; nothing to do ({} item(s))",
                plan.members.len()
            );
        }
        apply_profile_plan(paths, req.source_name, &plan, flow, json)?;
        outcome.applied = true;
        return Ok(outcome);
    }
    if flow.yes {
        outcome.installed_keys = apply_profile_plan(paths, req.source_name, &plan, flow, json)?;
        outcome.applied = true;
        return Ok(outcome);
    }
    let remedy = profile_remedy(req.source_name, &plan);
    if json {
        outcome.pending = plan.pending.len();
        return Ok(outcome);
    }
    if !crate::hook::is_tty() {
        println!(
            "note: registered only, nothing installed (not a TTY); {} has {} item(s) to \
             install; run `{remedy}` (or re-meld with --yes)",
            strip_ansi(req.source_name),
            plan.pending.len()
        );
        return Ok(outcome);
    }
    print_profile_preview(paths, &plan)?;
    let question = format!("install these {} item(s) now?", plan.pending.len());
    // spec: HOOK-180
    match ask_plan(
        paths,
        Some(PlanItems {
            question: &question,
            always: true,
            default_yes: true,
            removal: false,
            listing: Vec::new(),
        }),
        source_keys_plan(paths, req.source_name, &plan.pending, flow.accept)?,
    )? {
        PlanOutcome::Proceed => {
            outcome.installed_keys = apply_profile_plan(
                paths,
                req.source_name,
                &plan,
                InstallFlow { yes: true, ..flow },
                false,
            )?;
            outcome.applied = true;
        }
        PlanOutcome::Cancel => println!("skipped; run `{remedy}` to install later"),
        PlanOutcome::Abort => {}
    }
    Ok(outcome)
}

/// The install hooks of `source_name`'s items named by `keys` (effective
/// `kind:name`), in `keys` order (HOOK-180). A key the catalog no longer
/// offers contributes nothing.
pub(super) fn source_keys_plan(
    paths: &Paths,
    source_name: &str,
    keys: &[String],
    accept: crate::hook::Accept,
) -> Result<Vec<crate::hook::consent::PlannedHook>> {
    let registry = Registry::load(paths)?;
    let Some(source) = registry.find(source_name) else {
        return Ok(Vec::new());
    };
    let items = catalog::scan(paths, &single(source))?;
    let gates = crate::hook::Gates::load(paths, &registry)?;
    let mut plan: Vec<crate::hook::consent::PlannedHook> = keys
        .iter()
        .filter_map(|k| items.iter().find(|it| it.key().as_str() == k))
        .flat_map(|it| item_install_plan(paths, &gates, it, false, accept))
        .collect();
    // spec: HOOK-198
    plan.extend(crate::hook::items::planned(
        paths,
        &registry,
        [source_name],
        crate::hook::items::PlanWhen::Touched,
        accept,
    ));
    Ok(plan)
}

/// Resolve a CLI-36 source selector (no `#` part) to exactly one registered
/// source identity, for `learn`/`forget <source> --profile` (PROF-17,
/// PROF-25).
pub(super) fn resolve_profile_source(paths: &Paths, source_ref: &str) -> Result<String> {
    let source_ref = source_ref.trim();
    if source_ref.contains('#') {
        return Err(MindError::InvalidItemRef {
            name: source_ref.to_string(),
        });
    }
    let registry = Registry::load(paths)?;
    let matching: Vec<String> = registry
        .sources
        .iter()
        .filter(|s| source_matches(&s.name, source_ref))
        .map(|s| s.name.clone())
        .collect();
    match matching.as_slice() {
        [] => Err(registry.not_found(source_ref)),
        [only] => Ok(only.clone()),
        many => Err(MindError::AmbiguousSource {
            query: source_ref.to_string(),
            candidates: many.iter().map(|n| strip_ansi(n)).collect(),
        }),
    }
}
