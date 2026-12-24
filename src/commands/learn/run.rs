//! Running a learn: selecting items, installing them, and collecting results.

use super::*;

pub fn learn(paths: &Paths, item_ref: &str, dry_run: bool, flow: InstallFlow) -> Result<()> {
    learn_selected(paths, Selection::Ref(item_ref), dry_run, flow)
}

/// [`learn`] for an exact, internally composed selection (CLI-236): the item is
/// found by identity, so nothing about its name can be re-read as a pattern.
pub(super) fn learn_exact(
    paths: &Paths,
    target: &LearnTarget,
    dry_run: bool,
    flow: InstallFlow,
) -> Result<()> {
    learn_selected(paths, Selection::Exact(target), dry_run, flow)
}

pub(in crate::commands) fn learn_selected(
    paths: &Paths,
    selection: Selection<'_>,
    dry_run: bool,
    flow: InstallFlow,
) -> Result<()> {
    let InstallFlow {
        yes,
        clobber,
        accept,
    } = flow;
    // spec: HOOK-181 -- the plan's answer lasts for this verb only.
    let _answers = crate::hook::consent::scope();
    // POL-3: load the managed policy once (fail closed on Err; None = inert).
    let policy = paths.settings().policy()?;
    let out = crate::render::ctx();
    // The selection as text: the `--json` `target` field and the messages
    // below. Read by a human, never re-parsed by mind.
    let item_ref = selection.display();
    let item_ref = item_ref.as_str();
    let (registry, items, resolution) =
        resolve_learn(paths, selection).map_err(|e| explain_item_not_found(paths, e))?;

    // The full closure to install, dependency-first (DEP-21, DEP-30), excluding
    // already-installed items (DEP-23).
    let order = resolution.install_order();
    let closure: Vec<&CatalogItem> = order.iter().map(|&i| &items[i]).collect();

    note_other_sources(paths, resolution.roots().iter().map(|&i| &items[i]))?;

    // CLI-157: empty closure means every requested item is already installed.
    // Treat as a distinct no-op rather than being silent or claiming "installed".
    if closure.is_empty() {
        note_missing_store(paths, resolution.roots().iter().map(|&i| &items[i]))?;
        if !dry_run {
            if out.json {
                return print_json(&MutationResult::new("learn", item_ref, "up-to-date"));
            }
            println!("already installed; nothing to do");
            return Ok(());
        }
    }

    // DEP-30: the collision check (CLI-33) runs over the FULL closure, not just
    // the explicit selection, so two items that would clobber each other abort
    // before anything is installed.
    if let Some((key, sources)) = colliding_install(&closure) {
        return Err(MindError::AmbiguousItem {
            query: key,
            candidates: sources,
        });
    }

    let permitted = permitted(policy.as_ref(), &registry, &closure);
    // spec: LIFE-67
    refuse_link_conflicts(
        paths,
        &Manifest::load(paths)?,
        permitted.iter().copied(),
        false,
    )?;
    // spec: LIFE-68
    crate::install::refuse_item_symlinks(permitted)?;

    // spec: DSC-99 -- name a forged namespace over the whole closure, before the
    // dry-run report as well as the install, so it reaches the user while the
    // decision to install is still theirs.
    warn_forged_namespaces(closure.iter().copied());
    // spec: LOBE-8 -- likewise a source lobe in place of the default lobe.
    call_out_lobes(paths, closure.iter().copied());

    // DEP-32: --dry-run renders the dependency tree (when deps were added) and
    // lists the full closure, installing nothing.
    if dry_run {
        return report_dry_run(item_ref, &closure, &resolution, &items);
    }

    // DEP-31: when the closure adds items beyond the explicit selection, show the
    // tree and prompt; proceed only on a yes (or `--yes`). When it adds nothing,
    // install directly with no prompt and no tree (CLI-30 behavior unchanged).
    let asks_closure = resolution.adds_dependencies() && !yes;
    if asks_closure && (out.json || !crate::hook::is_tty()) {
        // spec: LIFE-45 CLI-259 -- `--json`, and a run without a TTY, are
        // non-interactive: refuse rather than install a whole dependency
        // closure unprompted.
        // spec: CLI-232
        return Err(MindError::ConfirmationRequired {
            action: json_confirmation_action(
                format!("installing the dependency closure of '{item_ref}'"),
                out.json,
            ),
        });
    }
    if asks_closure {
        print!("{}", resolution.render_tree(&items));
    }
    // spec: HOOK-180 HOOK-181 -- one plan for the batch: the closure question
    // (DEP-31) when there is one, and every hook the install would offer. A
    // `learn` that asks nothing today (no closure question, no hook to ask
    // about) still asks nothing.
    match confirm_plan(paths, &registry, &closure, asks_closure, yes, accept)? {
        PlanOutcome::Proceed => {}
        PlanOutcome::Cancel => {
            println!("cancelled; nothing installed");
            return Ok(());
        }
        PlanOutcome::Abort => return Ok(()),
    }

    let Batch {
        manifest,
        failure,
        installed_keys,
    } = install_closure(
        paths,
        &registry,
        &items,
        &closure,
        policy.as_ref(),
        clobber,
        accept,
    )?;
    manifest.save(paths)?;
    // spec: WF-24 WF-29 WF-30 WF-31 -- after the manifest is written, so the
    // warnings read the store copies and the full installed set. Reported even
    // when the batch failed part-way: the items that did install are on disk.
    warn_workflows(paths, &manifest, &installed_keys);
    // spec: LIFE-53 -- a source this install completed is now installed whole.
    let recorded = record_whole_sources(paths, Some(&items));
    let failure = failure.or(recorded.err());
    match failure {
        Some(e) => Err(e),
        None => {
            if out.json {
                let mut result = MutationResult::new("learn", item_ref, "installed");
                // DSC-95: an installed key embeds a source-controlled bare name.
                result.installed = installed_keys
                    .iter()
                    .map(|k| crate::sanitize::strip_ansi(k))
                    .collect();
                return print_json(&result);
            }
            Ok(())
        }
    }
}

