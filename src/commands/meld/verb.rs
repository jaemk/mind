//! The `mind meld` verb: a curated entry and the argument-driven entry point.

use super::*;
use crate::commands::pin::PinRequest;
use crate::kind::ItemKind;

/// Register one source `curator` lists, exactly as the meld nested loop and the
/// DSC-57 re-walk do (curate.md CUR-3).
///
/// Register-only: the entry's declared items are installed by the caller's
/// install pass (CUR-4), so this is the registration half alone. Returns how
/// many sources it added (0 when the entry was already registered, or was
/// skipped).
pub(crate) fn meld_curated_entry(
    paths: &Paths,
    registry: &mut Registry,
    curator: &str,
    listed: &ListedSource,
    accept: crate::hook::Accept,
    skipped: &mut Vec<SkippedEntry>,
) -> Result<usize> {
    let policy = paths.settings().policy()?;
    let mut visited: HashSet<String> = registry
        .sources
        .iter()
        .map(|s| format!("{}|{}", s.name, s.url))
        .collect();
    let mut st = MeldState {
        paths,
        registry,
        visited: &mut visited,
        policy: policy.as_ref(),
        accept,
        prefer_ssh: paths.settings().config()?.ssh,
        skipped,
        accept_newer_mind: false, // spec: DSC-116 -- no one to ask; refuse
    };
    // Non-interactive: `curate` has already taken the user's decision.
    let profiles = &mut MeldProfiles::Curated(&listed.entry); // spec: HOOK-142
    match meld_listed(&mut st, curator, listed, profiles, true, &HashSet::new())? {
        ListedMeld::Registered(added) => Ok(added),
        ListedMeld::AuthSkipped | ListedMeld::Skipped => Ok(0),
    }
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
    /// `--auto-update`, recorded before anything installs.
    grant: Option<AutoUpdateGrant>,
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
    let registry = Registry::load(paths)?;
    // spec: CLI-289 -- the exact name of a melded source is that source, or
    // under another `--namespace` another instance of its repo.
    let named = registry.find(&repo);
    let named_ident = named
        .filter(|s| {
            let given = args.alias.as_deref();
            given.is_none_or(|a| a == s.as_alias.as_deref().unwrap_or_default())
        })
        .map(|s| s.name.clone());
    let repo = match named {
        Some(source) => {
            args.alias = args.alias.or(source.as_alias.clone());
            spec_of(source).unwrap_or(repo)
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
    let source_ident = match named_ident {
        Some(name) => name,
        None => instance_name(paths, &registry, &repo, args.alias.as_deref())?,
    };
    // CLI-12: re-melding an already-melded source is not an error; it
    // ensures the items are installed, else reports their status.
    let already_melded = registry.find(&source_ident).is_some();
    let target = Target {
        repo,
        source_ident,
        by_name: named.is_some(),
        flow: InstallFlow {
            yes,
            clobber,
            accept,
        },
        json,
        profile_flags: !profile_flags.is_empty(),
        grant,
    };
    let _lobe_scope = pending_lobe(paths, &args, &target.source_ident, already_melded)?;
    if already_melded {
        meld_again(paths, args, &target, pin, item_kind, &selection)?;
    } else {
        meld_new(paths, args, &target, pin, item_kind, selection)?;
    }
    let ask_level = !already_melded && grant.is_none() && !yes && !json && crate::hook::is_tty();
    // spec: HOOK-182 HOOK-183 -- hooks still held back (nothing to install,
    // `--register-only`, or every item already installed) get a hooks-only
    // plan of their own.
    if !meld_aborted() {
        ask_plan(paths, None, Vec::new())?;
    }
    if meld_aborted() {
        return Ok(());
    }
    // spec: AUP-9
    if ask_level {
        ask_auto_update(paths, &target.source_ident)?;
    }
    // DSC-56: suggest `mind probe` after melding a curated super-source.
    maybe_probe_hint(paths, &target.source_ident)
}

/// A repo spec for a melded source. `None` for an item link at a ref no URL can
/// carry that has no commit on record.
fn spec_of(source: &crate::source::Source) -> Option<String> {
    match (&source.pin, &source.commit) {
        _ if source.item_path.is_none() => Some(source.url.clone()),
        // A link's ref is one URL segment (LNK-3).
        (Pin::FollowBranch(r) | Pin::Tag(r) | Pin::Ref(r), _) if !r.contains('/') => {
            crate::commands::dump::link_url(source, r)
        }
        (_, Some(commit)) => crate::commands::dump::link_url(source, commit),
        _ => None,
    }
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
        grant,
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
        source_ident,
        flow,
        RemeldOpts {
            spec: (!by_name).then_some(repo),
            link_only: args.register_only,
            recursive: args.recursive,
            ignored_flags: &ignored_flags,
            pin,
            grant,
            learn_patterns: &args.learn_patterns,
            // spec: PROF-16
            profile_flags: profile_flags.then_some(selection),
        },
    )
}

/// Refuse a new source nobody can be asked about before it is cloned, so a
/// script's `meld` does not pass having installed nothing. `--yes` installs,
/// and `--register-only`, or `--no-default-profile` with nothing else to
/// install, asks nothing.
// spec: CLI-306
fn refuse_unanswerable(
    args: &crate::cli::MeldArgs,
    target: &Target,
    selection: &crate::profile::Selection,
) -> Result<()> {
    let installs_nothing = args.register_only
        || (selection.is_nothing() && args.learn_patterns.is_empty() && !args.recursive);
    if target.flow.yes || installs_nothing || meld_can_ask() {
        return Ok(());
    }
    Err(MindError::meld_unconfirmed(&target.source_ident))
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
        grant,
        ..
    } = *target;
    refuse_unanswerable(&args, target, &selection)?;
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
    // spec: AUP-8
    if let Some(grant) = grant {
        grant_auto_update(paths, source_ident, grant)?;
    }
    // CLI-23: by default, offer to install the melded source's items right
    // away (preview + prompt). `--register-only` stops at registering.
    if args.register_only {
        if json {
            print_json(&meld_result(summary))?;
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
    let mut result = meld_result(summary);
    result.add_installed(&outcome.installed_keys);
    result.profiles = Some(outcome.enabled);
    let mut chain = Ok(());
    if learn_patterns.is_empty() {
        let source = &target.source_ident;
        chain = if selection.is_nothing() && !recursive {
            install_curated_if_asked(paths, source, target.flow, &mut result)
        } else {
            install_curated_sources(paths, source, recursive, target.flow, &mut result)
        };
    } else {
        note_learn_ignores_recursive(recursive);
    }
    finish_meld(result, chain)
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
    let mut result = meld_result(summary);
    // Under `--json` every install below is silent and returns its keys.
    if !learn_patterns.is_empty() {
        // spec: CLI-236 -- the named subset only: the curated chain
        // (DSC-54/55/58) is not walked, since a pattern selects within the
        // source being melded. Say so when `--recursive` was passed, rather
        // than dropping it silently (the CLI-206 ignored-flag discipline).
        note_learn_ignores_recursive(recursive);
        let keys = install_source_items_matching(paths, source_ident, learn_patterns, flow)?;
        result.add_installed(&keys);
        return finish_meld(result, Ok(()));
    }
    result.add_installed(&install_source_items(paths, source_ident, flow)?);
    // DSC-54 installs only the top-level source by default. Walk the curated
    // chain and install each nested source the curator flagged `install = true`
    // (DSC-58), or every nested source with `--recursive` (DSC-55).
    let chain = install_curated_sources(paths, source_ident, recursive, flow, &mut result);
    finish_meld(result, chain)
}
