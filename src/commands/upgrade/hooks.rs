//! Update hooks an upgrade re-runs or proposes.

use super::*;
use crate::hook::{Consent, Gate};

/// HOOK-11, HOOK-55, HOOK-121: run each source's pending hooks for an update.
///
/// Which hooks those are depends on the source (HOOK-122): a source that
/// declares any `event = "update"` hook offers its pending UPDATE hooks and does
/// not re-run its install hooks; one that declares none re-offers its pending
/// install hooks, as before. Pending means the same thing for both (HOOK-55,
/// HOOK-124): a recorded run-commit that is absent or behind the source's
/// current commit.
///
/// Same trust boundary as `meld`: prompt and disclose, unless
/// `--accept-hooks` is set, the managed policy accepts or forbids the hook
/// (POL-77, POL-78), or there is no TTY. In
/// `upgrade`, Abort is treated as Skip: the source is already registered, so
/// declining the re-run just leaves the existing install in place. Persists the
/// registry only if a hook was run and its recorded commit advanced.
// spec: HOOK-121 HOOK-122 HOOK-124
pub(in crate::commands) fn rerun_source_hooks(
    paths: &Paths,
    registry: &mut Registry,
    accept: crate::hook::Accept,
    in_scope: Option<&HashSet<String>>,
    policy: Option<&Policy>,
) -> Result<()> {
    let mut changed = false;
    let gates: Vec<Gate> = registry
        .sources
        .iter()
        .map(|s| Gate::of(policy, registry, s))
        .collect();
    for (source, gate) in registry.sources.iter_mut().zip(gates) {
        let dir = source.clone_dir(paths);
        let pending = pending_update_hooks(source, &dir);
        if pending.hooks.is_empty() {
            continue;
        }
        // HOOK-11 scope: a scoped `upgrade <item>` restricts the hook re-run to
        // sources implicated by the filter. `None` = unscoped (all sources).
        if let Some(scope) = in_scope
            && !scope.contains(&source.name)
        {
            continue;
        }
        // POL-12: with the allowlist locked, do not re-run the install hook
        // (arbitrary code) for a source whose identity is no longer allowed;
        // report and skip it, exactly as the per-item loop does.
        // spec: DSC-95
        let shown = strip_ansi(&source.name);
        if !policy_admits(policy, source) {
            crate::render::note(format!(
                "skipping {} hook for {shown}: {NOT_ALLOWED}",
                pending.event
            ));
            continue;
        }

        let event = pending.event;
        let recorded_event = pending.recorded_event;
        let pin_desc = pin_description(&source.pin);
        let commit = source.commit.clone().unwrap_or_default();
        let clone_path = dir.display().to_string();

        for hook in pending.hooks {
            let consent = gate.consent(accept.event_str(event), hook.curated);
            let site = crate::hook::log::Site {
                item: None,
                commit: Some(commit.as_str()),
                replaced: &hook.replaced,
            };
            if consent == Consent::Forbidden {
                crate::render::note(crate::hook::forbidden_note(
                    &format!("{event} hook '{}'", strip_ansi(&hook.label)),
                    &source.name,
                ));
                crate::hook::log::forbidden(&source.name, site, event, &hook.label, &hook.run);
                continue;
            }
            let run = if consent.accepted() {
                // HOOK-23: re-run without prompting.
                let why = if consent == Consent::Policy {
                    "the managed policy accepts it"
                } else {
                    "--accept-hooks"
                };
                crate::render::note(format!(
                    "note: running {event} hook for {shown} without the safety prompt ({why})"
                ));
                true
            } else if !crate::hook::is_tty() {
                // HOOK-22: no TTY; never run silently. Skip the re-run.
                crate::render::note(format!(
                    "note: skipped the {event} hook for {shown} (no TTY); its tooling may be out of date until the hook is run"
                ));
                false
            } else if let Some(
                answer @ (crate::hook::consent::Answer::RunAll
                | crate::hook::consent::Answer::SkipAll),
            ) = crate::hook::consent::answer_for(
                &crate::hook::consent::HookKey::source_hook(&source.name, event, &hook.run),
            ) {
                // spec: HOOK-181 HOOK-183 -- the upgrade plan listed this hook.
                answer == crate::hook::consent::Answer::RunAll
            } else {
                // spec: HOOK-24 - show a browse URL pinned to the disclosed commit.
                let browse_url = source.browse_url(&commit);
                let disclosure = crate::hook::hook_disclosure_text(&crate::hook::HookDisclosure {
                    label: &hook.label,
                    event,
                    optional: hook.optional,
                    identity: &source.name,
                    pin_desc: &pin_desc,
                    commit: &commit,
                    clone_path: &clone_path,
                    command: &hook.run,
                    declared_override: hook.declared_override().as_deref(),
                    browse_url: browse_url.as_deref(),
                });
                // Abort is treated as Skip here (the source is already
                // registered, per the HOOK-11 note), so both prompts have the
                // same two outcomes; the optional/required distinction still
                // decides the prompt's shape and how the hook is disclosed
                // (HOOK-52), which is why `optional` is carried from the
                // declaration rather than assumed.
                if hook.optional {
                    matches!(
                        crate::hook::prompt_choice_optional(&disclosure)?,
                        crate::hook::OptionalChoice::Run
                    )
                } else {
                    matches!(
                        crate::hook::prompt_choice(&disclosure)?,
                        crate::hook::HookChoice::RunAndContinue
                    )
                }
            };

            if !run {
                // spec: HOOK-160
                crate::hook::log::not_run(&source.name, site, event, &hook.label, &hook.run);
            }
            if run {
                // HOOK-30: a non-zero exit is a hard error. The source stays
                // registered; just propagate the failure.
                //
                // spec: LIFE-48 -- H3: persist any hook runs already recorded
                // in this pass before propagating, so an earlier source's
                // successful re-run is not lost (and its side effect not
                // silently re-offered on the next pass).
                let hook_env = source_hook_env(source, gate);
                if let Err(e) = crate::hook::run_hook(
                    &hook.run,
                    &dir,
                    &source.name,
                    event,
                    &hook.label,
                    &hook_env,
                    site,
                ) {
                    if changed {
                        registry.save(paths)?;
                    }
                    return Err(e);
                }
                // HOOK-55, HOOK-124: record the commit the hook ran at. An
                // update hook shares the install hooks' recorded set, but not
                // their key: the record is keyed by (command, event), so a run
                // of one event never settles the other.
                let ran_at = source.commit.clone();
                record_install_hook(source, &hook.run, recorded_event, ran_at);
                changed = true;
                crate::render::note(format!("ran {event} hook for {shown}"));
            }
        }
    }
    if changed {
        registry.save(paths)?;
    }
    Ok(())
}