/// Name on stderr each selected item whose name an item of another source is
/// installed under. It counts as installed (DEP-23), so `learn` skips it.
// spec: CLI-275
fn note_other_sources<'a>(
    paths: &Paths,
    selected: impl Iterator<Item = &'a CatalogItem>,
) -> Result<()> {
    let manifest = Manifest::load(paths)?;
    for item in selected {
        if let Some(installed) = manifest.items.get(item.key().as_str())
            && installed.source != item.source
        {
            // spec: DSC-95 CLI-225
            let key = installed.display_key();
            eprintln!(
                "note: {key} is installed from {}, so the one from {} is not; run `mind forget {}` \
                 first to replace it",
                strip_ansi(&installed.source),
                strip_ansi(&item.source),
                crate::sanitize::shell_quote(&key)
            );
        }
    }
    Ok(())
}

/// The items of `closure` a locked policy allowlist lets install (POL-12).
fn permitted<'a>(
    policy: Option<&crate::policy::Policy>,
    registry: &Registry,
    closure: &[&'a CatalogItem],
) -> Vec<&'a CatalogItem> {
    let locked = policy.filter(|p| p.lock());
    closure
        .iter()
        .copied()
        .filter(|t| locked.is_none_or(|p| p.allow_matches(&policy_identity(registry, &t.source))))
        .collect()
}

/// Name on stderr each selected item that is installed but whose store copy is
/// gone: `learn` leaves an installed item alone, and `upgrade` restores it.
// spec: CLI-271
fn note_missing_store<'a>(
    paths: &Paths,
    selected: impl Iterator<Item = &'a CatalogItem>,
) -> Result<()> {
    let manifest = Manifest::load(paths)?;
    for item in selected {
        if let Some(installed) = manifest.items.get(item.key().as_str())
            && paths.store_copy_missing(installed)
        {
            // spec: DSC-95 CLI-225
            let key = installed.display_key();
            eprintln!(
                "note: the store copy of {key} is gone; run `mind upgrade {}` to restore it",
                crate::sanitize::shell_quote(&key)
            );
        }
    }
    Ok(())
}

