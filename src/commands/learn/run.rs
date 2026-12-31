//! Running a learn: selecting items, installing them, and collecting results.

use super::*;

/// `mind learn <item> [--dry-run] [--yes]`: install one item, its intra-source
/// dependency closure (DEP-30), or many via a glob.
pub fn learn(paths: &Paths, item_ref: &str, dry_run: bool, flow: InstallFlow) -> Result<()> {
    learn_selected(paths, Selection::Ref(item_ref), dry_run, flow)
}

/// [`learn`] for any selection form.
pub(crate) fn learn_selected(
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
    let out = crate::render::ctx();
    // The selection as text: the `--json` `target` field and the messages
    // below. Read by a human, never re-parsed by mind.
    let item_ref = selection.display();
    let item_ref = item_ref.as_str();
    let Resolved {
        registry,
        items,
        resolution,
        left_out,
    } = resolve_learn(paths, selection).map_err(|e| explain_item_not_found(paths, e))?;
    let skipped = report_left_out(&left_out);

    // The full closure to install, dependency-first (DEP-21, DEP-30), excluding
    // already-installed items (DEP-23).
    let order = resolution.install_order();
    let closure: Vec<&CatalogItem> = order.iter().map(|&i| &items[i]).collect();

    note_not_installed_as_named(paths, &items, &resolution)?;

    // CLI-157: empty closure means every requested item is already installed.
    // Treat as a distinct no-op rather than being silent or claiming "installed".
    if closure.is_empty() {
        note_missing_store(paths, &items, resolution.roots())?;
        if !dry_run {
            let some_left_out = !skipped.is_empty();
            if out.json {
                let outcome = if some_left_out { "no-op" } else { "up-to-date" };
                let mut result = MutationResult::new("learn", item_ref, outcome);
                result.skipped = skipped;
                return print_json(&result);
            }
            if !some_left_out {
                println!("already installed; nothing to do");
            }
            return Ok(());
        }
    }

    // DEP-30: the collision check (CLI-33) runs over the FULL closure, not just
    // the explicit selection, so two items that would clobber each other abort
    // before anything is installed.
    check_closure(paths, &items, &closure)?;

    // spec: DSC-99 -- name a forged namespace over the whole closure, before the
    // dry-run report as well as the install, so it reaches the user while the
    // decision to install is still theirs.
    warn_forged_namespaces(closure.iter().copied());
    // spec: LOBE-8 -- likewise a source lobe in place of the default lobe.
    call_out_lobes(paths, closure.iter().copied());

    // DEP-32: --dry-run renders the dependency tree (when deps were added) and
    // lists the full closure, installing nothing.
    if dry_run {
        return report_dry_run(item_ref, &closure, &resolution, &items, skipped);
    }

    // DEP-31: when the closure adds items beyond the explicit selection, show the
    // tree and prompt; proceed only on a yes (or `--yes`). When it adds nothing,
    // install directly with no prompt and no tree (CLI-30 behavior unchanged).
    let asks_closure = resolution.adds_dependencies() && !yes;
    if asks_closure && (out.json || !crate::hook::is_tty()) {
        // spec: LIFE-45 CLI-259 -- `--json`, and a run without a TTY, are
        // non-interactive: refuse rather than install a whole dependency
        // closure unprompted.
        return Err(MindError::ConfirmationRequired {
            action: format!("installing the dependency closure of '{item_ref}'"),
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

    let installed_keys = install_closure(paths, &registry, &items, &closure, clobber, accept)?;
    if out.json {
        let mut result = MutationResult::new("learn", item_ref, "installed");
        // DSC-95: an installed key embeds a source-controlled bare name.
        result.installed = installed_keys.iter().map(|k| strip_ansi(k)).collect();
        result.skipped = skipped;
        return print_json(&result);
    }
    Ok(())
}

/// The checks that refuse a closure before anything in it is installed.
fn check_closure(paths: &Paths, items: &[CatalogItem], closure: &[&CatalogItem]) -> Result<()> {
    if let Some((key, sources)) = colliding_install(closure) {
        return Err(MindError::AmbiguousItem {
            query: key,
            candidates: sources,
        });
    }
    // spec: LIFE-67
    refuse_link_conflicts(
        paths,
        &Manifest::load(paths)?,
        items,
        closure.iter().copied(),
        false,
    )?;
    // spec: LIFE-68
    crate::install::refuse_item_symlinks(closure.iter().copied())
}

/// Name each item left out, and return the `--json` result's `skipped`: the
/// sources a locked policy refuses, each once, and the agents.
// spec: POL-12 MKT-23
pub(in crate::commands) fn report_left_out(left_out: &[LeftOut]) -> Vec<SkippedEntry> {
    let mut skipped: Vec<SkippedEntry> = Vec::new();
    for left in left_out {
        let entry = match left {
            LeftOut::NotAllowed { item, source } => {
                crate::render::warn(format!("skipping {item} from {source}: {NOT_ALLOWED}"));
                SkippedEntry::not_allowed(source)
            }
            LeftOut::LinkTaken(c) => {
                crate::render::warn(format!(
                    "skipping {} from {}: {} links as {} too, and only one of them can be \
                     installed",
                    c.item, c.source, c.holder, c.link
                ));
                SkippedEntry::agent_link_taken(c)
            }
        };
        if !skipped.contains(&entry) {
            skipped.push(entry);
        }
    }
    skipped
}

/// Name on stderr what counts as installed (DEP-23), so that `learn` leaves it
/// alone, without being installed under its name: a selected item with an item
/// of another source installed in its place, and an item of the closure
/// installed under an older name.
// spec: CLI-275 CLI-321
fn note_not_installed_as_named(
    paths: &Paths,
    items: &[CatalogItem],
    resolution: &crate::deps::Resolution,
) -> Result<()> {
    let manifest = Manifest::load(paths)?;
    let index = InstalledIndex::new(&manifest, items);
    for item in resolution.roots().iter().map(|&i| &items[i]) {
        if let Some(installed) = index.holder(item)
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
    let mut renamed: BTreeMap<&str, Vec<(&CatalogItem, &InstalledItem)>> = BTreeMap::new();
    for item in resolution.already_installed().iter().map(|&i| &items[i]) {
        if let Some(installed) = index.get(item)
            && installed.name != item.effective_name()
        {
            renamed
                .entry(&item.source)
                .or_default()
                .push((item, installed));
        }
    }
    for (source, renamed) in renamed {
        // spec: DSC-95 CLI-225
        if let [(item, installed)] = renamed.as_slice() {
            let old = installed.display_key();
            eprintln!(
                "note: {} is installed as {old}; run `mind upgrade {}` to rename it",
                item.display_key(),
                crate::sanitize::shell_quote(&old)
            );
        } else {
            let source = strip_ansi(source);
            eprintln!(
                "note: {} items of {source} are installed under older names; run `mind upgrade \
                 --source {}` to rename them",
                renamed.len(),
                crate::sanitize::shell_quote(&source)
            );
        }
    }
    Ok(())
}

/// Name on stderr each selected item that is installed but whose store copy is
/// gone: `learn` leaves an installed item alone, and `upgrade` restores it.
// spec: CLI-271
fn note_missing_store(paths: &Paths, items: &[CatalogItem], selected: &[usize]) -> Result<()> {
    let manifest = Manifest::load(paths)?;
    let index = InstalledIndex::new(&manifest, items);
    for item in selected.iter().map(|&i| &items[i]) {
        if let Some(installed) = index.holder(item)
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
                // spec: DSC-95
                eprintln!(
                    "hint: '{}' names the melded source {}; run \
                         `mind learn --all {quoted_query}` to install all of its items",
                    strip_ansi(query),
                    strip_ansi(only)
                );
            }
        }
    }
    e
}

/// The `--dry-run` report for all of `items`, scanned from a source that is not
/// melded.
// spec: LNK-25
pub(in crate::commands) fn learn_unmelded_preview(
    paths: &Paths,
    item_ref: &str,
    items: &[CatalogItem],
) -> Result<()> {
    let manifest = Manifest::load(paths)?;
    let index = InstalledIndex::new(&manifest, items);
    let installed = |it: &CatalogItem| index.holder(it).is_some();
    let all: Vec<usize> = (0..items.len()).collect();
    let resolution = crate::deps::resolve(items, &all, installed, catalog::read_item_text);
    let closure: Vec<&CatalogItem> = resolution
        .install_order()
        .iter()
        .map(|&i| &items[i])
        .collect();
    note_not_installed_as_named(paths, items, &resolution)?;
    check_closure(paths, items, &closure)?;
    warn_forged_namespaces(closure.iter().copied());
    report_dry_run(item_ref, &closure, &resolution, items, Vec::new())
}

/// `--dry-run`: render the closure (and its dependency tree when deps were
/// added) and install nothing (DEP-32).
fn report_dry_run(
    item_ref: &str,
    closure: &[&CatalogItem],
    resolution: &crate::deps::Resolution,
    items: &[CatalogItem],
    skipped: Vec<SkippedEntry>,
) -> Result<()> {
    let out = crate::render::ctx();
    if out.json {
        let mut result = MutationResult::new("learn", item_ref, "dry-run");
        result.skipped = skipped;
        // spec: DSC-95
        result.installed = closure.iter().map(|t| t.display_key()).collect();
        return print_json(&result);
    }
    // spec: CLI-157
    if closure.is_empty() {
        if skipped.is_empty() {
            println!("already installed; nothing to do");
        }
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
    let hooks = closure_hooks(paths, registry, closure, accept)?;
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

/// Install each item in dependency-first order and return the keys installed.
/// If one fails mid-batch, stop, record the items already installed so the
/// manifest matches what is on disk (CLI-34), and return the error.
fn install_closure(
    paths: &Paths,
    registry: &Registry,
    items: &[CatalogItem],
    closure: &[&CatalogItem],
    clobber: Clobber,
    accept: crate::hook::Accept,
) -> Result<Vec<String>> {
    let out = crate::render::ctx();
    let mut manifest = Manifest::load(paths)?;
    let mut failure = None;
    let mut installed_keys: Vec<String> = Vec::new();
    for target in closure {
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
                        strip_ansi(&installed.source),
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
    manifest.save(paths)?;
    // spec: WF-24 WF-29 WF-30 WF-31 -- after the manifest is written, so the
    // warnings read the store copies and the full installed set. Reported even
    // when the batch failed part-way: the items that did install are on disk.
    warn_workflows(paths, &manifest, &installed_keys);
    // spec: LIFE-53 -- a source this install completed is now installed whole.
    let recorded = record_whole_sources(paths, Some(items));
    match failure.or(recorded.err()) {
        Some(e) => Err(e),
        None => Ok(installed_keys),
    }
}

/// [`learn`] for a caller that answers `--json` with its own document (CLI-156,
/// CLI-217): it emits none, never asks, and returns the installed keys.
pub(in crate::commands) fn learn_collecting(
    paths: &Paths,
    selection: Selection<'_>,
    flow: InstallFlow,
) -> Result<Vec<String>> {
    let Resolved {
        registry,
        items,
        resolution,
        left_out,
    } = resolve_learn(paths, selection)?;
    report_left_out(&left_out);
    let closure: Vec<&CatalogItem> = resolution
        .install_order()
        .iter()
        .map(|&i| &items[i])
        .collect();
    if closure.is_empty() {
        return Ok(Vec::new());
    }
    check_closure(paths, &items, &closure)?;
    install_closure(
        paths,
        &registry,
        &items,
        &closure,
        flow.clobber,
        flow.accept,
    )
}
