//! The `mind meld` verb: a curated entry and the argument-driven entry point.

use super::*;

/// A `[discover].sources` entry and the curator that lists it.
#[derive(Clone, Copy)]
pub(crate) struct CuratedEntry<'a> {
    /// The curator source's identity (STO-82).
    pub(crate) curator: &'a str,
    /// The curator's `mind.toml`, for the entry's DSC-59 directives.
    pub(crate) toml_path: &'a std::path::Path,
    pub(crate) entry: &'a crate::discovery::mindfile::NestedSource,
}

/// Register one `[discover].sources` entry of `curator`, exactly as the meld
/// nested loop and the DSC-57 re-walk do (curate.md CUR-3).
///
/// Register-only: the entry's declared items are installed by the caller's
/// install pass (CUR-4), so this is the registration half alone. Returns how
/// many sources it added (0 when the entry was already registered, or was
/// skipped).
pub(crate) fn meld_curated_entry(
    paths: &Paths,
    registry: &mut Registry,
    target: CuratedEntry<'_>,
    policy: Option<&Policy>,
    prefer_ssh: bool,
    accept: crate::hook::Accept,
    skipped: &mut Vec<SkippedEntry>,
) -> Result<usize> {
    let CuratedEntry {
        curator,
        toml_path,
        entry,
    } = target;
    entry.validate(toml_path)?; // spec: DSC-64
    let curated = curated_config_for(entry, toml_path)?;
    let item_kind = entry.item_kind(toml_path)?; // spec: DSC-100
    let mut visited: HashSet<String> = registry
        .sources
        .iter()
        .map(|s| format!("{}|{}", s.name, s.url))
        .collect();
    // The curator's directive supplies the pin (DSC-65); there is no consumer
    // install hook or --full-history (DSC-121).
    meld_recursive(
        &mut MeldState {
            paths,
            registry,
            visited: &mut visited,
            policy,
            accept,
            prefer_ssh,
            skipped,
            accept_newer_mind: false, // spec: DSC-116 -- no one to ask; refuse
        },
        MeldRequest {
            alias: entry.effective_alias(), // spec: DSC-78
            // Non-interactive: `curate` has already taken the user's decision.
            yes: true,
            curated: Some(curated),
            item_kind,
            curated_by: Some(curator.to_string()), // spec: STO-82
            // spec: HOOK-142
            ..MeldRequest::new(&entry.source, &mut MeldProfiles::Curated(entry))
        },
    )
}

