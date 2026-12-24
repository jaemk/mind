//! Installing a source's items by pattern or subset.

use super::*;

/// What a post-meld install pass did, for the caller's `--json` result
/// (CLI-156). In text mode the pass narrates as it goes and this stays empty.
#[derive(Debug, Default)]
pub(crate) struct InstallOutcome {
    /// Effective keys installed, closure items included (`--json` only).
    pub installed: Vec<String>,
    /// Under `--json` without `--yes`: the items left to install, counted
    /// without prompting. Zero otherwise.
    pub pending: usize,
}

impl InstallOutcome {
    fn installed(installed: Vec<String>) -> Self {
        InstallOutcome {
            installed,
            pending: 0,
        }
    }

    fn pending(pending: usize) -> Self {
        InstallOutcome {
            installed: Vec::new(),
            pending,
        }
    }
}

/// Run the post-meld auto-install flow (CLI-23) for one registered source by its
/// name: preview and prompt to install its items (`<source>#*`), or install
/// directly under `--yes`. Used for the top-level source and, via
/// `install_curated_sources`, for nested sources installed with `--recursive`
/// (DSC-55) or a curator `install = true` (DSC-58).
///
/// Under `--json` it installs silently (no `learn` document) and never
/// prompts: `--yes` installs and returns the keys, and without it the outcome
/// carries the pending count, so the caller folds both into ONE object
/// (CLI-156).
// spec: CLI-23 CLI-156
pub(crate) fn install_source_items(
    paths: &Paths,
    source_name: &str,
    flow: InstallFlow,
) -> Result<InstallOutcome> {
    let item_ref = format!("{source_name}#*");
    // spec: CLI-225 -- `item_ref` embeds the source-influenced `source_name`
    // and lands in pasteable `mind learn` remedies below, so it is
    // shell-quoted once here rather than framed in bare single quotes.
    let quoted_item_ref = crate::sanitize::shell_quote(&item_ref);

    // Resolve what would install (excludes already-installed items, DEP-23). A
    // source that offers nothing matching is an ItemNotFound here; treat it as
    // "nothing to install" rather than an error.
    let plan = match learn_preview(paths, &item_ref) {
        Ok(plan) => plan,
        Err(MindError::ItemNotFound { .. }) => return Ok(InstallOutcome::default()),
        Err(e) => return Err(e),
    };
    if plan.install_count == 0 {
        return Ok(InstallOutcome::default());
    }

    if json_mode() {
        return Ok(if flow.yes {
            InstallOutcome::installed(learn_collecting(paths, &item_ref, flow)?)
        } else {
            InstallOutcome::pending(plan.install_count)
        });
    }
    if flow.yes {
        learn(paths, &item_ref, false, flow)?;
        return Ok(InstallOutcome::default());
    }
    if !crate::hook::is_tty() {
        println!(
            "note: registered only, nothing installed (not a TTY); {source_name} has {} item(s) to install; run `mind learn {quoted_item_ref}` (or re-meld with --yes)",
            plan.install_count
        );
        return Ok(InstallOutcome::default());
    }

    // Interactive: show the install preview (the dry-run list), then the plan.
    learn(paths, &item_ref, true, flow)?;
    let question = format!("install these {} item(s) now?", plan.install_count);
    // spec: HOOK-180 -- the deferred source hooks and every item's hooks, asked
    // with the CLI-23 question.
    match ask_plan(
        paths,
        Some(PlanItems {
            question: &question,
            always: true,
            default_yes: true,
            removal: false,
            listing: Vec::new(),
        }),
        plan.hooks(paths, flow.accept)?,
    )? {
        PlanOutcome::Proceed => learn(paths, &item_ref, false, InstallFlow { yes: true, ..flow })?,
        PlanOutcome::Cancel => {
            println!("skipped; run `mind learn {quoted_item_ref}` to install later");
        }
        PlanOutcome::Abort => {}
    }
    Ok(InstallOutcome::default())
}

/// spec: CLI-236 -- `--learn` scopes the install to the melded source's own
/// items, so the curated chain (DSC-54/55/58) is not walked and an explicit
/// `--recursive` has nothing to act on. Name it rather than dropping it
/// silently, the same disclosure `remeld` gives an inapplicable flag (CLI-206).
/// Silent under `--json`, matching the neighbouring meld notes.
pub fn note_learn_ignores_recursive(recursive: bool) {
    if recursive && !json_mode() {
        println!(
            "note: --recursive ignored; --learn installs only the matching items of the source \
             being melded, and does not walk the sources it curates. Meld again without --learn \
             to install from them, or name them directly."
        );
    }
}