/// The plan entries for the source hooks [`rerun_source_hooks`] would offer
/// (HOOK-180, HOOK-183): the same pending selection, scope, and policy filter,
/// so the plan lists exactly the hooks the pass then runs or skips.
pub(super) fn source_hooks_plan(
    paths: &Paths,
    registry: &Registry,
    accept: crate::hook::Accept,
    in_scope: Option<&HashSet<String>>,
    policy: Option<&Policy>,
) -> Vec<crate::hook::consent::PlannedHook> {
    let mut plan = Vec::new();
    for source in &registry.sources {
        if in_scope.is_some_and(|scope| !scope.contains(&source.name)) {
            continue;
        }
        if !policy_admits(policy, source) {
            continue;
        }
        let dir = source.clone_dir(paths);
        let pending = pending_update_hooks(source, &dir);
        let commit = source.commit.clone().unwrap_or_default();
        let gate = Gate::of(policy, registry, source);
        for hook in pending.hooks {
            let consent = gate.consent(accept.event_str(pending.event), hook.curated);
            if consent == Consent::Forbidden {
                continue;
            }
            plan.push(crate::hook::consent::PlannedHook {
                key: crate::hook::consent::HookKey::source_hook(
                    &source.name,
                    pending.event,
                    &hook.run,
                ),
                label: hook.label.clone(),
                optional: hook.optional,
                commit: commit.clone(),
                run_dir: dir.display().to_string(),
                inspect: None,
                browse_url: source.browse_url(&commit),
                replaced: hook.declared_override(),
                consent,
            });
        }
    }
    plan
}

/// One hook `upgrade` should offer for a source, resolved to what the run and
/// the disclosure need.
pub(in crate::commands) struct UpgradeHook {
    pub(in crate::commands) run: String,
    pub(in crate::commands) label: String,
    pub(in crate::commands) optional: bool,
    /// The declared command(s) a consumer `--install-hook` override replaced,
    /// for the loud override note in the disclosure (HOOK-56) and the hook's
    /// record (HOOK-160). Empty when this is not an overriding hook.
    pub(in crate::commands) replaced: Vec<String>,
    /// A curator declares it, not the source (HOOK-127).
    pub(in crate::commands) curated: bool,
}

impl UpgradeHook {
    /// The disclosure's override note: the replaced commands, joined.
    pub(in crate::commands) fn declared_override(&self) -> Option<String> {
        (!self.replaced.is_empty()).then(|| self.replaced.join("; "))
    }
}

/// The hooks `upgrade` should offer for one source, and the event they belong
/// to (HOOK-121, HOOK-122).
pub(in crate::commands) struct PendingUpgradeHooks {
    /// The event's name, for the disclosure and the notes.
    pub(in crate::commands) event: &'static str,
    /// The same event, for the run record's key (HOOK-124).
    pub(in crate::commands) recorded_event: RecordedEvent,
    pub(in crate::commands) hooks: Vec<UpgradeHook>,
}

