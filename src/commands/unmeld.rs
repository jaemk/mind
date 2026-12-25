//! `mind unmeld`.

use crate::discovery::catalog;
use crate::discovery::catalog::CatalogItem;
use crate::error::{MindError, Result};
use crate::manifest::Manifest;
use crate::paths::Paths;
use crate::resolve::{is_glob, source_matches, source_matches_glob};
use crate::sanitize::{display_path, strip_ansi};
use crate::source::Registry;

use super::absorb::item_catalog_match;
use super::homes::clone_dir_checked;
use super::hooks::{run_uninstall_hooks, source_uninstall_plan};
use super::learn::uninstall_item;
use super::shared::{
    MutationResult, PlanItems, PlanOutcome, ask_plan, item_uninstall_plan,
    json_confirmation_action, print_json,
};

/// Every hook unmelding `source_name` would offer, in teardown order
/// (HOOK-87, HOOK-186): each installed item's uninstall hooks (unless the
/// items are kept), then the source's.
fn unmeld_plan(
    paths: &Paths,
    registry: &Registry,
    source_name: &str,
    keep_items: bool,
    uninstall_hook: Option<&str>,
    accept: crate::hook::Accept,
) -> Result<Vec<crate::hook::consent::PlannedHook>> {
    let Some(source) = registry.find(source_name) else {
        return Ok(Vec::new());
    };
    let gates = crate::hook::Gates::load(paths, registry)?;
    let mut plan = Vec::new();
    if !keep_items {
        let manifest = Manifest::load(paths)?;
        let mut item_catalog: Vec<CatalogItem> = Vec::new();
        let _ = catalog::scan_source(paths, source, &mut item_catalog);
        let commit = source.commit.clone().unwrap_or_default();
        for item in manifest
            .items
            .values()
            .filter(|it| it.source == source_name)
        {
            let hooks: Vec<&crate::discovery::mindfile::ResolvedHook> =
                item_catalog_match(&item_catalog, item)
                    .map(|c| c.uninstall_hooks())
                    .unwrap_or_default();
            plan.extend(item_uninstall_plan(
                paths, &gates, item, &hooks, &commit, accept,
            ));
        }
        // spec: HOOK-198 HOOK-192 -- the items hooks run between the items'
        // uninstall hooks and the source's, with the emptied set.
        plan.extend(crate::hook::items::planned(
            paths,
            registry,
            [source_name],
            crate::hook::items::PlanWhen::Emptied,
            accept,
        ));
    }
    plan.extend(source_uninstall_plan(
        paths,
        &gates,
        source,
        uninstall_hook,
        accept,
    )?);
    Ok(plan)
}

/// Warn when `source`'s uninstall hooks, or its items', cannot be read, so the
/// unmeld runs without them. A directory that is gone has nothing to run them
/// in and gets no warning.
// spec: HOOK-202
fn warn_unread_hooks(paths: &Paths, source: &crate::source::Source, keep_items: bool) {
    let dir = source.clone_dir(paths);
    if !dir.is_dir() {
        return;
    }
    let manifest = crate::discovery::mindfile::MindToml::load(&dir).err();
    let (whose, err) = match manifest {
        Some(e) => ("", e),
        None if keep_items => return,
        None => {
            // The plan and the removal scan again and print any warnings.
            let was_quiet = crate::render::scan_quiet();
            crate::render::set_scan_quiet(true);
            let scanned = catalog::scan_source(paths, source, &mut Vec::new());
            crate::render::set_scan_quiet(was_quiet);
            match scanned {
                Ok(_) => return,
                Err(e) => ("'s items", e),
            }
        }
    };
    crate::render::warn(format!(
        "could not read the uninstall hooks of {}{whose}, so any it declares do not run: {}",
        strip_ansi(&source.name),
        // spec: CLI-279
        crate::sanitize::strip_ansi_lines(err.to_string().trim_end())
    ));
}

/// What an `unmeld` was asked to do, shared by the removal and the preview.
struct Opts<'a> {
    /// Keep the installed items and only drop the source (CLI-22).
    unlink_only: bool,
    /// Skip the removal confirmations (CLI-42).
    yes: bool,
    accept: crate::hook::Accept,
    uninstall_hook: Option<&'a str>,
}