/// Add the `mind learn --all` hint to an `ItemNotFound` before it is returned
/// (CLI-208).
fn explain_item_not_found(paths: &Paths, e: MindError) -> MindError {
    if let MindError::ItemNotFound { ref query, .. } = e {
        // spec: CLI-225 -- `query` is the user's own `learn` argument but
        // lands verbatim in the pasteable `mind learn --all <query>` remedy
        // below, so it is shell-quoted before printing, matching the rule
        // applied to source/item identities elsewhere.
        let quoted_query = crate::sanitize::shell_quote(query);
        // spec: CLI-208 -- a query that names (exactly, or as an
        // unambiguous trailing suffix, CLI-5) an already-melded source is a
        // common miss: `learn <source-name>` reads like `meld`'s `<repo>`
        // argument (`install` -- the alias for `learn` -- reinforces the
        // habit), but `learn` resolves ITEM names, not source names. Point
        // at `--all`, which is what the user almost certainly wanted,
        // rather than dead-ending on "no item matches". It goes to stderr
        // only and is not part of the `--json` contract.
        if let Ok(reg) = Registry::load(paths) {
            let matching: Vec<&str> = reg
                .sources
                .iter()
                .map(|s| s.name.as_str())
                .filter(|name| source_matches(name, query))
                .collect();
            if let [only] = matching.as_slice() {
                eprintln!(
                    "hint: '{query}' names the melded source {only}; run \
                         `mind learn --all {quoted_query}` to install all of its items"
                );
            }
        }
    }
    e
}

/// `--dry-run`: render the closure (and its dependency tree when deps were
/// added) and install nothing (DEP-32).
fn report_dry_run(
    item_ref: &str,
    closure: &[&CatalogItem],
    resolution: &crate::deps::Resolution,
    items: &[CatalogItem],
) -> Result<()> {
    let out = crate::render::ctx();
    if out.json {
        let mut result = MutationResult::new("learn", item_ref, "dry-run");
        // spec: DSC-95
        result.installed = closure.iter().map(|t| t.display_key()).collect();
        return print_json(&result);
    }
    // spec: CLI-157
    if closure.is_empty() {
        println!("already installed; nothing to do");
        return Ok(());
    }
    if resolution.adds_dependencies() {
        print!("{}", resolution.render_tree(items));
    }
    println!("would learn {} item(s):", closure.len());
    // spec: DSC-95 -- sanitize each cell before `print_rows` composes
    // the line.
    let rows = closure
        .iter()
        .map(|t| vec![t.display_key(), crate::sanitize::strip_ansi(&t.source)])
        .collect::<Vec<_>>();
    out.print_rows(&rows);
    Ok(())
}

/// The one plan for a batch (HOOK-180, HOOK-181): the closure question
/// (DEP-31) when there is one, and every hook the install would offer.
/// Under `--json` nothing is asked.
fn confirm_plan(
    paths: &Paths,
    registry: &Registry,
    closure: &[&CatalogItem],
    asks_closure: bool,
    yes: bool,
    accept: crate::hook::Accept,
) -> Result<PlanOutcome> {
    if crate::render::ctx().json {
        return Ok(PlanOutcome::Proceed);
    }
    let mut hooks: Vec<crate::hook::consent::PlannedHook> = closure
        .iter()
        .flat_map(|t| item_install_plan(paths, registry, t, false, accept))
        .collect();
    // spec: HOOK-198 -- then the items hooks of the sources it installs into.
    let sources: Vec<&str> = closure.iter().map(|t| t.source.as_str()).collect();
    hooks.extend(crate::hook::items::planned(
        paths,
        registry,
        &sources,
        crate::hook::items::PlanWhen::Touched,
        accept,
    ));
    let question = if asks_closure {
        "install this dependency closure?".to_string()
    } else {
        format!("learn these {} item(s)?", closure.len())
    };
    let listing = if asks_closure {
        Vec::new()
    } else {
        std::iter::once(format!("would learn {} item(s):", closure.len()))
            .chain(closure.iter().map(|t| {
                format!(
                    "  {} {}",
                    t.display_key(),
                    crate::sanitize::strip_ansi(&t.source)
                )
            }))
            .collect()
    };
    let items = (!yes).then(|| PlanItems {
        question: &question,
        always: asks_closure,
        default_yes: false,
        removal: false,
        listing,
    });
    ask_plan(paths, items, hooks)
}

/// What an install loop did: the manifest with every item installed so far,
/// the keys of those items, and the error that stopped the batch, if any.
struct Batch {
    manifest: Manifest,
    failure: Option<MindError>,
    installed_keys: Vec<String>,
}