/// Parse one `--learn` value into the ref it selects by and, when it carries
/// glob metacharacters, its compiled pattern (CLI-236).
///
/// Pure syntax: no catalog is consulted, so `meld` can run this BEFORE cloning
/// and reject a malformed pattern without leaving a registered source behind.
pub(super) fn parse_learn_pattern(
    pattern: &str,
) -> Result<(crate::resolve::ItemRef, Option<glob::Pattern>)> {
    // spec: CLI-236
    let bad = |reason: &str| MindError::InvalidLearnPattern {
        pattern: strip_ansi(pattern),
        reason: reason.to_string(),
    };
    if pattern.trim().is_empty() {
        return Err(bad("it is empty"));
    }
    if pattern.contains('#') {
        return Err(bad(
            "it selects within the source being melded, so pass just an item name or glob \
             (e.g. 'review', 'skill:*'), not a source-qualified ref",
        ));
    }
    let parsed = crate::resolve::parse_item_ref(pattern)
        .map_err(|_| bad("it is not a valid item name, 'kind:name', or glob"))?;
    // A malformed glob must say so rather than silently degrading to an exact
    // match that then reports "matches no item", which reads as a typo in the
    // NAME rather than in the pattern syntax.
    let matcher = if crate::resolve::is_glob(&parsed.name) {
        Some(
            glob::Pattern::new(&parsed.name)
                .map_err(|e| bad(&format!("it is not a valid glob ({e})")))?,
        )
    } else {
        None
    };
    Ok((parsed, matcher))
}

/// spec: CLI-236 -- validate every `--learn` value's syntax up front, so a
/// typo'd pattern fails before `meld` clones and registers the source rather
/// than after (the clap layer cannot do this: the check is not a value parse
/// but a small grammar of its own).
pub fn validate_learn_patterns(patterns: &[String]) -> Result<()> {
    for pattern in patterns {
        parse_learn_pattern(pattern)?;
    }
    Ok(())
}

/// Resolve every `--learn` pattern against the source's own catalog and return
/// the EXACT identity of each matched item, in first-seen order, deduped
/// (CLI-236).
///
/// Matching accepts the item's BARE name as well as its effective (prefixed)
/// name. At meld time the consumer has not necessarily seen the source's
/// declared `[source].namespace` yet -- CLI-24 may prompt for it inside this very
/// command -- so requiring the effective name would make `--learn review` fail
/// on exactly the first-run case the flag exists for. Within one source the two
/// readings cannot disagree about which item is meant.
///
/// Each match is returned as a [`LearnTarget`] (source identity plus effective
/// key), not as a ref string: the install that consumes it resolves by
/// identity, so a name carrying `*`, `?`, `[` or `#` is never re-read as a
/// pattern or re-split into the wrong source.
pub(in crate::commands) fn learn_pattern_targets(
    items: &[CatalogItem],
    source_name: &str,
    pattern: &str,
) -> Result<Vec<LearnTarget>> {
    // spec: CLI-236
    let (parsed, matcher) = parse_learn_pattern(pattern)?;
    let hit = |it: &CatalogItem| -> bool {
        if !parsed.kind.is_none_or(|k| it.kind == k) {
            return false;
        }
        match &matcher {
            Some(p) => p.matches(&it.effective_name()) || p.matches(&it.name),
            None => it.effective_name() == parsed.name || it.name == parsed.name,
        }
    };
    let mut targets: Vec<LearnTarget> = Vec::new();
    for it in items
        .iter()
        .filter(|it| it.source == source_name && hit(it))
    {
        // `key()` is `kind:effective_name`: exact, kind-qualified, and the same
        // identity `learn` and the manifest are keyed by.
        let t = LearnTarget {
            source: source_name.to_string(),
            key: it.key().as_str().to_string(),
        };
        if !targets.contains(&t) {
            targets.push(t);
        }
    }
    if targets.is_empty() {
        return Err(MindError::LearnPatternNoMatch {
            pattern: strip_ansi(pattern),
            source_name: strip_ansi(source_name),
        });
    }
    Ok(targets)
}

/// Resolve all `--learn` patterns for one source into a deduped target list,
/// and the subset of those targets not installed yet (CLI-236, DEP-23).
pub(in crate::commands) fn learn_targets(
    paths: &Paths,
    source_name: &str,
    patterns: &[String],
) -> Result<(Vec<LearnTarget>, Vec<LearnTarget>)> {
    let registry = Registry::load(paths)?;
    let items = match registry.find(source_name) {
        Some(source) => catalog::scan(paths, &single(source))?,
        None => Vec::new(),
    };
    let mut targets: Vec<LearnTarget> = Vec::new();
    for pattern in patterns {
        for t in learn_pattern_targets(&items, source_name, pattern)? {
            if !targets.contains(&t) {
                targets.push(t);
            }
        }
    }
    let manifest = Manifest::load(paths)?;
    let fresh: Vec<LearnTarget> = targets
        .iter()
        .filter(|t| !manifest.items.contains_key(&t.key))
        .cloned()
        .collect();
    Ok((targets, fresh))
}

