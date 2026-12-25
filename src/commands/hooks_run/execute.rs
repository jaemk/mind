//! Running a source's or item's hooks on demand.

use super::*;

/// Resolve a `hooks run`/`hooks list` target string, preferring an exact match
/// against a registered source identity over [`parse_hook_target`]'s `#`-split
/// heuristic (C11).
///
/// An item-link instance's own source identity carries a `#<path>` suffix
/// (LNK-4), so the exact identity string contains `#` and would otherwise
/// parse as an item ref that matches nothing (`NotInstalled`), leaving the
/// instance's source-level hooks unreachable by name. When `target` (trimmed)
/// equals some registered source's `name` exactly, it is read as a source
/// target regardless of the `#` it carries -- UNLESS that same string, read as
/// an ordinary `<source>#<item>` ref, also names an installed item (e.g. a
/// link instance whose skill sits at a single top-level path segment, so its
/// identity `host/owner/repo#foo` is spelled identically to item `foo` in
/// source `host/owner/repo`). That is a genuine ambiguity -- which reading is
/// meant depends on registry state the caller cannot see -- so it is reported
/// as [`MindError::AmbiguousHookTarget`] rather than silently picking one
/// side. Two escapes disambiguate explicitly and always take priority over
/// both the exact-match check and the ambiguity check:
/// - A leading `source:` prefix always forces the source reading (e.g.
///   `source:host/owner/repo#foo`), stripped before the rest of resolution.
/// - A kind-qualified item ref (`<source>#<kind>:<name>`, e.g.
///   `host/owner/repo#skill:foo`) never equals a registered source's exact
///   identity (identities carry no `kind:` segment), so it always falls
///   through to [`parse_hook_target`] and resolves as that item.
///
/// Any other string -- including a plain `source#item` that does not name a
/// registered source, and the triple-`#` `<link-identity>#<item>` form for an
/// item inside a link instance -- falls back to [`parse_hook_target`] unchanged.
// spec: HOOK-105
pub(super) fn resolve_hook_target(paths: &Paths, target: &str) -> Result<HookTarget> {
    let trimmed = target.trim();

    // spec: HOOK-105 -- the explicit source-targeting escape: skip both the
    // exact-match and ambiguity checks entirely.
    if let Some(rest) = trimmed.strip_prefix("source:") {
        return Ok(HookTarget::Source(rest.trim().to_string()));
    }

    let registry = Registry::load(paths)?;
    let source_match = registry.sources.iter().any(|s| s.name == trimmed);

    // spec: HOOK-105 -- only a `#`-carrying string can collide with the
    // item-ref reading; a target with no `#` is unambiguously a source
    // selector under the CLI-194 heuristic and is never read as an item here.
    if source_match
        && trimmed.contains('#')
        && let Ok(item_ref) = parse_item_ref(trimmed)
    {
        let manifest = Manifest::load(paths)?;
        let matches = select_installed(&manifest.items, &item_ref);
        if !matches.is_empty() {
            // spec: DSC-95 -- `it.source`/`it.name` are attacker-controlled (a
            // source name or a `[[items]] name`); sanitize each field BEFORE
            // composing, never the composed string (an unterminated OSC in one
            // field would otherwise swallow the fields appended after it).
            let item_forms: Vec<String> = matches
                .iter()
                .map(|it| {
                    format!(
                        "{}#{}:{}",
                        strip_ansi(&it.source),
                        it.kind.as_str(),
                        strip_ansi(&it.name)
                    )
                })
                .collect();
            return Err(MindError::AmbiguousHookTarget {
                target: trimmed.to_string(),
                item_forms,
            });
        }
    }

    if source_match {
        return Ok(HookTarget::Source(trimmed.to_string()));
    }
    parse_hook_target(target)
}

/// Refuse, before any hook runs, a target that includes a source the managed
/// policy's locked allowlist no longer permits, as `learn`, `sync`, and
/// `upgrade` leave such a source alone (an uninstall hook may still run), or
/// one whose hooks the policy forbids. A target that matches nothing passes:
/// the run reports it.
// spec: POL-72 POL-12 POL-78
pub(super) fn refuse_by_policy(
    paths: &Paths,
    target: &HookTarget,
    event: HookEventArg,
) -> Result<()> {
    let Some(policy) = paths.settings().policy()? else {
        return Ok(());
    };
    let locked = policy.lock() && event != HookEventArg::Uninstall;
    let registry = Registry::load(paths)?;
    let sources: Vec<String> = match target {
        HookTarget::Source(selector) => registry
            .sources
            .iter()
            .filter(|s| source_matches_glob(&s.name, selector))
            .map(|s| s.name.clone())
            .collect(),
        HookTarget::Item(item_ref) => select_installed(&Manifest::load(paths)?.items, item_ref)
            .iter()
            .map(|it| it.source.clone())
            .collect(),
    };
    for source in sources {
        let identity = crate::commands::policy_identity(&registry, &source);
        if locked && !policy.allow_matches(&identity) {
            return Err(crate::commands::shared::refuse_not_allowed(paths, identity));
        }
        let registered = registry.find(&source).map(Source::base_identity);
        if policy.hook_ruling(registered.as_deref()) == crate::hook::Ruling::Forbid {
            return Err(refuse_forbidden(paths, identity));
        }
    }
    Ok(())
}