/// Select the hooks an `upgrade` offers for `source`, whose clone is at
/// `clone_dir` (HOOK-122). I/O wrapper around [`select_upgrade_hooks`]: reads
/// the clone's `mind.toml` and hands the selector what it declares.
///
/// A clone that cannot be read, or whose manifest does not parse, declares
/// nothing. That is deliberately fail-closed on BOTH branches: no update hook
/// is offered, and no recorded install hook is replayed either, since a record
/// alone cannot show that the source still stands behind the command (HOOK-55).
/// `upgrade` reports the broken source through the scan below.
// spec: HOOK-121 HOOK-122 HOOK-124
pub(in crate::commands) fn pending_update_hooks(
    source: &crate::source::Source,
    clone_dir: &std::path::Path,
) -> PendingUpgradeHooks {
    let loaded = MindToml::load(clone_dir);
    let has_manifest = match &loaded {
        Ok(m) => m.as_ref().is_some_and(|m| m.gates_curated_config()),
        Err(_) => true,
    };
    let declared = loaded
        .ok()
        .flatten()
        .map(|mf| {
            mf.resolved_hooks(&clone_dir.join("mind.toml"))
                .unwrap_or_default()
        })
        .unwrap_or_default();
    select_upgrade_hooks(source, &declared, has_manifest)
}

/// The pure hook selection behind [`pending_update_hooks`] (HOOK-122).
///
/// A source that has any update hook in effect offers its pending update hooks
/// and none of its install hooks; one that has none re-offers its pending
/// recorded install hooks (HOOK-11/55), the unchanged behavior for every source
/// that has not opted in.
///
/// "In effect" is the clone's declared update hooks (`declared`) plus the
/// curated `[[discover.sources.hooks]]` update entries recorded on the source
/// (HOOK-127) -- those live in the parent super-source's manifest, so the clone
/// can never be asked about them -- and, when the consumer melded with
/// `--install-hook`, that override replaces the lot (HOOK-56: the override
/// covers the install AND the update event, so a source cannot escape it by
/// moving the command to `event = "update"`).
///
/// `has_manifest` is the DSC-60 gate: once the source's own `mind.toml`
/// declares its own discovery or hooks, curated values stop applying to it.
// spec: HOOK-56 HOOK-121 HOOK-122 HOOK-124 HOOK-127
pub(super) fn select_upgrade_hooks(
    source: &crate::source::Source,
    declared: &[crate::discovery::mindfile::ResolvedHook],
    has_manifest: bool,
) -> PendingUpgradeHooks {
    let current = source.commit.as_deref();
    let keep_curated = !has_manifest;

    // The update hooks in effect: declared first, then curated (the meld order).
    let mut updates: Vec<UpgradeHook> = declared
        .iter()
        .filter(|h| h.event == HookEvent::Update)
        .map(|h| UpgradeHook {
            run: h.run.clone(),
            label: h.label().to_string(),
            optional: h.optional,
            replaced: Vec::new(),
            curated: false,
        })
        .collect();
    if keep_curated {
        updates.extend(
            source
                .install_hooks
                .iter()
                .filter(|r| r.origin == Some(HookOrigin::Curated))
                .filter(|r| r.event() == RecordedEvent::Update)
                .map(|r| UpgradeHook {
                    run: r.command.clone(),
                    label: r.label().to_string(),
                    optional: r.optional,
                    replaced: Vec::new(),
                    curated: true,
                }),
        );
    }

    if !updates.is_empty() {
        // HOOK-56: the consumer's command replaces every update hook, and says
        // so loudly, exactly as it does at meld for the install event.
        if let Some(cmd) = source.override_command() {
            let replaced: Vec<String> = updates.iter().map(|h| h.run.clone()).collect();
            updates = vec![UpgradeHook {
                run: cmd.to_string(),
                label: cmd.to_string(),
                optional: false,
                replaced,
                curated: false,
            }];
        }
        updates.retain(|h| !hook_ran_at(source, &h.run, RecordedEvent::Update, current));
        return PendingUpgradeHooks {
            event: RecordedEvent::Update.as_str(),
            recorded_event: RecordedEvent::Update,
            hooks: updates,
        };
    }

    // No update hooks: re-offer the pending recorded install hooks, recovering
    // each one's label and `optional` flag from what the source declares now.
    // The record carries neither (a name is not part of a command's identity),
    // so building the disclosure from the record alone would rename the
    // author's hook to its raw command and call an optional hook required.
    let declared_install: Vec<String> = declared
        .iter()
        .filter(|h| h.event == HookEvent::Install)
        .map(|h| h.run.clone())
        .collect();
    PendingUpgradeHooks {
        event: RecordedEvent::Install.as_str(),
        recorded_event: RecordedEvent::Install,
        hooks: source
            .pending_install_hooks(current, &declared_install, keep_curated)
            .into_iter()
            .map(|r| {
                let decl = declared
                    .iter()
                    .find(|h| h.event == HookEvent::Install && h.run == r.command);
                // HOOK-56: an overriding command keeps its loud note here too,
                // naming what the source declares in its place.
                let replaced = if r.origin == Some(HookOrigin::Override) {
                    declared_install.clone()
                } else {
                    Vec::new()
                };
                UpgradeHook {
                    run: r.command.clone(),
                    label: decl
                        .map(|d| d.label())
                        .unwrap_or_else(|| r.label())
                        .to_string(),
                    optional: decl.map(|d| d.optional).unwrap_or(r.optional),
                    replaced,
                    curated: r.origin == Some(HookOrigin::Curated),
                }
            })
            .collect(),
    }
}