/// `mind unmeld <name> [--keep-items] [--yes] [--accept-hooks]`
/// — drop a source. `name` may be the full `owner/repo`, an unambiguous repo
/// basename, or a glob (`*`, `?`, `[`) matched against each source's identity and
/// its trailing-suffix forms (CLI-28); a glob removes every source it matches,
/// listing them and confirming first when it matches more than one. By default
/// every item installed from a matched source is uninstalled (via its file
/// registry) before the source is removed (CLI-21); `--keep-items` keeps the
/// items and only removes the source (CLI-22). Runs the source's declared
/// uninstall hooks (HOOK-54) before removal; `accept.uninstall`
/// bypasses the prompt. `yes` skips the removal confirmations (CLI-42).
pub fn unmeld(
    paths: &Paths,
    name: &str,
    unlink_only: bool,
    yes: bool,
    accept: crate::hook::Accept,
    uninstall_hook: Option<String>,
) -> Result<()> {
    // spec: HOOK-186 -- the plan's answer lasts for this verb only.
    let _answers = crate::hook::consent::scope();
    let registry = Registry::load(paths)?;
    let matched = matching_sources(&registry, name)?;
    let opts = Opts {
        unlink_only,
        yes,
        accept,
        uninstall_hook: uninstall_hook.as_deref(),
    };
    remove_matched(paths, registry, name, &matched, &opts)
}

pub fn unmeld_preview(
    paths: &Paths,
    name: &str,
    keep_items: bool,
    accept: crate::hook::Accept,
    uninstall_hook: Option<String>,
) -> Result<()> {
    let _answers = crate::hook::consent::scope();
    let registry = Registry::load(paths)?;
    let matched = matching_sources(&registry, name)?;
    let opts = Opts {
        unlink_only: keep_items,
        yes: false,
        accept,
        uninstall_hook: uninstall_hook.as_deref(),
    };
    preview_matched(paths, &registry, name, &matched, &opts)
}

/// The indices of the registry sources `name` selects.
fn matching_sources(registry: &Registry, name: &str) -> Result<Vec<usize>> {
    // CLI-28: a glob selector permits a multi-source match; every matching source
    // is unmelded. A non-glob selector keeps the exact/unambiguous-suffix
    // semantics of CLI-20 (an ambiguous suffix is still `AmbiguousSource`). A
    // malformed glob (`[bad`) reports `InvalidPattern` here rather than silently
    // matching nothing and surfacing as `SourceNotFound`.
    crate::resolve::validate_source_selector(name)?;
    let matched: Vec<usize> = if is_glob(name) {
        registry
            .sources
            .iter()
            .enumerate()
            .filter(|(_, s)| source_matches_glob(&s.name, name))
            .map(|(i, _)| i)
            .collect()
    } else {
        let exact: Vec<usize> = registry
            .sources
            .iter()
            .enumerate()
            .filter(|(_, s)| source_matches(&s.name, name))
            .map(|(i, _)| i)
            .collect();
        match exact.as_slice() {
            [] => return Err(registry.not_found(name)),
            [only] => vec![*only],
            many => {
                return Err(MindError::AmbiguousSource {
                    query: name.to_string(),
                    candidates: many
                        .iter()
                        .map(|i| registry.sources[*i].name.clone())
                        .collect(),
                });
            }
        }
    };

    if matched.is_empty() {
        return Err(registry.not_found(name));
    }
    Ok(matched)
}

/// One installed item in an unmeld preview.
#[derive(serde::Serialize)]
struct PreviewItem {
    key: String,
    store: String,
    links: Vec<String>,
}

/// One source an unmeld would remove.
#[derive(serde::Serialize)]
struct PreviewSource {
    source: String,
    items: Vec<PreviewItem>,
    clone: Option<String>,
}

/// The `--json` document of an unmeld preview.
// spec: CLI-153 CLI-264
#[derive(serde::Serialize)]
struct Preview<'a> {
    schema: u32,
    action: &'static str,
    target: &'a str,
    outcome: &'static str,
    sources: &'a [PreviewSource],
    hooks: Vec<crate::hook::consent::PreviewRow>,
    keep_items: bool,
}