/// The refusal of hooks the managed policy forbids, with the policy file named
/// on stderr.
// spec: POL-78 POL-37
fn refuse_forbidden(paths: &Paths, identity: String) -> MindError {
    crate::commands::shared::hint_policy_path(paths);
    MindError::HooksForbidden { identity }
}

/// The source that supplies a hook the policy forbids. A run refuses a source
/// whose own hooks are forbidden before it starts, so what is left to forbid is
/// a curator's.
fn forbidden_supplier(source: &Source) -> String {
    source
        .curated_by
        .clone()
        .unwrap_or_else(|| source.name.clone())
}

/// Refuse, before any hook runs, a source target that includes a source whose
/// `mind.toml` cannot be read: its hooks are unknown, not absent. An item
/// target scans its source, which reports the same error.
// spec: HOOK-204
pub(super) fn refuse_unreadable(paths: &Paths, target: &HookTarget) -> Result<()> {
    if let HookTarget::Source(selector) = target {
        for source in &Registry::load(paths)?.sources {
            if source_matches_glob(&source.name, selector) {
                crate::discovery::catalog::check_mindfile(paths, source)?;
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Source-level hook runner (HOOK-101)
// ---------------------------------------------------------------------------

/// What the hooks of one source share while `hooks run` offers them.
struct SourceCtx<'a> {
    paths: &'a Paths,
    /// The source's index in the registry.
    idx: usize,
    source_name: String,
    pin_desc: String,
    commit: String,
    current: Option<String>,
    clone_dir: std::path::PathBuf,
    clone_path: String,
    browse_url: Option<String>,
    override_cmd: Option<String>,
    replaced: Vec<String>,
    /// The commands a curator supplies for this event.
    curated: Vec<String>,
    gate: crate::hook::Gate,
    hook_event: HookEvent,
    event_name: &'static str,
    accept: crate::hook::Accept,
}

/// The HOOK-107 accounting of a `hooks run`, plus whether the registry needs
/// saving.
#[derive(Default)]
struct SourceProgress {
    existed: usize,
    ran: usize,
    skipped_for_consent: usize,
    /// The supplier of a hook the managed policy forbids (POL-78).
    forbidden: Option<String>,
    dirty: bool,
    /// HOOK-106 HOOK-107: every source that contributed at least one
    /// considered hook, for the HooksNotRun remedy (paste-able only when this
    /// holds exactly one entry; see `hooks_not_run_message`).
    contributors: Vec<String>,
}

/// The indices of the registered sources `selector` matches.
fn matching_source_indices(registry: &Registry, selector: &str) -> Result<Vec<usize>> {
    let indices: Vec<usize> = registry
        .sources
        .iter()
        .enumerate()
        .filter(|(_, s)| source_matches_glob(&s.name, selector))
        .map(|(i, _)| i)
        .collect();
    if indices.is_empty() {
        return Err(registry.not_found(selector));
    }
    Ok(indices)
}

/// A source's resolved hooks with the consumer's recorded override applied for
/// `hook_event`, the commands the override replaced, and the override command.
///
/// spec: HOOK-111 HOOK-56 -- the override replaces the declared install hooks,
/// and the declared update hooks when there are any, exactly as `upgrade`
/// applies it.
fn resolve_source_hooks(
    source: &crate::source::Source,
    clone_dir: &std::path::Path,
    hook_event: HookEvent,
) -> Result<(Vec<ResolvedHook>, Vec<String>, Option<String>)> {
    let resolved = crate::commands::hooks::source_hooks(source, clone_dir)?;
    let override_cmd = source.override_command().map(str::to_string);
    let (resolved, replaced) = match (&override_cmd, hook_event) {
        (Some(cmd), HookEvent::Install) => {
            crate::hook::apply_hook_override(resolved, Some(cmd), hook_event)
        }
        (Some(cmd), HookEvent::Update) if resolved.iter().any(|h| h.event == HookEvent::Update) => {
            crate::hook::apply_hook_override(resolved, Some(cmd), hook_event)
        }
        _ => (resolved, None),
    };
    Ok((resolved, replaced.unwrap_or_default(), override_cmd))
}

/// Disclose one source hook, ask for consent, and run, skip, or abort it,
/// recording the outcome on the registry.
fn offer_source_hook(
    ctx: &SourceCtx<'_>,
    registry: &mut Registry,
    h: &ResolvedHook,
    progress: &mut SourceProgress,
) -> Result<()> {
    let paths = ctx.paths;
    let source_name = &ctx.source_name;
    let current = &ctx.current;
    let event_name = ctx.event_name;
    let hook_event = ctx.hook_event;

    // spec: HOOK-111 -- only the override itself replaced anything.
    let is_override = ctx.override_cmd.as_deref() == Some(h.run.as_str());
    let replaced_here: &[String] = if is_override { &ctx.replaced } else { &[] };
    let disclosure = crate::hook::hook_disclosure_text(&crate::hook::HookDisclosure {
        label: h.label(),
        event: h.event.as_str(),
        optional: h.optional,
        identity: source_name,
        pin_desc: &ctx.pin_desc,
        commit: &ctx.commit,
        clone_path: &ctx.clone_path,
        command: &h.run,
        declared_override: (!replaced_here.is_empty())
            .then(|| replaced_here.join("; "))
            .as_deref(),
        browse_url: ctx.browse_url.as_deref(),
    });

    let site = crate::hook::log::Site {
        item: None,
        commit: current.as_deref(),
        replaced: replaced_here,
    };
    // `hooks run` is outside the unified plan (HOOK-180): no plan ever
    // lists these, so each is prompted on its own (HOOK-185).
    let key = crate::hook::consent::HookKey::source_hook(source_name, h.event.as_str(), &h.run);
    let curated = !is_override && ctx.curated.contains(&h.run);
    let consent = ctx.gate.consent(ctx.accept.event(h.event), curated);
    match crate::hook::decide(&key, &disclosure, h.optional, consent)? {
        crate::hook::HookAct::Run => {
            progress.ran += 1;
            // Unlike the `note:`-prefixed lines around it this is a
            // progress announcement, so it stays a `println!`: stdout in
            // text mode, unreachable from `--json` stdout because the
            // run's fd 1 points at stderr (main.rs's `json_stdout`).
            // Same for install.rs's `running build hook for ...` and
            // commands/hooks.rs's `running install hook '...' for ...`. See
            // `tests/cli/hooks_run.rs::hooks_run_running_hook_note_is_one_document`.
            // spec: CLI-217
            println!(
                "running {event_name} hook '{}' for {}",
                strip_ansi(h.label()),
                strip_ansi(source_name)
            );
            // spec: HOOK-53 -- a non-zero exit is a hard stop; propagate
            // the error after saving whatever was recorded so far.
            // spec: HOOK-141 -- `hooks run` sees the recorded set.
            let hook_env = crate::commands::source_hook_env(&registry.sources[ctx.idx], ctx.gate);
            if let Err(e) = crate::hook::run_hook(
                &h.run,
                &ctx.clone_dir,
                source_name,
                event_name,
                h.label(),
                &hook_env,
                site,
            ) {
                if progress.dirty {
                    let _ = registry.save(paths);
                }
                return Err(e);
            }
            // spec: HOOK-101 HOOK-124 -- record the run-commit for
            // install and update hooks, under this event's key.
            if let Some(rec_event) = recorded_event(hook_event) {
                record_install_hook(
                    &mut registry.sources[ctx.idx],
                    &h.run,
                    rec_event,
                    current.clone(),
                );
                progress.dirty = true;
            }
        }
        crate::hook::HookAct::Skip => {
            // spec: HOOK-160
            crate::hook::log::not_run(source_name, site, event_name, h.label(), &h.run);
            // spec: HOOK-106 -- when the skip was for want of consent (a
            // non-TTY run), name the cause and print the exact,
            // copy-pasteable command to re-run it unattended, instead of
            // a bare note that says nothing about why or what to do.
            if !crate::hook::is_tty() {
                progress.skipped_for_consent += 1;
                // The remedy re-selects the event that was run:
                // `--event` defaults to `install`, so an uninstall
                // skip whose remedy omitted it would silently suggest
                // running different code.
                // spec: CLI-217 HOOK-106
                crate::render::note(source_skip_note(event_name, h.label(), source_name));
            } else {
                // spec: CLI-217, DSC-95 -- the label and the identity are
                // both source-controlled and `render::note` does not
                // sanitize, so strip each field before composing.
                crate::render::note(format!(
                    "note: skipped {event_name} hook '{}' for {}",
                    strip_ansi(h.label()),
                    strip_ansi(source_name)
                ));
            }
            // spec: HOOK-101 -- even a skipped install (or update)
            // hook is recorded (with ran_at = None) so repeat runs know
            // it was offered.
            if let Some(rec_event) = recorded_event(hook_event) {
                record_install_hook(&mut registry.sources[ctx.idx], &h.run, rec_event, None);
                progress.dirty = true;
            }
        }
        crate::hook::HookAct::Forbid => {
            crate::hook::log::forbidden(source_name, site, event_name, h.label(), &h.run);
            crate::render::note(crate::hook::forbidden_note(
                &format!("{event_name} hook '{}'", strip_ansi(h.label())),
                source_name,
            ));
            progress.forbidden = Some(forbidden_supplier(&registry.sources[ctx.idx]));
            if let Some(rec_event) = recorded_event(hook_event) {
                record_install_hook(&mut registry.sources[ctx.idx], &h.run, rec_event, None);
                progress.dirty = true;
            }
        }
        crate::hook::HookAct::Abort => {
            crate::hook::log::aborted(source_name, site, event_name, h.label(), &h.run);
            // spec: HOOK-100 -- a required hook's abort is a non-zero exit.
            if progress.dirty {
                let _ = registry.save(paths);
            }
            return Err(MindError::HookAborted {
                label: h.label().to_string(),
            });
        }
    }
    Ok(())
}

/// Offer one source's hooks for `event`, updating `progress`.
fn run_one_source_hooks(
    paths: &Paths,
    registry: &mut Registry,
    idx: usize,
    event: HookEventArg,
    force: bool,
    accept: crate::hook::Accept,
    progress: &mut SourceProgress,
) -> Result<()> {
    let source = &registry.sources[idx];
    let clone_dir = source.clone_dir(paths);

    let hook_event = match event {
        HookEventArg::Install => HookEvent::Install,
        // spec: HOOK-126 -- an update run selects the update hooks and is
        // otherwise identical to an install run (pending filter, recording).
        HookEventArg::Update => HookEvent::Update,
        HookEventArg::Uninstall => HookEvent::Uninstall,
        HookEventArg::Build => unreachable!("caller guards build for source targets"),
        HookEventArg::Items => unreachable!("items runs through run_items_hooks"),
    };
    let event_name = event_label(event);

    let (resolved, replaced, override_cmd) = resolve_source_hooks(source, &clone_dir, hook_event)?;
    let hooks: Vec<&ResolvedHook> = resolved.iter().filter(|h| h.event == hook_event).collect();

    if hooks.is_empty() {
        // spec: CLI-217, DSC-95 -- `source.name` is source-influenced.
        crate::render::note(format!(
            "note: no {event_name} hooks declared for source {}",
            strip_ansi(&source.name)
        ));
        return Ok(());
    }

    let commit = source.commit.clone().unwrap_or_default();
    let curated = crate::commands::hooks::curated_source_hooks(source, &clone_dir)
        .into_iter()
        .filter(|h| h.event == hook_event)
        .map(|h| h.run)
        .collect();
    let ctx = SourceCtx {
        paths,
        idx,
        source_name: source.name.clone(),
        pin_desc: pin_description(&source.pin),
        current: source.commit.clone(),
        clone_path: clone_dir.display().to_string(),
        browse_url: source.browse_url(&commit),
        commit,
        clone_dir,
        override_cmd,
        replaced,
        curated,
        gate: crate::hook::Gates::load(paths, registry)?.source(source),
        hook_event,
        event_name,
        accept,
    };
    let mut source_contributed = false;
    // spec: HOOK-126 -- hooks the pending filter held back (each of which
    // really ran at this commit; a HOOK-121 baseline does not filter here),
    // so a run that considered nothing can say WHY instead of exiting 0 in
    // silence.
    let mut settled: Vec<String> = Vec::new();

    for h in &hooks {
        // spec: HOOK-101 -- for a recorded event (install or update), skip
        // hooks already run at the current commit unless --force overrides.
        if let Some(rec_event) = recorded_event(hook_event)
            && !force
            && hook_already_ran(
                &registry.sources[idx],
                &h.run,
                rec_event,
                ctx.current.as_deref(),
            )
        {
            settled.push(strip_ansi(h.label()));
            continue;
        }
        progress.existed += 1;
        source_contributed = true;
        offer_source_hook(&ctx, registry, h, progress)?;
    }
    if source_contributed {
        progress.contributors.push(ctx.source_name.clone());
    } else if !settled.is_empty() {
        // spec: HOOK-126 CLI-217 -- every declared hook was held back by the
        // pending filter. Without this the run exits 0 having done nothing
        // and said nothing, which reads exactly like "this source has no
        // hooks". Name the commit they are settled at and the way to run
        // them anyway.
        crate::render::note(nothing_pending_note(
            event_name,
            &settled,
            &ctx.source_name,
            ctx.current.as_deref(),
        ));
    }
    Ok(())
}

/// Run a source's hooks for the given event (`install`, `update`, or
/// `uninstall`; `build` is an item-only event and is refused by the caller).
/// Returns the HOOK-107 tally on success (CLI-222).
// spec: HOOK-101 HOOK-126
pub(super) fn run_source_hooks(
    paths: &Paths,
    selector: &str,
    event: HookEventArg,
    force: bool,
    accept: crate::hook::Accept,
) -> Result<HookTally> {
    if event == HookEventArg::Items {
        return run_items_hooks(paths, selector, force, accept);
    }
    let mut registry = Registry::load(paths)?;
    let indices = matching_source_indices(&registry, selector)?;

    // spec: HOOK-107 -- count hooks that existed (were actually considered: not
    // already-up-to-date and not "no hooks declared"), how many of those ran,
    // and how many were skipped specifically for want of consent (a non-TTY
    // run, not an interactive decline). A `hooks run` that had work to do but
    // could not get consent for any of it is reported as an error rather than
    // a silent exit 0 (U43).
    let mut progress = SourceProgress::default();
    for idx in indices {
        run_one_source_hooks(
            paths,
            &mut registry,
            idx,
            event,
            force,
            accept,
            &mut progress,
        )?;
    }

    if progress.dirty {
        registry.save(paths)?;
    }

    // spec: HOOK-107 -- there was work to do, and none of it could get consent
    // (every hook that existed was skipped for want of a terminal). A run with
    // nothing to do (no hooks declared, or every install hook already ran at
    // the current commit) stays exit 0; only this specific "had work, no
    // consent available" case is an error.
    if progress.existed > 0 && progress.ran == 0 && progress.skipped_for_consent > 0 {
        return Err(MindError::HooksNotRun {
            target: selector.to_string(),
            event: event_label(event).to_string(),
            skipped: progress.skipped_for_consent,
            resolved: progress.contributors,
        });
    }
    // spec: POL-78
    if progress.ran == 0
        && let Some(identity) = progress.forbidden
    {
        return Err(refuse_forbidden(paths, identity));
    }

    Ok(HookTally {
        existed: progress.existed,
        ran: progress.ran,
        skipped_for_consent: progress.skipped_for_consent,
    })
}

/// `hooks run <source> --event items` (HOOK-196): offer each matched source's
/// pending items hooks, or every one under `--force`, with `command` set to
/// `hooks run`. The HOOK-107 accounting applies as for the other events.
// spec: HOOK-196
pub(super) fn run_items_hooks(
    paths: &Paths,
    selector: &str,
    force: bool,
    accept: crate::hook::Accept,
) -> Result<HookTally> {
    let registry = Registry::load(paths)?;
    let names: Vec<String> = registry
        .sources
        .iter()
        .filter(|s| source_matches_glob(&s.name, selector))
        .map(|s| s.name.clone())
        .collect();
    if names.is_empty() {
        return Err(registry.not_found(selector));
    }
    let mut tally = HookTally::default();
    let mut contributors: Vec<String> = Vec::new();
    let mut forbidden: Option<String> = None;
    for name in &names {
        let source = registry.find(name).expect("matched above");
        if crate::hook::items::effective_hooks(paths, source).is_empty() {
            // spec: CLI-217, DSC-95
            crate::render::note(format!(
                "note: no items hooks declared for source {}",
                strip_ansi(name)
            ));
            continue;
        }
        let t = crate::hook::items::offer(paths, name, "hooks run", accept, force)?;
        if t.existed > 0 {
            contributors.push(name.clone());
        } else if t.settled > 0 {
            // spec: HOOK-126 CLI-217 -- say why nothing ran.
            let quoted = crate::sanitize::shell_quote(&strip_ansi(name));
            crate::render::note(format!(
                "note: nothing pending for {}: its items hooks already applied the installed \
                 set; use --force to run them anyway:\n  mind hooks run {quoted} --event items --force",
                strip_ansi(name)
            ));
        }
        if t.forbidden > 0 {
            forbidden = Some(forbidden_supplier(source));
        }
        tally.existed += t.existed;
        tally.ran += t.ran;
        tally.skipped_for_consent += t.skipped_for_consent;
    }
    // spec: HOOK-107
    if tally.existed > 0 && tally.ran == 0 && tally.skipped_for_consent > 0 {
        return Err(MindError::HooksNotRun {
            target: selector.to_string(),
            event: "items".to_string(),
            skipped: tally.skipped_for_consent,
            resolved: contributors,
        });
    }
    // spec: POL-78
    if tally.ran == 0
        && let Some(identity) = forbidden
    {
        return Err(refuse_forbidden(paths, identity));
    }
    Ok(tally)
}

// ---------------------------------------------------------------------------
// Item-level hook runner (HOOK-102 / HOOK-103)
// ---------------------------------------------------------------------------

/// The HOOK-107/HOOK-108 accounting for one `hooks run` invocation: how many
/// hooks for the selected event were actually considered, how many of those
/// ran, and how many were skipped specifically for want of consent (a non-TTY
/// run, not an interactive decline).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct HookTally {
    pub(super) existed: usize,
    pub(super) ran: usize,
    pub(super) skipped_for_consent: usize,
}

impl HookTally {
    /// Record `count` item hooks offered for the selected event, resolving how
    /// they will be decided (HOOK-108).
    ///
    /// Every item lifecycle hook goes through the same ladder as a source hook
    /// (`install.rs::run_item_hook`), mirrored here in the same order: the
    /// bypass flag or the managed policy runs it unattended (HOOK-83, POL-77;
    /// one the policy forbids never gets here), a non-TTY run skips it
    /// outright (HOOK-22), and only a terminal prompts. So the outcome for the
    /// whole batch is known before the batch runs. An interactive run is the
    /// user's own decision per hook and is counted as neither a run nor a
    /// consent failure, which is what keeps an interactive decline at exit 0.
    pub(super) fn offered(&mut self, count: usize, accepted: bool) {
        self.existed += count;
        if accepted {
            self.ran += count;
        } else if !crate::hook::is_tty() {
            self.skipped_for_consent += count;
        }
    }

    /// The HOOK-107 predicate: there was work to do, none of it ran, and at
    /// least one hook was skipped for want of consent.
    pub(super) fn nothing_could_consent(self) -> bool {
        self.existed > 0 && self.ran == 0 && self.skipped_for_consent > 0
    }
}

/// Run an item's hooks in place (install/uninstall) or re-install it (build).
///
/// `target` is the raw target string the user typed; it names the run in the
/// HOOK-108 error so the printed remedy is the command they actually invoked.
/// `force` mirrors `run_source_hooks`'s `--force`: for the install event, it
/// re-runs a hook already recorded as run at the item's current commit
/// (HOOK-110) instead of filtering it out as pending-only. Returns the
/// HOOK-107/108 tally on success (CLI-222); always zero for `--event build`,
/// which has no hook-by-hook count of its own (and does not consult `force`:
/// a build hook carries no HOOK-110 recorded-run state to override).
// spec: HOOK-102 HOOK-103 HOOK-108 HOOK-110
pub(super) fn run_item_hooks(
    paths: &Paths,
    item_ref: &crate::resolve::ItemRef,
    target: &str,
    event: HookEventArg,
    force: bool,
    accept: crate::hook::Accept,
) -> Result<HookTally> {
    let manifest = Manifest::load(paths)?;
    let matches = select_installed(&manifest.items, item_ref);

    if matches.is_empty() {
        // spec: HOOK-102 -- not-installed item is an error naming the item.
        return Err(MindError::NotInstalled {
            name: item_ref.to_string(),
        });
    }

    // spec: HOOK-108 -- the HOOK-107 accounting applies to item targets too,
    // accumulated across every item the ref matched.
    let mut tally = HookTally::default();
    // spec: HOOK-106 HOOK-107 HOOK-108 -- every item that contributed at least
    // one considered hook, for the HooksNotRun remedy (see `run_source_hooks`'s
    // `contributors` for the same reasoning on the source side).
    let mut contributors: Vec<String> = Vec::new();

    // spec: CLI-194 -- a ref matching several items runs each in turn.
    for installed in matches {
        match event {
            HookEventArg::Build => {
                run_item_build(paths, installed, accept.build)?;
            }
            HookEventArg::Items => unreachable!("caller refuses items for item targets"),
            HookEventArg::Install | HookEventArg::Update | HookEventArg::Uninstall => {
                run_item_lifecycle_hooks(
                    paths,
                    installed,
                    event,
                    force,
                    accept,
                    &mut tally,
                    &mut contributors,
                )?;
            }
        }
    }

    // spec: HOOK-108 -- an item target that had hooks to offer but no way to
    // consent to any of them is an error, exactly as for a source target
    // (HOOK-107), instead of a silent exit 0.
    if tally.nothing_could_consent() {
        // spec: HOOK-106 HOOK-107 -- when the ref matched exactly one item AND
        // the typed target carries no glob metacharacter, the target as typed
        // already resolves back to that same item deterministically (whatever
        // form it was spelled in -- bare, a kind-qualified escape, or an
        // abbreviated source selector), so it is kept verbatim rather than
        // rewritten into a normalized form (that would risk re-entering the
        // HOOK-105 source/item ambiguity a kind-qualified escape was written
        // specifically to avoid). A target that DOES carry a glob metacharacter
        // (e.g. `agents#skill:sc*`) is echoed back only when it matched
        // SEVERAL items; when it happens to match exactly one, the glob text
        // itself is still not safe to paste into a shell (it would expand
        // against the caller's cwd, not necessarily naming the item at all),
        // so it is replaced with the resolved concrete identity instead --
        // `contributors` already holds exactly that (`item_hook_target`,
        // pushed by `run_item_lifecycle_hooks` for the one item that
        // contributed), which is what makes this branch able to reuse it
        // rather than re-deriving it from a separately captured `InstalledItem`.
        let resolved = if contributors.len() == 1 {
            if crate::resolve::is_glob(target) {
                contributors
            } else {
                vec![target.to_string()]
            }
        } else {
            contributors
        };
        return Err(MindError::HooksNotRun {
            target: target.to_string(),
            event: event_label(event).to_string(),
            skipped: tally.skipped_for_consent,
            resolved,
        });
    }
    Ok(tally)
}

/// Re-install an item through the transactional path so a failed build leaves
/// the existing copy untouched (HOOK-103 / LIFE-1 / LIFE-4).
// spec: HOOK-103
pub(super) fn run_item_build(
    paths: &Paths,
    installed: &InstalledItem,
    accept_build: bool,
) -> Result<()> {
    let registry = Registry::load(paths)?;
    let source = registry
        .sources
        .iter()
        .find(|s| s.name == installed.source)
        .ok_or_else(|| MindError::SourceNotFound {
            name: installed.source.clone(),
            near: Vec::new(),
        })?;

    let mut catalog_items = Vec::new();
    crate::discovery::catalog::scan_source(paths, source, &mut catalog_items)?;

    let catalog_item = installed
        .in_catalog(&catalog_items)
        .ok_or_else(|| MindError::item_dropped(installed))?;
    // spec: HOOK-201 -- the store copy is not compared: a rebuild may well be
    // how a damaged one is put right.
    if catalog_item.content_hash()? != installed.hash
        || catalog_item.effective_name() != installed.name
        || crate::commands::item_in_other_home(paths, installed)
        || crate::commands::links_misplaced(paths, installed, catalog_item)?.is_some()
    {
        return Err(MindError::RebuildNeedsUpgrade {
            key: installed.display_key(),
        });
    }
    // spec: LNK-18 -- as at install, so a link instance rebuilds too.
    let (catalog_item, _) = crate::commands::link_reconciled(paths, &registry, catalog_item)?;

    // A progress line, not an aside, so it stays a `println!`: stdout in text
    // mode, and unreachable from `--json` stdout because the run's fd 1 points
    // at stderr (main.rs's `json_stdout`). See
    // `tests/cli/hooks_run.rs::hooks_run_build_rebuilding_note_is_one_document`.
    // spec: CLI-217
    println!(
        "rebuilding {} via transactional reinstall",
        installed.display_key()
    );
    // spec: HOOK-141 -- the recorded set and the item's recorded reasons.
    let gate = crate::hook::Gates::load(paths, &registry)?.source(source);
    let hook_env = crate::hook::HookEnv {
        item_profiles: installed.profiles.clone(),
        ..crate::commands::source_hook_env(source, gate)
    };
    let rebuilt = crate::install::install(
        paths,
        &catalog_item,
        &installed.commit,
        &catalog_items,
        false,
        accept_build,
        &hook_env,
    )?;
    // spec: HOOK-201 -- the same install over again, so the same record, plus
    // the link of any lobe added since.
    let mut record = installed.clone();
    for link in rebuilt.links {
        if !crate::install::names_one_of(std::path::Path::new(&link), &record.links) {
            record.links.push(link);
        }
    }
    let mut manifest = Manifest::load(paths)?;
    manifest.insert(record);
    manifest.save(paths)?;
    Ok(())
}

/// Run an item's install or uninstall hooks in place at its store location,
/// adding what it considered to `tally` (HOOK-108) and, if it contributed at
/// least one considered hook, its key to `contributors` (HOOK-106/107, for the
/// `HooksNotRun` remedy). `force` (HOOK-110) re-offers an install hook already
/// recorded as run at the item's current commit, mirroring `run_source_hooks`'s
/// `!force` guard on the source side; it has no effect on the uninstall event,
/// which carries no recorded run-state to override.
// spec: HOOK-102 HOOK-108 HOOK-110
pub(super) fn run_item_lifecycle_hooks(
    paths: &Paths,
    installed: &InstalledItem,
    event: HookEventArg,
    force: bool,
    accept: crate::hook::Accept,
    tally: &mut HookTally,
    contributors: &mut Vec<String>,
) -> Result<()> {
    let registry = Registry::load(paths)?;
    let source = registry
        .sources
        .iter()
        .find(|s| s.name == installed.source)
        .ok_or_else(|| MindError::SourceNotFound {
            name: installed.source.clone(),
            near: Vec::new(),
        })?;

    let mut catalog_items: Vec<CatalogItem> = Vec::new();
    crate::discovery::catalog::scan_source(paths, source, &mut catalog_items)?;

    let catalog_item = installed
        .in_catalog(&catalog_items)
        .ok_or_else(|| MindError::item_dropped(installed))?;

    let store = paths.mind_home.join(&installed.store);
    let commit = &installed.commit;
    // spec: HOOK-141 -- the recorded set and the item's recorded reasons.
    let gate = crate::hook::Gates::load(paths, &registry)?.source(source);
    let hook_env = crate::hook::HookEnv {
        item_profiles: installed.profiles.clone(),
        ..crate::commands::source_hook_env(source, gate)
    };

    match event {
        // spec: HOOK-126 -- an update run selects the item's update hooks and is
        // otherwise identical to an install run: same pending filter (HOOK-110),
        // same recording, same in-place execution against the store copy.
        HookEventArg::Install | HookEventArg::Update => {
            let event_name = event_label(event);
            let all_hooks = if event == HookEventArg::Update {
                catalog_item.update_hooks()
            } else {
                catalog_item.install_hooks()
            };
            if all_hooks.is_empty() {
                // spec: CLI-217
                crate::render::note(format!(
                    "note: no {event_name} hooks declared for {}",
                    installed.display_key()
                ));
                return Ok(());
            }
            // spec: HOOK-110 -- a hook already recorded as run at the item's
            // current commit is filtered out before the HOOK-108 tally, exactly
            // as `hook_already_ran` filters an already-ran source install hook
            // (HOOK-101). This is what makes a repeat `hooks run` after the hook
            // ran see `existed == 0` and settle to exit 0 instead of
            // `HooksNotRun`. `--force` skips this filter entirely (offering every declared install hook regardless
            // of its recorded commit), mirroring `run_source_hooks`'s
            // `!force && hook_already_ran(...)` guard on the source side.
            let current = Some(commit.as_str());
            let settled: Vec<String> = all_hooks.iter().map(|h| strip_ansi(h.label())).collect();
            let hooks: Vec<&crate::discovery::mindfile::ResolvedHook> = all_hooks
                .into_iter()
                .filter(|h| force || !item_hook_already_ran(installed, &h.run, current))
                .collect();
            if hooks.is_empty() {
                // spec: HOOK-126
                crate::render::note(nothing_pending_note(
                    event_name,
                    &settled,
                    &item_hook_target(installed),
                    current,
                ));
                return Ok(());
            }
            // spec: HOOK-108
            let accepted = gate.consent(accept.event_str(event_name), false).accepted();
            tally.offered(hooks.len(), accepted);
            contributors.push(item_hook_target(installed));
            let (recorded, outcome) = crate::install::run_item_install_hooks_partial(
                catalog_item,
                &hooks,
                &store,
                commit,
                accept,
                &hook_env,
            );
            // spec: HOOK-110 -- persist whatever ran or was offered before an
            // abort too, exactly as `run_source_hooks` saves the registry
            // before propagating a hook's error (HOOK-53): unlike the
            // `learn`/`upgrade` path, this item stays installed regardless of
            // the outcome, so a later hook's failure must not discard the
            // record of an earlier hook that already ran its side effect (it
            // would otherwise be offered, and its side effect re-applied, on
            // retry).
            record_item_hooks_run(paths, installed.key().as_str(), &recorded)?;
            outcome?;
        }
        HookEventArg::Uninstall => {
            let hooks = catalog_item.uninstall_hooks();
            if hooks.is_empty() {
                // spec: CLI-217
                crate::render::note(format!(
                    "note: no uninstall hooks declared for {}",
                    installed.display_key()
                ));
                return Ok(());
            }
            // spec: HOOK-108
            tally.offered(
                hooks.len(),
                gate.consent(accept.uninstall, false).accepted(),
            );
            contributors.push(item_hook_target(installed));
            crate::install::run_item_uninstall_hooks(
                installed, &hooks, &store, commit, accept, &hook_env,
            )?;
        }
        HookEventArg::Build => unreachable!("build handled by run_item_build"),
        HookEventArg::Items => unreachable!("items is refused for item targets"),
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Source-level hook lister (HOOK-104)
// ---------------------------------------------------------------------------