/// Install each item in dependency-first order. If one fails mid-batch, stop
/// but still return the items already installed, so the caller can persist a
/// manifest that matches what is on disk.
fn install_closure(
    paths: &Paths,
    registry: &Registry,
    items: &[CatalogItem],
    closure: &[&CatalogItem],
    policy: Option<&crate::policy::Policy>,
    clobber: Clobber,
    accept: crate::hook::Accept,
) -> Result<Batch> {
    let out = crate::render::ctx();
    let mut manifest = Manifest::load(paths)?;
    let mut failure = None;
    let mut installed_keys: Vec<String> = Vec::new();
    for target in closure {
        // POL-12: with the allowlist locked, skip (and report) any item whose
        // source identity is no longer allowed; install from the rest.
        if let Some(policy) = policy
            && policy.lock()
            && !policy.allow_matches(&policy_identity(registry, &target.source))
        {
            if !out.json {
                // spec: DSC-95
                println!(
                    "{} skipping {} from {}: source not permitted by the managed policy's allowlist",
                    out.warn(),
                    target.display_key(),
                    crate::sanitize::strip_ansi(&target.source)
                );
            }
            continue;
        }
        let commit = match registry.find(&target.source) {
            Some(s) => s.commit.clone().unwrap_or_default(),
            None => {
                failure = Some(MindError::SourceNotFound {
                    name: target.source.clone(),
                    near: Vec::new(),
                });
                break;
            }
        };
        // spec: LNK-18 -- a single-item link instance has no siblings, so its
        // intra-source references are reconciled (token: hard stop with the
        // remedy; requires: warn and drop) before install validates them.
        let (reconciled, dropped_requires) = match link_reconciled(paths, registry, target) {
            Ok(c) => c,
            Err(e) => {
                failure = Some(e);
                break;
            }
        };
        let target: &CatalogItem = &reconciled;
        let siblings = siblings_of(items, &target.source);
        let force = clobber.overwrites();
        // A `learn` never takes the re-install path: DEP-23 drops every already-
        // installed key from the closure above, so nothing reaching here is
        // installed under this effective name (HOOK-125: a repeat `learn` is a
        // no-op that runs no hook at all). The lookup stays as a defensive
        // guard, not a behavioral claim -- if the closure ever stopped
        // excluding installed items, this would still pick the update hooks.
        let is_update = manifest.items.contains_key(target.key().as_str());
        let opts = InstallOpts {
            commit: &commit,
            siblings: &siblings,
            force,
            accept,
            is_update,
        };
        let mut result = install_item(paths, target, opts);
        // CLI-35: a conflicting (non-mind) target refuses by default. With
        // `Prompt` (the default `learn`), offer to overwrite it on a TTY; on a
        // yes, retry forced, and on an `a` also stop asking (CLI-247).
        // `install` aborts before touching anything on a clobber, so the
        // retry is safe.
        if let Err(MindError::LinkOccupied { path, .. }) = &result
            && !force
            && clobber == Clobber::Prompt
            && crate::hook::is_tty()
            && !out.json
        {
            let path = path.clone();
            // spec: DSC-95 -- sanitize the path component before
            // composing the prompt (not the whole prompt after), so the
            // trailing "exists and is not..." text cannot be swallowed by an
            // unterminated escape in the path.
            result = if confirm_overwrite(&format!(
                "{} exists and is not managed by mind; overwrite it?",
                display_path(std::path::Path::new(&path))
            ))? {
                install_item(
                    paths,
                    target,
                    InstallOpts {
                        force: true,
                        ..opts
                    },
                )
            } else {
                Err(MindError::LinkOccupied {
                    path,
                    forceable: true,
                })
            };
        }
        match result {
            Ok(mut installed) => {
                // spec: LNK-19 -- record what LNK-18 dropped on the installed
                // item, so the degradation outlives the install-time warning.
                installed.dropped_requires = dropped_requires;
                installed.version = release_version(registry, &installed);
                installed_keys.push(installed.key().into());
                if !out.json {
                    // Keep the line starting with "learned <key>" (tests assert the
                    // prefix); the commit is greened (no-op when color is off).
                    println!(
                        "learned {} from {} ({})",
                        installed.display_key(),
                        installed.source,
                        out.green(&short(&installed.commit))
                    );
                }
                manifest.insert(installed);
            }
            Err(e) => {
                failure = Some(e);
                break;
            }
        }
    }
    Ok(Batch {
        manifest,
        failure,
        installed_keys,
    })
}