/// Install only the items of a just-melded source matching the `--learn`
/// patterns (CLI-236), in place of the CLI-23 install-all offer. Each matched
/// item runs through the ordinary `learn` path, so its dependency closure
/// (DEP-30/31) and the collision checks (CLI-33) apply unchanged; the
/// preview-and-prompt gate around the batch is the CLI-23 meld gate, as for the
/// install-all offer it replaces.
///
/// Unlike that offer, a pattern matching nothing in the source is an error: the
/// user named it explicitly, so a typo must not pass as "nothing to install".
///
/// Under `--json` it is silent like [`install_source_items`]. The pending count
/// is the UNION of the matched items and their closures, not the sum over
/// patterns: without `--yes` nothing installs between patterns, so summing
/// would double-count an item two patterns both match, or a dependency shared
/// by two of them.
// spec: CLI-236 CLI-156
pub(crate) fn install_source_items_matching(
    paths: &Paths,
    source_name: &str,
    patterns: &[String],
    flow: InstallFlow,
) -> Result<InstallOutcome> {
    let (matched, fresh) = learn_targets(paths, source_name, patterns)?;
    let json = json_mode();
    if fresh.is_empty() {
        // Every match is already installed (CLI-157), reported once for the
        // batch rather than once per pattern.
        if !json {
            println!(
                "already installed; nothing to do ({} item(s))",
                matched.len()
            );
        }
        return Ok(InstallOutcome::default());
    }
    if json {
        if flow.yes {
            let mut installed: Vec<String> = Vec::new();
            for target in &fresh {
                installed.extend(learn_collecting_exact(paths, target, flow)?);
            }
            return Ok(InstallOutcome::installed(installed));
        }
        // Union each matched item's closure so a shared dependency counts once.
        let mut pending: BTreeSet<String> = BTreeSet::new();
        for target in &fresh {
            pending.extend(learn_plan(paths, Selection::Exact(target))?.keys);
        }
        return Ok(InstallOutcome::pending(pending.len()));
    }
    // spec: CLI-225 -- each printed target embeds the source-influenced source
    // name and an item name, and lands in a pasteable `mind learn` remedy, so
    // it is sanitized (by `LearnTarget::display`, half by half per DSC-95) and
    // shell-quoted before printing.
    //
    // spec: CLI-236 -- `learn` takes exactly ONE positional (CLI-30), so a
    // space-joined list of refs is not a command: clap rejects it with
    // "unexpected argument". The fallback is a `&&`-joined SEQUENCE of
    // `mind learn` calls, which runs verbatim for one match or many, and which
    // stops at the first failure rather than continuing past it.
    let quoted = fresh
        .iter()
        .map(|t| format!("mind learn {}", crate::sanitize::shell_quote(&t.display())))
        .collect::<Vec<_>>()
        .join(" && ");
    let install_all = |flow: InstallFlow| -> Result<()> {
        for target in &fresh {
            learn_exact(paths, target, false, flow)?;
        }
        Ok(())
    };
    if flow.yes {
        install_all(flow)?;
        return Ok(InstallOutcome::default());
    }
    if !crate::hook::is_tty() {
        println!(
            "note: registered only, nothing installed (not a TTY); {} item(s) match --learn; \
             run `{quoted}` (or re-meld with --yes)",
            fresh.len(),
        );
        return Ok(InstallOutcome::default());
    }
    // Interactive: preview the whole batch (the dry-run list, dependency
    // closures included), then the plan, asked once.
    for target in &fresh {
        learn_exact(paths, target, true, flow)?;
    }
    let targets: Vec<&LearnTarget> = fresh.iter().collect();
    let hooks = union_plan_hooks(paths, &learn_plans(paths, &targets)?, flow.accept)?;
    let question = format!("install these {} item(s) now?", fresh.len());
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
        hooks,
    )? {
        PlanOutcome::Proceed => install_all(InstallFlow { yes: true, ..flow })?,
        PlanOutcome::Cancel => println!("skipped; run `{quoted}` to install later"),
        PlanOutcome::Abort => {}
    }
    Ok(InstallOutcome::default())
}

