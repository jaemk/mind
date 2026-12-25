//! Re-melding a registered source: refresh in place and report the discovery flags a re-meld does not apply.

use super::*;

/// What a re-meld was asked to do, besides the install flow.
pub struct RemeldOpts<'a> {
    pub alias: Option<String>,
    /// The source was given by name, not by a URL that carries a ref (LNK-24).
    pub by_name: bool,
    /// `--register-only`: print the status without installing.
    pub link_only: bool,
    pub recursive: bool,
    /// The discovery flags this invocation carried, which a re-meld ignores
    /// (CLI-206).
    pub ignored_flags: &'a [&'a str],
    pub pin: PinRequest,
    pub learn_patterns: &'a [String],
    pub profile_flags: Option<&'a crate::profile::Selection>,
}

/// Re-melding an already-melded source (CLI-12). It does not re-clone or
/// re-register: it ensures the source's items are installed, installing any that
/// are missing just as a fresh meld does (CLI-23), and otherwise (or with
/// `--register-only`) prints a status of the source's items and the commit each is
/// installed at.
///
/// `pin` is the caller's `--pin` request (`PinRequest::None` if the flag was
/// not given): unlike the other discovery flags, a re-meld DOES honor it
/// (CLI-209) by re-pinning the source before the hook-rerun/install passes
/// below, so they act on the possibly-new commit.
///
/// `ignored_flags` names the discovery CLI flags the caller passed on this
/// invocation (`--root`, `--add-root`, `--flat-skills`, `--install-hook`) that
/// a re-meld does not apply (CLI-206): they change what gets discovered, which
/// only happens at the meld that first registers a source. When non-empty, a
/// one-line note lists them so they are not silently dropped.
// spec: CLI-12, CLI-206, CLI-209
pub fn remeld(paths: &Paths, repo: &str, flow: InstallFlow, opts: RemeldOpts<'_>) -> Result<()> {
    let RemeldOpts {
        alias,
        by_name,
        link_only,
        recursive,
        ignored_flags,
        pin,
        learn_patterns,
        profile_flags,
    } = opts;
    let out = crate::render::ctx();
    // spec: STO-58/CLI-12 -- a re-meld targets the specific instance named by the
    // repo spec plus the consumer alias. `is_melded` used the same identity to
    // route here, so the alias matches this instance and is not a re-prefixing
    // (CLI-13): `--namespace` denoting a different alias would have been a fresh meld.
    let source_name = instance_name(repo, alias.as_deref())?;
    if !out.json {
        print_already_melded(&source_name, ignored_flags);
        if pin == PinRequest::None && !by_name {
            note_ignored_link_ref(paths, &source_name, repo)?;
        }
    }

    // spec: CLI-209 -- honor `--pin` on a re-meld by re-pinning the source,
    // before the hook-rerun/install passes below so they see the (possibly
    // new) commit.
    if pin != PinRequest::None {
        repin_source(paths, &source_name, pin)?;
    }

    // spec: PROF-16 -- resolved before the hooks so they see it (HOOK-142).
    let selection = if link_only {
        None
    } else {
        remeld_profile_selection(paths, &source_name, profile_flags)?
    };

    let hooks = rerun_install_hooks(paths, &source_name, flow, selection.as_ref())?;
    if matches!(hooks, HookOutcome::Abort) {
        if !out.json {
            println!("aborted; source left in place");
        }
        return Ok(());
    }

    if let Some((selection, replace)) = selection {
        // spec: PROF-16 PROF-40 -- a re-meld honors the profile flags, which
        // replace a tracked source's recorded set; the curated chain is
        // walked as for install-all, but not under `--learn` (CLI-236).
        let req = ProfileInstall {
            source_name: &source_name,
            selection: &selection,
            learn_patterns,
            only_missing_from_snapshot: false,
            replace,
        };
        return reinstall_profiles(paths, &req, recursive, flow);
    }
    // spec: CLI-217 CLI-156 -- the `--json` re-meld installs through the SILENT
    // helpers `meld`'s fresh branch uses, then answers with ONE object of its
    // own. Routed through `install_source_items` instead, this branch emitted
    // `learn`'s result object (an action the caller never invoked) and either
    // returned before its own object or printed a second one after it.
    if out.json {
        let mut result = MutationResult::new("meld", &source_name, "already-melded");
        if !link_only {
            install_silently(
                paths,
                &source_name,
                learn_patterns,
                recursive,
                flow,
                &mut result,
            )?;
        }
        return print_json(&result);
    }
    if !link_only && !install_missing(paths, &source_name, learn_patterns, recursive, flow)? {
        return Ok(());
    }
    source_status(paths, &source_name)
}