/// `--dry-run`: report what removing `matched` (what `selector` named) would
/// do, removing nothing.
fn preview_matched(
    paths: &Paths,
    registry: &Registry,
    selector: &str,
    matched: &[usize],
    opts: &Opts<'_>,
) -> Result<()> {
    let out = crate::render::ctx();
    let manifest = Manifest::load(paths)?;
    let mut hooks = Vec::new();
    let mut rows: Vec<PreviewSource> = Vec::new();
    for source in matched.iter().map(|i| &registry.sources[*i]) {
        warn_unread_hooks(paths, source, opts.unlink_only);
        hooks.extend(unmeld_plan(
            paths,
            registry,
            &source.name,
            opts.unlink_only,
            opts.uninstall_hook,
            opts.accept,
        )?);
        let items = if opts.unlink_only {
            Vec::new()
        } else {
            manifest
                .items
                .values()
                .filter(|i| i.source == source.name)
                .map(|i| PreviewItem {
                    key: i.display_key(),
                    store: display_path(&paths.mind_home.join(&i.store)),
                    links: i.links.iter().map(|p| strip_ansi(p)).collect(),
                })
                .collect()
        };
        let dir = clone_dir_checked(paths, source)?;
        let clone = (!source.is_linked() && dir.exists()).then(|| display_path(&dir));
        rows.push(PreviewSource {
            source: strip_ansi(&source.name),
            items,
            clone,
        });
    }
    if out.json {
        let hook_rows = hooks.iter().map(|h| h.preview_row()).collect();
        return print_json(&Preview {
            schema: 1,
            action: "unmeld",
            target: match rows.as_slice() {
                [only] => &only.source,
                _ => selector,
            },
            outcome: "dry-run",
            sources: &rows,
            hooks: hook_rows,
            keep_items: opts.unlink_only,
        });
    }
    println!("Preview: unmeld would remove {} source(s):", rows.len());
    for row in &rows {
        println!("  {}", row.source);
        if let Some(clone) = &row.clone {
            println!("    clone: {clone}");
        }
        for item in &row.items {
            println!("    {} (store: {})", item.key, item.store);
            for link in &item.links {
                println!("      link: {link}");
            }
        }
    }
    if opts.unlink_only {
        println!("Installed items will be kept.");
    }
    if !hooks.is_empty() {
        print!("{}", crate::hook::consent::render(&hooks));
    }
    Ok(())
}

/// Confirm, then unmeld every source in `matched` (what `selector` named), one
/// at a time.
fn remove_matched(
    paths: &Paths,
    registry: Registry,
    selector: &str,
    matched: &[usize],
    opts: &Opts<'_>,
) -> Result<()> {
    let out = crate::render::ctx();
    // CLI-28: when a glob matches more than one source, list the matched sources
    // and confirm once before removing them (CLI-260, at source granularity).
    // `--yes` skips it; a non-TTY run without `--yes` refuses rather than
    // removing silently.
    if matched.len() > 1 && !opts.yes {
        // spec: LIFE-45 -- `--json` is always non-interactive (regardless of
        // whether stdin is a real TTY), so it never reaches the plan prompt
        // below: the check right after this block returns
        // `ConfirmationRequired` whenever `!is_tty() || out.json`, before the
        // prompt is ever called. The human-readable listing keeps its own
        // `!out.json` guard so it does not print ahead of a JSON error.
        if !out.json {
            println!("unmeld would remove {} source(s):", matched.len());
            for i in matched {
                // spec: DSC-95
                println!(
                    "  {} {}",
                    out.warn(),
                    strip_ansi(&registry.sources[*i].name)
                );
            }
        }
        // spec: LIFE-45 -- B1: `--json` is non-interactive (mirrors DEP-60).
        if !crate::hook::is_tty() || out.json {
            // spec: CLI-232
            return Err(MindError::ConfirmationRequired {
                action: json_confirmation_action(
                    format!("unmelding {} sources", matched.len()),
                    out.json,
                ),
            });
        }
    }
    // Before any confirmation, so the answer takes it into account.
    for i in matched {
        warn_unread_hooks(paths, &registry.sources[*i], opts.unlink_only);
    }
    if matched.len() > 1 {
        // spec: HOOK-186 -- one plan for every matched source's hooks: with the
        // removal confirmation, or hooks-only under `--yes` (a non-interactive
        // `--yes` run asks nothing here).
        let mut hooks = Vec::new();
        for i in matched {
            hooks.extend(unmeld_plan(
                paths,
                &registry,
                &registry.sources[*i].name,
                opts.unlink_only,
                opts.uninstall_hook,
                opts.accept,
            )?);
        }
        let items = (!opts.yes).then_some(PlanItems {
            question: "remove these source(s)?",
            always: true,
            default_yes: false,
            removal: true,
            listing: Vec::new(),
        });
        if ask_plan(paths, items, hooks)? != PlanOutcome::Proceed {
            println!("cancelled; nothing removed");
            return Ok(());
        }
    }

    // Removing a source mutates `registry.sources` indices, so resolve each
    // matched source by its name up front and unmeld them one at a time. When the
    // glob matched several sources we already confirmed above at source
    // granularity, so the per-source confirmation is suppressed (`yes`); a
    // single match gets its own (CLI-260).
    let multi = matched.len() > 1;
    let names: Vec<String> = matched
        .iter()
        .map(|i| registry.sources[*i].name.clone())
        .collect();
    drop(registry);
    let mut results = Vec::new();
    for source_name in names {
        results.extend(unmeld_one(
            paths,
            &source_name,
            opts.unlink_only,
            opts.yes || multi,
            opts.accept,
            opts.uninstall_hook,
        )?);
    }
    if !out.json {
        return Ok(());
    }
    if multi {
        return print_json(&ManyResult::new(selector, &results));
    }
    results.iter().try_for_each(print_json)
}