/// The `meld` verb end to end: register (or re-meld) the source, then run
/// the install offer the flags select (CLI-23, CLI-236, PROF-9..13). Shared
/// by the CLI dispatch and the probe TUI's meld input (TUI-77), so a TUI
/// meld takes exactly the flags and flow `mind meld` does.
pub fn meld_verb(paths: &Paths, args: crate::cli::MeldArgs, yes: bool, json: bool) -> Result<()> {
    let crate::cli::MeldArgs {
        repo,
        alias,
        roots,
        add_roots,
        flat_skills,
        full_history,
        pin,
        follow_branch,
        pin_tag,
        pin_ref,
        install_hook,
        accept,
        register_only,
        kind,
        learn_patterns,
        profiles,
        no_default_profile,
        all_profiles,
        recursive,
        force,
        overwrite,
        local,
        auto_update,
        home,
        lobe,
    } = args;
    let accept = accept.accept();
    // spec: HOME-4 -- `--home` must name an allowed home; it is checked before
    // anything is cloned, and governs every source this meld registers.
    let _home_scope = match home.as_deref() {
        Some(h) => Some(crate::paths::MeldHomeScope::set(crate::paths::MeldHome {
            home: paths.allowed_home(h, "--home")?,
            explicit: true,
        })),
        None => None,
    };
    // spec: HOOK-180 HOOK-183 -- an interactive meld holds its source install
    // hooks back for the one plan it asks before installing.
    let _plan = MeldPlanScope::enter(!json && crate::hook::is_tty());
    // spec: AUP-8 -- a bad level is refused before the clone.
    let grant = auto_update
        .as_deref()
        .map(parse_auto_update_grant)
        .transpose()?;
    // spec: HARN-20/HARN-21 -- `--local` restricts the install fan-out to
    // the registered project lobe containing the cwd; without it, plain
    // meld/learn inside such a lobe gets a one-line note that --local is
    // available. The guard lives for the whole arm so every install path
    // (fresh meld, re-meld, curated chain) is scoped.
    let _local_guard = apply_local_scope(paths, local)?;
    // spec: CLI-17, CLI-200..202 -- fold the pin flag (and deprecated
    // aliases) into one request; more than one is a structured
    // ConflictingPin error rather than a clap usage string.
    let pin = parse_pin_flags(pin, follow_branch, pin_tag, pin_ref)?;
    // spec: CLI-239 -- `--kind` declares a file link's item kind; a bad
    // value, or one passed with a plain repo spec, is refused before the
    // clone. Resolved after `repo` is defaulted below.
    // spec: CLI-236 -- reject an unusable `--learn` value before the
    // clone, so a typo does not leave a registered source behind.
    validate_learn_patterns(&learn_patterns)?;
    // spec: PROF-14 -- a malformed `--profile` name is refused before
    // the clone, for the same reason.
    let profile_names = crate::profile::parse_cli_names(&profiles)?;
    let profile_flags =
        crate::profile::flags_given(&profile_names, no_default_profile, all_profiles);
    let profile_selection = crate::profile::Selection {
        include_default: !no_default_profile,
        named: profile_names,
        all: all_profiles,
    };
    // CLI-25: no repo argument (or an explicit `.`/`./`) melds the
    // current directory. Resolve it to an absolute path so `parse_spec`
    // derives a sensible `local/<parent>/<dir>` identity.
    let repo = match repo.as_deref() {
        None | Some(".") | Some("./") => std::env::current_dir()
            .map_err(|e| crate::error::MindError::io(".", e))?
            .to_string_lossy()
            .into_owned(),
        Some(r) => r.to_string(),
    };
    let item_kind = parse_link_kind(kind, &repo)?;
    // spec: PROF-8 -- an item link is a single item: no profiles.
    if is_item_link_spec(&repo) {
        crate::profile::reject_on_item_link(&profile_flags)?;
    }
    // CLI-35: `--force` overwrites a conflicting target; otherwise a
    // conflict prompts on a TTY (Clobber::Prompt). spec: CLI-246 --
    // `--overwrite` accepts every conflict but, unlike `--force`, leaves the
    // HOOK-60 re-offer to the pending hooks.
    let clobber = if force {
        Clobber::Force
    } else if overwrite {
        Clobber::Overwrite
    } else {
        Clobber::Prompt
    };
    let flow = InstallFlow {
        yes,
        clobber,
        accept,
    };
    // spec: STO-58 -- the alias is part of the source identity, so the
    // instance a re-meld/install targets is `host/owner/repo@<alias>`.
    // Computed before `alias` is moved into meld/remeld.
    let source_ident = instance_name(&repo, alias.as_deref()).unwrap_or_else(|_| repo.clone());
    // CLI-12: re-melding an already-melded source is not an error; it
    // ensures the items are installed, else reports their status.
    let already_melded = is_melded(paths, &repo, alias.as_deref())?;
    // spec: LOBE-2 LOBE-7 -- a `--lobe` that is not allowed is refused before
    // the clone; recorded now so the meld below already honors it.
    // A relative one is taken against the `--home` given with it.
    let mut _lobe_scope = None;
    if let Some(l) = lobe.as_deref().map(str::trim).filter(|l| !l.is_empty()) {
        let lobe_home = if home.is_some() {
            crate::paths::meld_home()
                .home
                .unwrap_or_else(|| paths.mind_home.clone())
        } else {
            paths.home_of(&source_ident)
        };
        paths.resolve_lobe_in(&lobe_home, l, "--lobe")?;
        if !already_melded {
            _lobe_scope = Some(crate::paths::PendingLobeScope::set(&source_ident, l));
        }
    }
    if already_melded {
        // spec: HOME-8 -- `--home` on a melded source moves it, and the
        // sources and items that follow it, into that home.
        if home.is_some() {
            let requested = crate::paths::meld_home().home;
            move_to_home(paths, &source_ident, requested.as_deref(), yes, accept)?;
        }
        // spec: LOBE-7 -- `--lobe` on a melded source moves its links.
        if let Some(l) = lobe.as_deref() {
            set_lobe(paths, &source_ident, l, yes, accept)?;
        }
        // spec: CLI-206 -- name every discovery flag this invocation
        // carries; remeld() cannot apply any of them (it never
        // re-clones or re-registers) and reports so explicitly.
        let mut ignored_flags: Vec<&str> = Vec::new();
        if !roots.is_empty() {
            ignored_flags.push("--root");
        }
        if !add_roots.is_empty() {
            ignored_flags.push("--add-root");
        }
        if flat_skills {
            ignored_flags.push("--flat-skills");
        }
        if install_hook.is_some() {
            ignored_flags.push("--install-hook");
        }
        if item_kind.is_some() {
            ignored_flags.push("--kind");
        }
        // spec: DSC-121 -- `--full-history` is honored on a re-meld too.
        if full_history {
            enable_full_history(paths, &source_ident)?;
        }
        // spec: CLI-209 -- unlike the discovery flags above, `--pin`
        // IS honored on a re-meld: it re-pins the source instead of
        // being a silent no-op.
        remeld(
            paths,
            &repo,
            flow,
            RemeldOpts {
                alias,
                link_only: register_only,
                recursive,
                ignored_flags: &ignored_flags,
                pin,
                learn_patterns: &learn_patterns,
                // spec: PROF-16
                profile_flags: (!profile_flags.is_empty()).then_some(&profile_selection),
            },
        )?;
    } else {
        // spec: HOOK-142 -- the source's install hooks see the selection.
        let mut meld_profiles = if register_only {
            MeldProfiles::None
        } else {
            MeldProfiles::Consumer {
                selection: profile_selection.clone(),
                flags_given: !profile_flags.is_empty(),
                learning: !learn_patterns.is_empty(),
                yes,
                picked: None,
            }
        };
        let meld_sum = meld_with_profiles(
            paths,
            &repo,
            MeldOptions {
                alias,
                roots,
                add_roots,
                flat_skills,
                pin,
                install_hook,
                accept,
                item_kind,
            },
            &mut meld_profiles,
            yes, // spec: DSC-116
            full_history,
        )?;
        // spec: LOBE-7 -- record the consumer's lobe on the new source before
        // anything installs.
        if let Some(l) = lobe.as_deref().filter(|l| !l.trim().is_empty()) {
            set_lobe(paths, &source_ident, l, yes, accept)?;
        }
        // CLI-23: by default, offer to install the melded source's items
        // right away (preview + prompt). `--register-only` stops at registering.
        //
        // CLI-156: in json mode the entire meld+install outcome is folded
        // into ONE JSON object emitted here. Human output is unchanged.
        // spec: PROF-9 PROF-12 PROF-13 -- a profile flag, a source that
        // declares `default`, or a picker answer routes the install offer
        // through profiles; otherwise the CLI-23/CLI-236 paths run
        // unchanged (PROF-7). `meld` asked the picker before the source's
        // install hooks ran (HOOK-142).
        let picked = match meld_profiles {
            MeldProfiles::Consumer { picked, .. } => picked,
            _ => None,
        };
        let use_profiles = !register_only
            && (picked.is_some()
                || meld_uses_profiles(paths, &source_ident, !profile_flags.is_empty())?);
        if use_profiles {
            let selection = picked.unwrap_or(profile_selection);
            let req = ProfileInstall {
                source_name: &source_ident,
                selection: &selection,
                learn_patterns: &learn_patterns,
                only_missing_from_snapshot: false,
                replace: false,
            };
            let outcome = install_source_profiles(paths, &req, flow)?;
            let mut inst = outcome.installed_keys;
            if learn_patterns.is_empty() {
                inst.extend(install_curated_sources(
                    paths,
                    &source_ident,
                    recursive,
                    flow,
                )?);
            } else {
                note_learn_ignores_recursive(recursive);
            }
            if json {
                emit_meld_json_result(meld_sum, inst, outcome.pending, Some(outcome.enabled))?;
            }
        } else if !register_only {
            // Under `--json` every install below is silent and returns its
            // keys, folded into the one meld result (CLI-156).
            let outcome = if learn_patterns.is_empty() {
                let mut outcome = install_source_items(paths, &source_ident, flow)?;
                // DSC-54 installs only the top-level source by default. Walk the
                // curated chain and install each nested source the curator
                // flagged `install = true` (DSC-58), or every nested source with
                // `--recursive` (DSC-55).
                outcome.installed.extend(install_curated_sources(
                    paths,
                    &source_ident,
                    recursive,
                    flow,
                )?);
                outcome
            } else {
                // spec: CLI-236 -- the named subset only: the curated
                // chain (DSC-54/55/58) is not walked, since a pattern
                // selects within the source being melded. Say so when
                // `--recursive` was passed, rather than dropping it
                // silently (the CLI-206 ignored-flag discipline).
                note_learn_ignores_recursive(recursive);
                install_source_items_matching(paths, &source_ident, &learn_patterns, flow)?
            };
            if json {
                emit_meld_json_result(meld_sum, outcome.installed, outcome.pending, None)?;
            }
        } else if json {
            // register-only + json: register only, emit the meld result now.
            emit_meld_json_result(meld_sum, vec![], 0, None)?;
        }
    }
    // spec: HOOK-182 HOOK-183 -- hooks still held back (nothing to install,
    // `--register-only`, or every item already installed) get a hooks-only
    // plan of their own.
    if !meld_aborted() {
        ask_plan(paths, None, Vec::new())?;
    }
    if meld_aborted() {
        return Ok(());
    }
    apply_auto_update_grant(paths, &source_ident, grant, !already_melded, yes, json)?;
    // DSC-56: suggest `mind probe` after melding a curated super-source.
    maybe_probe_hint(paths, &source_ident)
}