fn print_already_melded(source_name: &str, ignored_flags: &[&str]) {
    let out = crate::render::ctx();
    // spec: DSC-95
    let shown = strip_ansi(source_name);
    println!("{} {shown} is already melded", out.bullet());
    // spec: CLI-206 -- a re-meld does not re-clone or re-register, so a
    // discovery flag on this invocation is a silent no-op without this note
    // (mirrors the CLI-203 note pattern for `learn <url> --pin`).
    if ignored_flags.is_empty() {
        return;
    }
    let flags = ignored_flags.join(", ");
    let plural = ignored_flags.len() != 1;
    // spec: CLI-225 -- `source_name` is source-influenced (an instance name
    // derived from the repo spec plus the consumer alias) and lands in a
    // pasteable `mind unmeld <name>` remedy, so it is shell-quoted before
    // printing (same rule as the `HooksNotRun`/`AmbiguousHookTarget` remedies
    // in error.rs).
    let quoted_source = crate::sanitize::shell_quote(&shown);
    println!(
        "note: {flags} ignored; {shown} is already melded (re-melding \
         does not change a source's discovery configuration). To apply \
         {}, run `mind unmeld {quoted_source}` then `mind meld` again with {}.",
        if plural { "them" } else { "it" },
        if plural { "the flags" } else { "the flag" }
    );
}

/// HOOK-60: re-offer the source's install hooks that have not run at the current
/// commit (a hook skipped at an earlier meld, or added since); `--force`
/// re-offers every install hook. Runs in the existing clone before installing.
/// `selection` is the profile selection the hooks see, and whether it replaces
/// the recorded one.
fn rerun_install_hooks(
    paths: &Paths,
    source_name: &str,
    flow: InstallFlow,
    selection: Option<&(crate::profile::Selection, bool)>,
) -> Result<HookOutcome> {
    let mut registry = Registry::load(paths)?;
    let gate = crate::hook::Gates::load(paths, &registry)?.named(source_name);
    let Some(source) = registry.sources.iter_mut().find(|s| s.name == source_name) else {
        return Ok(HookOutcome::Proceed);
    };
    let accept = flow.accept;
    let clone_dir = source.clone_dir(paths);
    let mindfile = MindToml::load(&clone_dir).unwrap_or_default();
    let toml_path = clone_dir.join("mind.toml");
    let force_rerun = flow.clobber == Clobber::Force;
    let hook_env = meld_hook_env(
        mindfile.as_ref().and_then(|m| m.profiles.as_ref()),
        selection.map(|(sel, _)| sel),
        // spec: HOOK-142 PROF-40 -- a replacing selection is the whole set the
        // hooks see, not an addition to the recorded one.
        match selection {
            Some((_, true)) => None,
            _ => source.profiles.as_ref(),
        },
        gate,
    );
    // spec: HOOK-180 HOOK-183 -- as for a fresh meld, an interactive re-meld
    // lists the pending hooks in its plan instead of asking here.
    let defer = defers_meld_hooks(accept, gate);
    // spec: HOOK-207 -- the hooks in effect are the recorded ones too: the
    // consumer's override, and what a curator supplied.
    let install_override = source.override_command().map(str::to_string);
    let extra_hooks = curated_source_hooks(source, &clone_dir);
    if defer {
        DEFERRED_MELD_HOOKS.with(|d| {
            *d.borrow_mut() = Some(DeferredMeldHooks {
                source: source_name.to_string(),
                clone_dir: clone_dir.clone(),
                install_override: install_override.clone(),
                accept,
                force_rerun,
                extra_hooks: extra_hooks.clone(),
                hook_env: hook_env.clone(),
                fresh: false,
            })
        });
    }
    let outcome = run_install_hooks(
        source,
        InstallHookRun {
            clone_dir: &clone_dir,
            mindfile: &mindfile,
            toml_path: &toml_path,
            install_override: install_override.as_deref(),
            accept,
            force_rerun,
            extra_hooks,
            hook_env: &hook_env,
            defer,
        },
    );
    // spec: LIFE-48 -- H3: persist any hook that did run, on an abort or a
    // failure too; otherwise a hook that already succeeded is silently
    // re-offered on the next meld/upgrade (mirrors HOOK-53's own "leave the
    // source melded" intent).
    registry.save(paths)?;
    outcome
}