/// The `--json` document of an unmeld whose glob matched several sources: the
/// CLI-153 fields for the whole run, plus one row per source.
// spec: CLI-299
#[derive(serde::Serialize)]
struct ManyResult<'a> {
    schema: u8,
    action: &'static str,
    target: &'a str,
    outcome: &'static str,
    count: usize,
    sources: Vec<ManyRow<'a>>,
}

/// One source of a [`ManyResult`].
#[derive(serde::Serialize)]
struct ManyRow<'a> {
    source: &'a str,
    outcome: &'static str,
    count: usize,
}

impl<'a> ManyResult<'a> {
    fn new(selector: &'a str, results: &'a [MutationResult]) -> Self {
        let sources: Vec<ManyRow> = results
            .iter()
            .map(|r| ManyRow {
                source: &r.target,
                outcome: r.outcome,
                count: r.count.unwrap_or(0),
            })
            .collect();
        // One source left melded is what the caller has to know about.
        let outcome = sources
            .iter()
            .map(|r| r.outcome)
            .find(|o| *o == "aborted")
            .or(sources.first().map(|r| r.outcome))
            .unwrap_or("no-op");
        ManyResult {
            schema: 1,
            action: "unmeld",
            target: selector,
            outcome,
            count: sources.iter().map(|r| r.count).sum(),
            sources,
        }
    }
}

/// Tear down a single melded source by its full identity, the per-source body
/// shared by `unmeld` (CLI-21/CLI-22). It removes the source's installed items
/// (each via its file registry) before the source itself, preserving the HOOK-87
/// order (item uninstall hooks before the source's). It asks the removal
/// confirmation itself (CLI-260) unless `yes`, which the caller also sets after
/// confirming a multi-source glob once. Returns the CLI-153 result for the
/// caller to emit, or `None` when the user declined.
pub(super) fn unmeld_one(
    paths: &Paths,
    source_name: &str,
    unlink_only: bool,
    yes: bool,
    accept: crate::hook::Accept,
    uninstall_hook: Option<&str>,
) -> Result<Option<MutationResult>> {
    let registry = Registry::load(paths)?;
    let Some(idx) = registry.sources.iter().position(|s| s.name == source_name) else {
        return Err(MindError::SourceNotFound {
            name: source_name.to_string(),
            near: Vec::new(),
        });
    };

    // The items installed from this source (effective-name keys).
    let manifest = Manifest::load(paths)?;
    let item_keys: Vec<String> = manifest
        .items
        .values()
        .filter(|it| it.source == source_name)
        .map(|it| it.key().into())
        .collect();

    let hooks = unmeld_plan(
        paths,
        &registry,
        source_name,
        unlink_only,
        uninstall_hook,
        accept,
    )?;
    let opts = Opts {
        unlink_only,
        yes,
        accept,
        uninstall_hook,
    };
    if !confirm_one(paths, source_name, &item_keys, &opts, hooks)? {
        println!("cancelled; nothing removed");
        return Ok(None);
    }
    let teardown = Teardown {
        paths,
        registry,
        idx,
        name: source_name,
        opts,
    };
    if unlink_only {
        teardown.unlink(&item_keys)
    } else {
        teardown.remove(manifest, &item_keys)
    }
    .map(Some)
}

