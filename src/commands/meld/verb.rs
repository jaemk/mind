//! The `mind meld` verb: a curated entry and the argument-driven entry point.

use super::*;
use crate::commands::pin::PinRequest;
use crate::kind::ItemKind;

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
            alias: entry.namespace.clone(), // spec: DSC-39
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

/// What `meld_verb` works out from the flags before it clones or re-melds.
struct Target {
    repo: String,
    /// The instance a re-meld or install targets.
    source_ident: String,
    /// Whether the source was given by its registered name (CLI-289).
    by_name: bool,
    flow: InstallFlow,
    json: bool,
    /// Whether any profile flag was given.
    profile_flags: bool,
}

/// The `meld` verb end to end: register (or re-meld) the source, then run
/// the install offer the flags select (CLI-23, CLI-236, PROF-9..13). Shared
/// by the CLI dispatch and the probe TUI's meld input (TUI-77), so a TUI
/// meld takes exactly the flags and flow `mind meld` does.
pub fn meld_verb(
    paths: &Paths,
    mut args: crate::cli::MeldArgs,
    yes: bool,
    json: bool,
) -> Result<()> {
    let accept = args.accept.accept();
    // spec: HOME-4 -- `--home` must name an allowed home; it is checked before
    // anything is cloned, and governs every source this meld registers.
    let _home_scope = match args.home.as_deref() {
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
    let grant = args
        .auto_update
        .as_deref()
        .map(parse_auto_update_grant)
        .transpose()?;
    // spec: HARN-20/HARN-21 -- `--local` restricts the install fan-out to
    // the registered project lobe containing the cwd; without it, plain
    // meld/learn inside such a lobe gets a one-line note that --local is
    // available. The guard lives for the whole verb so every install path
    // (fresh meld, re-meld, curated chain) is scoped.
    let _local_guard = apply_local_scope(paths, args.local)?;
    // spec: CLI-17 CLI-200 CLI-201
    let pin = parse_pin_flag(args.pin.take())?;
    // spec: CLI-236 -- reject an unusable `--learn` value before the
    // clone, so a typo does not leave a registered source behind.
    validate_learn_patterns(&args.learn_patterns)?;
    // spec: PROF-14 -- a malformed `--profile` name is refused before
    // the clone, for the same reason.
    let profile_names = crate::profile::parse_cli_names(&args.profiles)?;
    let profile_flags =
        crate::profile::flags_given(&profile_names, args.no_default_profile, args.all_profiles);
    let selection = crate::profile::Selection {
        include_default: !args.no_default_profile,
        named: profile_names,
        all: args.all_profiles,
    };
    // CLI-25: no repo argument (or an explicit `.`/`./`) melds the
    // current directory. Resolve it to an absolute path so `parse_spec`
    // derives a sensible `local/<parent>/<dir>` identity.
    let repo = match args.repo.as_deref() {
        None | Some(".") | Some("./") => std::env::current_dir()
            .map_err(|e| crate::error::MindError::io(".", e))?
            .to_string_lossy()
            .into_owned(),
        Some(r) => r.to_string(),
    };
    let named = named_instance(paths, &repo)?;
    let by_name = named.is_some();
    let repo = match named {
        Some((spec, alias)) => {
            args.alias = args.alias.or(alias);
            spec
        }
        None => repo,
    };
    // spec: CLI-239 -- `--kind` declares a file link's item kind; a bad
    // value, or one passed with a plain repo spec, is refused before the
    // clone.
    let item_kind = parse_link_kind(args.kind.take(), &repo)?;
    // spec: PROF-8 -- an item link is a single item: no profiles.
    if is_item_link_spec(&repo) {
        crate::profile::reject_on_item_link(&profile_flags)?;
    }
    // CLI-35: `--force` overwrites a conflicting target; otherwise a
    // conflict prompts on a TTY (Clobber::Prompt). spec: CLI-246 --
    // `--overwrite` accepts every conflict but, unlike `--force`, leaves the
    // HOOK-60 re-offer to the pending hooks.
    let clobber = if args.force {
        Clobber::Force
    } else if args.overwrite {
        Clobber::Overwrite
    } else {
        Clobber::Prompt
    };
    // spec: STO-58 -- the alias is part of the source identity, so the
    // instance a re-meld/install targets is `host/owner/repo@<alias>`.
    let source_ident = instance_name(&repo, args.alias.as_deref()).unwrap_or_else(|_| repo.clone());
    // CLI-12: re-melding an already-melded source is not an error; it
    // ensures the items are installed, else reports their status.
    let already_melded = is_melded(paths, &repo, args.alias.as_deref())?;
    let target = Target {
        repo,
        source_ident,
        by_name,
        flow: InstallFlow {
            yes,
            clobber,
            accept,
        },
        json,
        profile_flags: !profile_flags.is_empty(),
    };
    let _lobe_scope = pending_lobe(paths, &args, &target.source_ident, already_melded)?;
    if already_melded {
        meld_again(paths, args, &target, pin, item_kind, &selection)?;
    } else {
        meld_new(paths, args, &target, pin, item_kind, selection)?;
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
    apply_auto_update_grant(
        paths,
        &target.source_ident,
        grant,
        !already_melded,
        yes,
        json,
    )?;
    // DSC-56: suggest `mind probe` after melding a curated super-source.
    maybe_probe_hint(paths, &target.source_ident)
}

/// The repo spec and namespace of the melded source named exactly `name`.
// spec: CLI-289
fn named_instance(paths: &Paths, name: &str) -> Result<Option<(String, Option<String>)>> {
    let registry = Registry::load(paths)?;
    let Some(source) = registry.find(name) else {
        return Ok(None);
    };
    let spec = match (&source.pin, &source.commit) {
        _ if source.item_path.is_none() => Some(source.url.clone()),
        // A link's ref is one URL segment (LNK-3).
        (Pin::FollowBranch(r) | Pin::Tag(r) | Pin::Ref(r), _) if !r.contains('/') => {
            crate::commands::dump::link_url(source, r)
        }
        (_, Some(commit)) => crate::commands::dump::link_url(source, commit),
        _ => None,
    };
    let alias = source.as_alias.clone();
    // The spec is only a stand-in for the name, so it must lead back to it.
    Ok(spec
        .filter(|s| instance_name(s, alias.as_deref()).is_ok_and(|n| n == name))
        .map(|s| (s, alias)))
}

// spec: LOBE-2 LOBE-7 -- a `--lobe` that is not allowed is refused before the
// clone; on a new source it is recorded now so the meld already honors it. A
// relative one is taken against the `--home` given with it.
fn pending_lobe(
    paths: &Paths,
    args: &crate::cli::MeldArgs,
    source_ident: &str,
    already_melded: bool,
) -> Result<Option<crate::paths::PendingLobeScope>> {
    let Some(l) = args
        .lobe
        .as_deref()
        .map(str::trim)
        .filter(|l| !l.is_empty())
    else {
        return Ok(None);
    };
    let lobe_home = if args.home.is_some() {
        crate::paths::meld_home()
            .home
            .unwrap_or_else(|| paths.mind_home.clone())
    } else {
        paths.home_of(source_ident)
    };
    paths.resolve_lobe_in(&lobe_home, l, "--lobe")?;
    Ok((!already_melded).then(|| crate::paths::PendingLobeScope::set(source_ident, l)))
}

/// Re-meld a source that is already melded.
fn meld_again(
    paths: &Paths,
    args: crate::cli::MeldArgs,
    target: &Target,
    pin: PinRequest,
    item_kind: Option<ItemKind>,
    selection: &crate::profile::Selection,
) -> Result<()> {
    let Target {
        ref repo,
        ref source_ident,
        by_name,
        flow,
        profile_flags,
        ..
    } = *target;
    // spec: HOME-8 -- `--home` on a melded source moves it, and the sources and
    // items that follow it, into that home.
    if args.home.is_some() {
        let requested = crate::paths::meld_home().home;
        move_to_home(
            paths,
            source_ident,
            requested.as_deref(),
            flow.yes,
            flow.accept,
        )?;
    }
    // spec: LOBE-7 -- `--lobe` on a melded source moves its links.
    if let Some(l) = args.lobe.as_deref() {
        set_lobe(paths, source_ident, l, flow.yes, flow.accept)?;
    }
    // spec: CLI-206 -- name every discovery flag this invocation carries;
    // remeld() cannot apply any of them (it never re-clones or re-registers)
    // and reports so explicitly.
    let ignored_flags: Vec<&str> = [
        (!args.roots.is_empty(), "--root"),
        (!args.add_roots.is_empty(), "--add-root"),
        (args.flat_skills, "--flat-skills"),
        (args.install_hook.is_some(), "--install-hook"),
        (item_kind.is_some(), "--kind"),
    ]
    .into_iter()
    .filter_map(|(given, flag)| given.then_some(flag))
    .collect();
    // spec: DSC-121 -- `--full-history` is honored on a re-meld too.
    if args.full_history {
        enable_full_history(paths, source_ident)?;
    }
    // spec: CLI-209 -- unlike the discovery flags above, `--pin` IS honored on
    // a re-meld: it re-pins the source instead of being a silent no-op.
    remeld(
        paths,
        repo,
        flow,
        RemeldOpts {
            alias: args.alias,
            by_name,
            link_only: args.register_only,
            recursive: args.recursive,
            ignored_flags: &ignored_flags,
            pin,
            learn_patterns: &args.learn_patterns,
            // spec: PROF-16
            profile_flags: profile_flags.then_some(selection),
        },
    )
}

/// Meld a new source, then run its install offer unless `--register-only`.
fn meld_new(
    paths: &Paths,
    args: crate::cli::MeldArgs,
    target: &Target,
    pin: PinRequest,
    item_kind: Option<ItemKind>,
    selection: crate::profile::Selection,
) -> Result<()> {
    let Target {
        ref repo,
        ref source_ident,
        flow,
        json,
        profile_flags,
        ..
    } = *target;
    // spec: HOOK-142 -- the source's install hooks see the selection.
    let mut meld_profiles = if args.register_only {
        MeldProfiles::None
    } else {
        MeldProfiles::Consumer {
            selection: selection.clone(),
            flags_given: profile_flags,
            learning: !args.learn_patterns.is_empty(),
            yes: flow.yes,
            picked: None,
        }
    };
    let summary = meld_with_profiles(
        paths,
        repo,
        MeldOptions {
            alias: args.alias,
            roots: args.roots,
            add_roots: args.add_roots,
            flat_skills: args.flat_skills,
            pin,
            install_hook: args.install_hook,
            accept: flow.accept,
            item_kind,
        },
        &mut meld_profiles,
        flow.yes, // spec: DSC-116
        args.full_history,
    )?;
    // spec: LOBE-7 -- record the consumer's lobe on the new source before
    // anything installs.
    if let Some(l) = args.lobe.as_deref().filter(|l| !l.trim().is_empty()) {
        set_lobe(paths, source_ident, l, flow.yes, flow.accept)?;
    }
    // CLI-23: by default, offer to install the melded source's items right
    // away (preview + prompt). `--register-only` stops at registering.
    if args.register_only {
        if json {
            emit_meld_json_result(summary, vec![], 0, None)?;
        }
        return Ok(());
    }
    // spec: PROF-9 PROF-12 PROF-13 -- a profile flag, a source that declares
    // `default`, or a picker answer routes the install offer through profiles;
    // otherwise the CLI-23/CLI-236 paths run unchanged (PROF-7). `meld` asked
    // the picker before the source's install hooks ran (HOOK-142).
    let picked = match meld_profiles {
        MeldProfiles::Consumer { picked, .. } => picked,
        _ => None,
    };
    // CLI-156: in json mode the entire meld+install outcome is folded into ONE
    // JSON object. Human output is unchanged.
    if picked.is_some() || meld_uses_profiles(paths, source_ident, profile_flags)? {
        let selection = picked.unwrap_or(selection);
        install_profiles(
            paths,
            target,
            &selection,
            &args.learn_patterns,
            args.recursive,
            summary,
        )
    } else {
        install_items(paths, target, &args.learn_patterns, args.recursive, summary)
    }
}

fn install_profiles(
    paths: &Paths,
    target: &Target,
    selection: &crate::profile::Selection,
    learn_patterns: &[String],
    recursive: bool,
    summary: MeldSummary,
) -> Result<()> {
    let req = ProfileInstall {
        source_name: &target.source_ident,
        selection,
        learn_patterns,
        only_missing_from_snapshot: false,
        replace: false,
    };
    let outcome = install_source_profiles(paths, &req, target.flow)?;
    let mut installed = outcome.installed_keys;
    if learn_patterns.is_empty() {
        installed.extend(install_curated_sources(
            paths,
            &target.source_ident,
            recursive,
            target.flow,
        )?);
    } else {
        note_learn_ignores_recursive(recursive);
    }
    if target.json {
        emit_meld_json_result(summary, installed, outcome.pending, Some(outcome.enabled))?;
    }
    Ok(())
}

fn install_items(
    paths: &Paths,
    target: &Target,
    learn_patterns: &[String],
    recursive: bool,
    summary: MeldSummary,
) -> Result<()> {
    let source_ident = &target.source_ident;
    let flow = target.flow;
    // Under `--json` every install below is silent and returns its keys.
    let outcome = if learn_patterns.is_empty() {
        let mut outcome = install_source_items(paths, source_ident, flow)?;
        // DSC-54 installs only the top-level source by default. Walk the
        // curated chain and install each nested source the curator flagged
        // `install = true` (DSC-58), or every nested source with
        // `--recursive` (DSC-55).
        outcome.installed.extend(install_curated_sources(
            paths,
            source_ident,
            recursive,
            flow,
        )?);
        outcome
    } else {
        // spec: CLI-236 -- the named subset only: the curated chain
        // (DSC-54/55/58) is not walked, since a pattern selects within the
        // source being melded. Say so when `--recursive` was passed, rather
        // than dropping it silently (the CLI-206 ignored-flag discipline).
        note_learn_ignores_recursive(recursive);
        install_source_items_matching(paths, source_ident, learn_patterns, flow)?
    };
    if target.json {
        emit_meld_json_result(summary, outcome.installed, outcome.pending, None)?;
    }
    Ok(())
}