/// The profile half of a re-meld: install the selection, then report it.
fn reinstall_profiles(
    paths: &Paths,
    req: &ProfileInstall<'_>,
    recursive: bool,
    flow: InstallFlow,
) -> Result<()> {
    let source_name = req.source_name;
    let outcome = install_source_profiles(paths, req, flow)?;
    let mut installed = outcome.installed_keys;
    if req.learn_patterns.is_empty() {
        installed.extend(install_curated_sources(
            paths,
            source_name,
            recursive,
            flow,
        )?);
    } else {
        note_learn_ignores_recursive(recursive);
    }
    if !crate::render::ctx().json {
        return source_status(paths, source_name);
    }
    let mut result = MutationResult::new("meld", source_name, "already-melded");
    result.installed = installed.iter().map(|k| strip_ansi(k)).collect();
    if outcome.pending > 0 {
        result.pending_items = Some(outcome.pending);
    }
    result.profiles = Some(outcome.enabled);
    // spec: PROF-40 -- the json twin of the leftovers note.
    if req.replace && outcome.applied {
        result.profile_leftovers = source_profile_leftovers(paths, source_name)
            .0
            .iter()
            .map(|k| strip_ansi(k))
            .collect();
    }
    print_json(&result)
}

/// The `--json` install: record what was installed in `result`.
fn install_silently(
    paths: &Paths,
    source_name: &str,
    learn_patterns: &[String],
    recursive: bool,
    flow: InstallFlow,
    result: &mut MutationResult,
) -> Result<()> {
    // spec: CLI-236 -- a re-meld honors `--learn` too: the named subset
    // installs instead of the whole set, and the curated chain (DSC-54/55/58)
    // is left alone.
    let outcome = if learn_patterns.is_empty() {
        let mut outcome = install_source_items(paths, source_name, flow)?;
        outcome.installed.extend(install_curated_sources(
            paths,
            source_name,
            recursive,
            flow,
        )?);
        outcome
    } else {
        install_source_items_matching(paths, source_name, learn_patterns, flow)?
    };
    // spec: DSC-95 -- `installed` rides straight off `learn_collecting`'s raw
    // keys, each embedding a source-controlled bare name; sanitize every one
    // before it lands in the `--json` envelope, the same way
    // `emit_meld_json_result` and `learn()` do for their own.
    result.installed = outcome.installed.iter().map(|k| strip_ansi(k)).collect();
    if outcome.pending > 0 {
        result.pending_items = Some(outcome.pending);
    }
    Ok(())
}

/// Install what the source has that is missing. Returns whether the CLI-12
/// status report still follows.
fn install_missing(
    paths: &Paths,
    source_name: &str,
    learn_patterns: &[String],
    recursive: bool,
    flow: InstallFlow,
) -> Result<bool> {
    // spec: CLI-236 -- the named subset only; a pattern matching nothing is an
    // error, and the curated chain is not walked. The CLI-12 status report
    // still runs afterwards, as it does for any other re-meld.
    if !learn_patterns.is_empty() {
        note_learn_ignores_recursive(recursive);
        install_source_items_matching(paths, source_name, learn_patterns, flow)?;
        return Ok(true);
    }
    let item_ref = format!("{source_name}#*");
    let to_install = match learn_preview(paths, &item_ref) {
        Ok(plan) => plan.install_count,
        Err(MindError::ItemNotFound { .. }) => 0,
        Err(e) => return Err(e),
    };
    if to_install > 0 {
        install_source_items(paths, source_name, flow)?;
    }
    // Install the curated chain: every nested source with `--recursive`
    // (DSC-55), or just the curator's `install = true` entries (DSC-58). The
    // nested sources are already registered, so nothing re-registers. A pure
    // super-source has no own items and still gets this.
    install_curated_sources(paths, source_name, recursive, flow)?;
    Ok(to_install == 0 && !recursive)
}