/// Run the post-meld install flow (CLI-23) for a named subset of a registered
/// source's items (DSC-62). Only the items named by `bare_refs` (bare `kind:name`
/// strings in source truth) are offered; the source's other items remain
/// registered and available. The same preview-and-prompt path as
/// `install_source_items` is used, so `--yes` and `--register-only` behave
/// identically (CLI-23). An empty `bare_refs` slice installs nothing. Under
/// `--json` it is silent like [`install_source_items`].
pub(crate) fn install_source_items_subset(
    paths: &Paths,
    source_name: &str,
    bare_refs: &[String],
    flow: InstallFlow,
) -> Result<InstallOutcome> {
    if bare_refs.is_empty() {
        return Ok(InstallOutcome::default());
    }

    // Scan only the named source to get its items.
    let registry = Registry::load(paths)?;
    let Some(source) = registry.find(source_name) else {
        return Ok(InstallOutcome::default());
    };
    let source_items = catalog::scan(paths, &single(source))?;

    // Filter to only the listed bare refs.
    let subset: Vec<&CatalogItem> = select_by_bare_refs(&source_items, bare_refs);
    if subset.is_empty() {
        return Ok(InstallOutcome::default());
    }

    // Build a manifest of already-installed keys to exclude them (DEP-23).
    let manifest = crate::manifest::Manifest::load(paths)?;
    let installed_keys: std::collections::HashSet<String> =
        manifest.items.keys().cloned().collect();

    // Filter to not-yet-installed items only.
    let to_install: Vec<&CatalogItem> = subset
        .into_iter()
        .filter(|it| !installed_keys.contains(it.key().as_str()))
        .collect();

    if to_install.is_empty() {
        return Ok(InstallOutcome::default());
    }

    // Build a ref string that installs exactly the subset. We install each
    // item individually using the source-qualified effective name, reusing the
    // same preview-and-prompt gate that `install_source_items` uses.
    //
    // Collect effective names so the prompt message is accurate.
    let count = to_install.len();
    let refs: Vec<String> = to_install
        .iter()
        .map(|it| format!("{source_name}#{}", it.key().as_str()))
        .collect();

    if json_mode() {
        if !flow.yes {
            return Ok(InstallOutcome::pending(count));
        }
        let mut installed: Vec<String> = Vec::new();
        for item_ref in &refs {
            installed.extend(learn_collecting(paths, item_ref, flow)?);
        }
        return Ok(InstallOutcome::installed(installed));
    }

    if flow.yes {
        for item_ref in &refs {
            learn(paths, item_ref, false, flow)?;
        }
        return Ok(InstallOutcome::default());
    }

    if !crate::hook::is_tty() {
        // spec: CLI-225 -- each candidate ref embeds `source_name` and an
        // item name from `it.key()`, neither restricted against shell
        // metacharacters, and lands in a pasteable `mind learn` remedy, so it
        // is shell-quoted before printing rather than framed in bare single
        // quotes.
        // spec: DSC-95 -- `shell_quote` neutralizes shell metacharacters only;
        // it does not strip an ANSI escape, which can still ride out inside
        // the single quotes it wraps `ref_str` in. Sanitize first, then
        // shell-quote the already-sanitized string.
        let ref_str = if refs.len() == 1 {
            strip_ansi(&refs[0])
        } else {
            format!("{source_name}#*")
        };
        let quoted_ref = crate::sanitize::shell_quote(&ref_str);
        println!(
            "note: registered only, nothing installed (not a TTY); {source_name} has {count} item(s) to install; run `mind learn {quoted_ref}` (or re-meld with --yes)"
        );
        return Ok(InstallOutcome::default());
    }

    // Interactive: preview, then the plan.
    let mut plans = Vec::new();
    for item_ref in &refs {
        learn(paths, item_ref, true, flow)?;
        plans.push(learn_preview(paths, item_ref)?);
    }
    let question = format!("install these {count} item(s) now?");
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
        union_plan_hooks(paths, &plans, flow.accept)?,
    )? {
        PlanOutcome::Proceed => {
            for item_ref in &refs {
                learn(paths, item_ref, false, InstallFlow { yes: true, ..flow })?;
            }
        }
        PlanOutcome::Cancel => {
            // spec: CLI-225 -- same rationale as above: shell-quote before
            // printing.
            let quoted_ref = crate::sanitize::shell_quote(&format!("{source_name}#*"));
            println!("skipped; run `mind learn {quoted_ref}` to install later");
        }
        PlanOutcome::Abort => {}
    }
    Ok(InstallOutcome::default())
}

// ----- Install profiles (spec/profiles.md) -----