/// Ask the removal confirmation, with the hooks. Returns whether to proceed.
// spec: CLI-260 HOOK-186 -- every unmeld confirms before anything is removed or
// any uninstall hook runs, defaulting to no; `--yes` answers it (leaving a
// hooks-only plan), and a non-TTY or `--json` run without `--yes` refuses
// (CLI-259, LIFE-45).
fn confirm_one(
    paths: &Paths,
    source_name: &str,
    item_keys: &[String],
    opts: &Opts<'_>,
    hooks: Vec<crate::hook::consent::PlannedHook>,
) -> Result<bool> {
    if opts.yes {
        ask_plan(paths, None, hooks)?;
        return Ok(true);
    }
    let out = crate::render::ctx();
    // spec: DSC-95
    let source_name = strip_ansi(source_name);
    let removing = !opts.unlink_only && !item_keys.is_empty();
    if !out.json {
        if removing {
            println!(
                "unmelding {source_name} will remove {} installed item(s):",
                item_keys.len()
            );
            for k in item_keys {
                // spec: DSC-95
                println!("  {} {}", out.warn(), strip_ansi(k));
            }
        } else {
            println!("unmelding {source_name}");
        }
    }
    // spec: LIFE-45 -- B1: `--json` is non-interactive (mirrors DEP-60).
    if !crate::hook::is_tty() || out.json {
        // spec: CLI-232
        let action = if removing {
            format!(
                "unmelding {source_name} (removing {} items)",
                item_keys.len()
            )
        } else {
            format!("unmelding {source_name}")
        };
        return Err(MindError::ConfirmationRequired {
            action: json_confirmation_action(action, out.json),
        });
    }
    let question = if removing {
        "remove these item(s) and unmeld the source?"
    } else if opts.unlink_only && !item_keys.is_empty() {
        "unmeld the source and keep its items installed?"
    } else {
        "unmeld this source?"
    };
    let items = PlanItems {
        question,
        always: true,
        default_yes: false,
        removal: true,
        listing: Vec::new(),
    };
    Ok(ask_plan(paths, Some(items), hooks)? == PlanOutcome::Proceed)
}

/// A confirmed teardown of the source at `idx` in `registry`.
struct Teardown<'a> {
    paths: &'a Paths,
    registry: Registry,
    idx: usize,
    name: &'a str,
    opts: Opts<'a>,
}