/// Like `learn()` but installs silently and returns the installed keys instead
/// of emitting a JSON result. Used by `install_source_items` under `--json` so the
/// meld dispatcher can fold the install outcome into ONE combined JSON object
/// (CLI-156) rather than letting `learn` emit its own separate result.
///
/// Differences from `learn()`:
/// - `dry_run` is never true (callers always want the real install).
/// - No JSON is emitted at the end; the caller receives the keys.
/// - The dep-prompt is skipped (callers always pass `yes=true` here).
pub(in crate::commands) fn learn_collecting(
    paths: &Paths,
    item_ref: &str,
    flow: InstallFlow,
) -> Result<Vec<String>> {
    learn_collecting_selected(paths, Selection::Ref(item_ref), flow)
}

/// [`learn_collecting`] for an exact, internally composed selection (CLI-236).
pub(super) fn learn_collecting_exact(
    paths: &Paths,
    target: &LearnTarget,
    flow: InstallFlow,
) -> Result<Vec<String>> {
    learn_collecting_selected(paths, Selection::Exact(target), flow)
}

pub(in crate::commands) fn learn_collecting_selected(
    paths: &Paths,
    selection: Selection<'_>,
    flow: InstallFlow,
) -> Result<Vec<String>> {
    let InstallFlow {
        clobber, accept, ..
    } = flow;
    let policy = paths.settings().policy()?;
    let (registry, items, resolution) = resolve_learn(paths, selection)?;

    let order = resolution.install_order();
    let closure: Vec<&CatalogItem> = order.iter().map(|&i| &items[i]).collect();

    // Already all installed: nothing to collect.
    if closure.is_empty() {
        return Ok(vec![]);
    }

    if let Some((key, sources)) = colliding_install(&closure) {
        return Err(MindError::AmbiguousItem {
            query: key,
            candidates: sources,
        });
    }

    let mut manifest = Manifest::load(paths)?;
    // policy-blocked items are silently skipped in collect mode
    let closure = permitted(policy.as_ref(), &registry, &closure);
    // spec: LIFE-67
    refuse_link_conflicts(paths, &manifest, closure.iter().copied(), false)?;
    // spec: LIFE-68
    crate::install::refuse_item_symlinks(closure.iter().copied())?;
    let mut failure = None;
    let mut installed_keys: Vec<String> = Vec::new();
    for target in &closure {
        let commit = match registry.find(&target.source) {
            Some(s) => s.commit.clone().unwrap_or_default(),
            None => {
                failure = Some(MindError::SourceNotFound {
                    name: target.source.clone(),
                    near: Vec::new(),
                });
                break;
            }
        };
        // spec: LNK-18 -- same link reconciliation as `learn` (the warning it
        // may print routes to stderr under `--json`, CLI-217).
        let (reconciled, dropped_requires) = match link_reconciled(paths, &registry, target) {
            Ok(c) => c,
            Err(e) => {
                failure = Some(e);
                break;
            }
        };
        let target: &CatalogItem = &reconciled;
        let siblings = siblings_of(&items, &target.source);
        let force = clobber.overwrites();
        // The same defensive guard as the `learn` path above: DEP-23 has
        // already dropped every installed key, so this is false here.
        let is_update = manifest.items.contains_key(target.key().as_str());
        let opts = InstallOpts {
            commit: &commit,
            siblings: &siblings,
            force,
            accept,
            is_update,
        };
        let result = install_item(paths, target, opts);
        match result {
            Ok(mut installed) => {
                // spec: LNK-19
                installed.dropped_requires = dropped_requires;
                installed.version = release_version(&registry, &installed);
                installed_keys.push(installed.key().into());
                manifest.insert(installed);
            }
            Err(e) => {
                failure = Some(e);
                break;
            }
        }
    }
    manifest.save(paths)?;
    // spec: WF-31 -- the same warnings as the `learn` path above; they route to
    // stderr, which is where this flow's other advisories go under `--json`
    // (CLI-217).
    warn_workflows(paths, &manifest, &installed_keys);
    // spec: LIFE-53
    let recorded = record_whole_sources(paths, Some(&items));
    let failure = failure.or(recorded.err());
    match failure {
        Some(e) => Err(e),
        None => Ok(installed_keys),
    }
}