impl Teardown<'_> {
    /// Run the source's uninstall hooks in its clone. Returns `false` when the
    /// user aborted at a hook prompt.
    fn run_source_hooks(&self) -> Result<bool> {
        run_uninstall_hooks(
            self.paths,
            &self.registry,
            self.idx,
            self.name,
            self.opts.uninstall_hook,
            self.opts.accept,
        )
    }

    /// Delete the registry entry, then the clone, so a source is never left
    /// registered without one. A clone that cannot be deleted is left with a
    /// warning.
    fn drop_source(&mut self) -> Result<()> {
        let dir = clone_dir_checked(self.paths, &self.registry.sources[self.idx])?;
        let source = self.registry.sources.remove(self.idx);
        self.registry.save(self.paths)?;
        // A local source's directory is the user's working tree -- never delete
        // it.
        if !source.is_linked()
            && let Err(e) = crate::paths::remove_tree(&dir)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            crate::render::warn(format!(
                "could not delete the clone {}: {e}; delete it yourself",
                display_path(&dir)
            ));
        }
        Ok(())
    }

    /// CLI-22: `--keep-items` removes only the source, leaving its items in
    /// place, and lists them with the command to remove them later. Uninstall
    /// hooks still run on this path (before the source is removed).
    fn unlink(mut self, item_keys: &[String]) -> Result<MutationResult> {
        let out = crate::render::ctx();
        let source_name = self.name;
        if !self.run_source_hooks()? {
            // User aborted the unmeld via the hook prompt; source stays.
            // spec: CLI-153 -- still one result document under `--json`.
            return Ok(MutationResult::new("unmeld", source_name, "aborted"));
        }
        self.drop_source()?;
        let mut result = MutationResult::new("unmeld", source_name, "unlinked");
        result.count = Some(item_keys.len());
        if out.json {
            return Ok(result);
        }
        // spec: DSC-95
        let shown = strip_ansi(source_name);
        if item_keys.is_empty() {
            println!("{} unmelded {shown}", out.ok());
        } else {
            println!(
                "{} unmelded {shown}; {} item(s) remain installed:",
                out.ok(),
                item_keys.len()
            );
            for k in item_keys {
                // spec: DSC-95 -- an item key embeds a source-controlled bare
                // name; sanitize before printing.
                println!("  {} {}", out.bullet(), strip_ansi(k));
            }
            // spec: CLI-225 -- `source_name` is source-influenced and lands
            // in a pasteable `mind forget` remedy, so it is shell-quoted
            // before printing rather than framed in bare single quotes.
            let quoted_ref = crate::sanitize::shell_quote(&format!("{source_name}#*"));
            println!("run `mind forget {quoted_ref}` to remove them");
        }
        Ok(result)
    }

    /// CLI-21: the default. Uninstall every item from this source, then remove
    /// it.
    // HOOK-87: teardown reverses install -- each item's uninstall hooks run
    // BEFORE the source's uninstall hooks. The end-to-end order is
    //   confirm (CLI-42) -> item.uninstall* -> source.uninstall -> remove.
    // The source stays in the registry through both hook phases so the clone
    // (and its catalog) remain available; it is removed only after both
    // succeed.
    fn remove(mut self, manifest: Manifest, item_keys: &[String]) -> Result<MutationResult> {
        let out = crate::render::ctx();
        let source_name = self.name;
        let accept = self.opts.accept;
        let forgotten = self.uninstall_items(manifest, item_keys)?;

        // spec: HOOK-192 -- the source's items hooks see the emptied set after
        // the items' own uninstall hooks and before the source's. Offered even
        // when this unmeld removed nothing: an earlier skipped run's removals
        // are still pending, and this is the hook's last chance to see them.
        crate::hook::items::offer(self.paths, source_name, "unmeld", accept, false)?;
        // `offer` saved its records through its own registry load; carry them
        // into this one, which the abort path below saves.
        if let Some(saved) = Registry::load(self.paths)?.find(source_name) {
            self.registry.sources[self.idx].items_hooks = saved.items_hooks.clone();
        }

        // HOOK-54/87: the source's uninstall hooks run AFTER every item has been
        // removed, still in the clone, before the clone and registry entry are
        // dropped. Non-TTY: skip with a note; `accept.uninstall` runs them
        // unattended. An abort or required-hook failure leaves the source
        // melded.
        if !self.run_source_hooks()? {
            // User aborted the source uninstall hook; source stays (items
            // already removed are kept removed, mirroring a partial teardown).
            self.registry.save(self.paths)?;
            // spec: CLI-153
            let mut result = MutationResult::new("unmeld", source_name, "aborted");
            result.count = Some(forgotten);
            return Ok(result);
        }

        self.drop_source()?;
        if !out.json {
            // spec: DSC-95
            println!(
                "{} unmelded {} ({forgotten} installed item(s) removed)",
                out.ok(),
                strip_ansi(source_name)
            );
        }
        let mut result = MutationResult::new("unmeld", source_name, "removed");
        result.count = Some(forgotten);
        Ok(result)
    }

    /// Uninstall the items, saving the manifest. Returns how many were removed.
    // HOOK-82: each removed item's uninstall hooks (when declared) run before
    // its files are removed. The clone still exists here, so its catalog
    // supplies the commands.
    fn uninstall_items(&self, mut manifest: Manifest, item_keys: &[String]) -> Result<usize> {
        let source = &self.registry.sources[self.idx];
        let mut item_catalog: Vec<CatalogItem> = Vec::new();
        let _ = catalog::scan_source(self.paths, source, &mut item_catalog);
        let commit = source.commit.clone().unwrap_or_default();
        let mut forgotten = 0;
        for key in item_keys {
            if let Some(item) = manifest.items.remove(key) {
                let uninstall_hooks: Vec<&crate::discovery::mindfile::ResolvedHook> =
                    item_catalog_match(&item_catalog, &item)
                        .map(|c| c.uninstall_hooks())
                        .unwrap_or_default();
                if let Err(e) = uninstall_item(
                    self.paths,
                    &item,
                    &uninstall_hooks,
                    &commit,
                    self.opts.accept,
                ) {
                    // A hook failed: persist what was removed and the surviving
                    // item, and stop (the source itself stays melded, mirroring
                    // HOOK-54).
                    manifest.items.insert(key.clone(), item);
                    manifest.save(self.paths)?;
                    self.registry.save(self.paths)?;
                    return Err(e);
                }
                forgotten += 1;
            }
        }
        manifest.save(self.paths)?;
        Ok(forgotten)
    }
}
