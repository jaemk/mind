// spec: LIFE-50
#[cfg(not(unix))]
compile_error!("mind runs on Linux and macOS; on Windows, build and run it under WSL");

// First: its macros are in scope only for the modules declared after it.
#[macro_use]
mod output;

mod auto_update;
mod cli;
mod commands;
mod config;
mod deps;
mod discovery;
mod error;
mod git;
mod hash;
mod hook;
mod ignore;
mod install;
mod json_stdout;
mod kind;
mod limits;
mod lock;
mod manifest;
mod namespace;
mod paths;
mod policy;
mod profile;
mod progress;
mod prompt;
mod render;
mod resolve;
mod review;
mod sanitize;
mod scaffold;
mod settings;
mod source;
mod state_version;
#[cfg(test)]
mod test_gen;
mod transaction;
mod tui;
mod unmanaged;
mod verb;
mod version;
mod workflow;

use clap::{CommandFactory, Parser};

use cli::{AutoUpdateCmd, Cli, Command, ConfigCmd, HooksCmd, LobesCmd, OnOff};
use error::{MindError, Result};
use paths::Paths;
use settings::MIND_MAX_METADATA_SIZE;
use verb::{
    LockMode, accept_hooks, is_dry_run, items_settle, json_reserves_stdout, lock_mode,
    probe_launches_tui, verb_name,
};

fn main() -> std::process::ExitCode {
    // spec: CLI-207 -- bare `mind` prints help on stdout and exits 0.
    // `arg_required_else_help` alone is not enough: clap renders the resulting
    // `DisplayHelpOnMissingArgumentOrSubcommand` to stderr and exits 2, which
    // is the usage-error shape, not the "here is what this tool does" shape a
    // first-time user typing `mind` should get.
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(e) if e.kind() == clap::error::ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand => {
            print!("{}", Cli::command().render_help());
            return exit_code(0);
        }
        // spec: CLI-281
        Err(e) => {
            let cmd = Cli::command();
            let verb = cli::removed::subcommand_of(&cmd, std::env::args_os().skip(1));
            cli::removed::with_replacement_tip(e, verb).exit()
        }
    };
    // Capture the json flag before `cli` is moved into `run`. Clap's parse
    // succeeded at this point, so cli.json is trustworthy.
    let json = cli.json;
    let code = match run(cli) {
        Ok(()) => {
            // spec: CLI-217 -- the single point stdout is written under `--json`.
            json_stdout::flush_pending();
            0
        }
        Err(err) => {
            if json {
                // spec: CLI-181 -- emit the error as a JSON envelope on stdout so
                // that scripts parsing stdout get a machine-readable reason. The
                // exit code is the error's own, as in text mode (CLI-175).
                // Plain-text stderr output is suppressed; the envelope carries
                // the full Display message.
                // spec: CLI-221 -- folds in any findings the verb recorded
                // before failing (e.g. `commands::review`'s hard findings)
                // as the envelope's `details` member.
                let envelope = json_stdout::build_error_envelope(err.kind(), &err.to_string());
                // spec: CLI-217 -- the envelope REPLACES any result a verb
                // recorded before failing, so stdout is one document either way.
                json_stdout::emit_instead(&envelope);
            } else {
                // Structured errors print their own Display; print the source chain too.
                // spec: CLI-181 -- without a cause the message already quotes.
                let mut said = err.to_string();
                eprintln!("error: {said}");
                let mut src = std::error::Error::source(&err);
                while let Some(e) = src {
                    let cause = e.to_string();
                    if !said.contains(&cause) {
                        eprintln!("  caused by: {cause}");
                        said = cause;
                    }
                    src = e.source();
                }
            }
            // spec: CLI-175 CLI-255 CLI-308 -- a hook failure or interruption,
            // and `review`'s findings, have their own codes, so a script can
            // tell them from other errors.
            err.exit_code()
        }
    };
    exit_code(code)
}

/// The exit code of a run that ended with `code`: an error when it would have
/// been 0 but not all of its output could be written.
// spec: CLI-294
fn exit_code(code: u8) -> std::process::ExitCode {
    let Some(err) = output::take_stdout_error() else {
        return code.into();
    };
    eprintln!("error: {err}");
    if code == 0 { err.exit_code() } else { code }.into()
}

fn run(cli: Cli) -> Result<()> {
    // Install the process-wide output context before any dispatch so that
    // render::ctx() returns real capabilities for all commands (including the
    // mutating verbs that read it internally). spec: CLI-150 CLI-151 CLI-154
    crate::render::set_ctx(crate::render::OutputCtx::detect(
        cli.json,
        cli.ascii,
        cli.verbose,
    ));
    // spec: PRG-2
    crate::progress::init(cli.json, cli.no_progress, cli.ascii);

    // spec: CLI-217 -- reserve stdout BEFORE anything can print to it, so the
    // guarantee does not depend on where in the verb the first line is written.
    if cli.json && json_reserves_stdout(&cli.command) {
        json_stdout::reserve();
    }

    let paths = Paths::resolve()?;

    // spec: DSC-103 DSC-104 -- install the metadata cap before any dispatch, so
    // every metadata read in this run uses one ceiling.
    //
    // The config file is consulted only when neither the flag nor the
    // environment supplied a value, and a config that will not parse falls back
    // to the default rather than failing here: verbs that never read config
    // (`completions`, `man`) must not start failing on a malformed one, and the
    // verbs that do read it report the parse error themselves, with the context
    // this early in the run does not have. (`recall` is NOT in that list: it
    // reads config through `unmanaged::scan` -> `Paths::agent_homes` ->
    // `Settings::config`.)
    //
    // An empty `MIND_MAX_METADATA_SIZE=` reads as unset, the shell convention,
    // rather than as an unparseable value. A value that is PRESENT but not
    // valid UTF-8 is neither unset nor a size, so it is reported rather than
    // collapsed into "absent" by `env::var`'s single `Err` for both -- silently
    // applying the default cap under a value the operator did set is exactly
    // the failure DSC-105 refuses (spec: DSC-111).
    //
    // The report waits for precedence, though (spec: DSC-104): an undecodable
    // value is refused only when the environment is the origin that would have
    // been USED. A junk-but-decodable value is never even parsed when the flag
    // is present (`config::resolve_metadata_limit_detail` picks one origin and parses
    // only that), so refusing the undecodable one earlier would make the
    // flag-outranks-the-environment rule depend on which bytes happen to be in
    // a variable the flag was supposed to override.
    //
    // spec: DSC-113 -- `completions` and `man` read no metadata at all, so the
    // whole resolution is skipped for them: a malformed flag, environment
    // variable, or config value must not stop a shell from loading its
    // completion script or a user from reading the manual.
    if !matches!(cli.command, Command::Completions { .. } | Command::Man) {
        // `evolve` reads no source metadata either, and it is the remedy for a
        // config or state file a newer mind wrote, so those cannot block it.
        if !matches!(cli.command, Command::Evolve { .. }) {
            install_metadata_limit(&cli, &paths)?;
        }
        configure_hook_log(&cli, &paths);
        // spec: POL-70 -- read quietly here; the verb's own load reports
        // permission warnings and parse errors.
        git::set_forbid_insecure_transport(paths.settings().forbids_insecure_transport());
        // spec: POL-79 -- before the lock, so nothing has run or changed yet.
        // A policy that cannot be read is the verb's own load to report.
        hook::set_accept_hooks_off(paths.settings().forbids_accept_hooks());
        if accept_hooks(&cli.command) != hook::Accept::default() {
            commands::refuse_accept_hooks(&paths)?;
        }
    }

    // spec: STO-40 STO-41 STO-42
    // Completions and man touch no persisted state: skip the lock. All other
    // commands acquire the lock (shared or exclusive) before reading or writing.
    let dry_run = is_dry_run(&cli.command);
    match lock_mode(&cli.command, cli.json, cli.ascii) {
        LockMode::None => dispatch(cli, &paths),
        LockMode::Exclusive => {
            let mut lock = lock::open(&paths)?;
            let _guard = lock.write()?;
            transaction::recover(&paths)?;
            // spec: LIFE-59 LIFE-62 -- one transaction per mutating command:
            // committed by each manifest save and at a successful end, rolled
            // back when the command fails.
            let tx = transaction::begin(&paths);
            let result = dispatch(cli, &paths);
            tx.settle(&result)?;
            result
        }
        LockMode::Shared => {
            let mut lock = lock::open(&paths)?;
            loop {
                {
                    let _guard = lock.read()?;
                    if !transaction::pending(&paths)? {
                        return dispatch(cli, &paths);
                    }
                    // spec: STO-87 LIFE-61
                    if dry_run {
                        transaction::refuse_pending(&paths)?;
                    }
                }
                let _guard = lock.write()?;
                transaction::recover(&paths)?;
            }
        }
    }
}

/// Set up this run's hook results (HOOK-163..HOOK-165): the history file and
/// its cap from the `hook-history` key, and output logging from `--hook-log`,
/// else the `hook-log` key. A config that will not parse leaves the defaults
/// (history on, no logs), with a warning when it names a hook key.
// spec: HOOK-164 HOOK-165
fn configure_hook_log(cli: &Cli, paths: &Paths) {
    // spec: HOOK-164 -- not every verb reads config for anything else (a
    // source's `hooks run` does not), so when the file names a hook key, say
    // here that it was not applied rather than drop it silently.
    let cfg = paths.settings().config().unwrap_or_else(|e| {
        let names_hook_key = paths.settings().config_text().is_some_and(|t| {
            t.contains("hook-history")
                || t.contains("hook_history")
                || t.contains("hook-log")
                || t.contains("hook_log")
        });
        if names_hook_key {
            eprintln!("warning: hook settings in config.toml not applied, using the defaults: {e}");
        }
        config::Config::default()
    });
    let cap = cfg.hook_history.unwrap_or(hook::log::DEFAULT_HISTORY);
    // Anchored like a named directory, so a relative `MIND_HOME` still gives
    // absolute log paths (HOOK-165) and the ownership check compares like with
    // like (HOOK-166).
    let owned = owned_dir(paths);
    let owned_logs = owned.clone();
    let history = hook::log::anchor(&hook::log::history_file(&paths.mind_home));
    // Clap refuses an empty `--hook-log=`.
    let logs = match &cli.hook_log {
        // spec: CLI-256
        _ if cli.no_hook_log => None,
        Some(None) => Some(owned),
        // `--hook-log=~/x` needs the `=`, and the shell leaves a `~` after
        // one unexpanded, so expand it here as the config key is (CLI-252).
        Some(Some(dir)) => Some(hook::log::anchor(&commands::expand_tilde(
            &dir.to_string_lossy(),
        ))),
        None => hook::log::config_logs(cfg.hook_log.as_ref(), &owned, &paths.mind_home),
    };
    // spec: HOOK-170 -- the flag names logs to keep, so it also turns logging
    // on (to the owned directory) when nothing else did; the config key only
    // shapes logging that is on.
    let logs = match (logs, cli.hook_log_keep) {
        (None, Some(_)) => Some(owned_dir(paths)),
        (logs, _) => logs,
    };
    let keep = cli.hook_log_keep.or(cfg.hook_log_keep).unwrap_or_default();
    hook::log::configure(hook::log::RunConfig {
        verb: verb_name(&cli.command).to_string(),
        history: (cap > 0).then_some((history, cap)),
        logs,
        keep,
        owned_logs,
    });
}

/// The owned log directory, anchored (HOOK-165, HOOK-166).
fn owned_dir(paths: &Paths) -> std::path::PathBuf {
    hook::log::anchor(&hook::log::owned_logs_dir(&paths.mind_home))
}

/// Resolve this run's metadata cap from the flag, the environment, and the
/// config key (DSC-104), install it, and record where it came from (CLI-241).
/// Warns when a zero-valued spelling turned the cap off (DSC-110).
fn install_metadata_limit(cli: &Cli, paths: &Paths) -> Result<()> {
    let env_raw = paths.settings().env().max_metadata_size();
    let env = match &env_raw {
        None => None,
        Some(raw) => match raw.to_str() {
            Some(text) => Some(text.to_string()).filter(|v| !v.trim().is_empty()),
            // Undecodable and the environment IS the origin (no flag): refuse,
            // naming it. With a flag present it is overridden and dropped, the
            // same fate a junk-but-decodable value meets.
            None if cli.max_metadata_size.is_none() => {
                return Err(MindError::BadMetadataSize {
                    origin: MIND_MAX_METADATA_SIZE.to_string(),
                    msg: "the value is not valid UTF-8".to_string(),
                });
            }
            None => None,
        },
    };
    let configured = if cli.max_metadata_size.is_none() && env.is_none() {
        match paths.settings().config() {
            Ok(c) => c.max_metadata_size,
            // spec: DSC-104 -- a config that will not parse falls back to the
            // default cap, unless it names the cap key: then it is the origin
            // that would have been used, and silently applying the default
            // under a value the operator set is refused (DSC-105).
            Err(e) => {
                let names_cap = paths.settings().config_text().is_some_and(|t| {
                    t.contains("max-metadata-size") || t.contains("max_metadata_size")
                });
                if names_cap {
                    return Err(e);
                }
                None
            }
        }
    } else {
        None
    };
    let (limit, origin) = config::resolve_metadata_limit_detail(
        cli.max_metadata_size.as_deref(),
        env.as_deref(),
        configured.as_deref(),
    )?;
    limits::set_metadata_size_limit(limit);
    // spec: DSC-110 -- a zero spelling is "no ceiling", which is more often a
    // typo for a small cap than a choice; say so on stderr (never stdout, so a
    // `--json` document stays parseable) and keep going. The words `unlimited`
    // and `none` say it on purpose and stay silent.
    if let Some(raw) = origin.raw()
        && config::zero_turns_cap_off(raw)
    {
        eprintln!(
            "warning: {} value '{}' is zero, which turns mind's metadata cap off (no ceiling); \
             write 'unlimited' to do that on purpose, or give a size to keep a cap",
            origin.label(),
            sanitize::strip_ansi(raw)
        );
    }
    config::set_metadata_limit_origin(origin);
    Ok(())
}

/// Run the verb, then offer the items hooks it made pending (HOOK-191): the
/// manifest is snapshotted before a verb that can change installed items, and
/// a source whose items differ afterwards has its pending items hooks offered
/// once. A verb that fails offers none; a later `upgrade` catches up.
// spec: HOOK-191
fn dispatch(mut cli: Cli, paths: &Paths) -> Result<()> {
    // spec: CLI-262 HOOK-191 -- resolve `upgrade`'s positional target before
    // the settle scope is taken, so `mind upgrade <source>` catches up that
    // source's pending items hooks as `--source <source>` does.
    if let Command::Upgrade { item, source, .. } = &mut cli.command {
        let (i, s) = commands::upgrade_target(paths, item.take(), source.take())?;
        *item = i;
        *source = s;
    }
    let settle = items_settle(&cli.command);
    // spec: HOOK-198 -- the verb's plan answer covers the items hooks the
    // settle below offers, so the answers outlive the verb's own scope.
    let _answers = settle.as_ref().map(|_| hook::consent::scope());
    let before = settle.as_ref().map(|_| hook::items::snapshot(paths));
    dispatch_verb(cli, paths)?;
    if let (Some((verb, scope, accept)), Some(before)) = (settle, before) {
        hook::items::settle(paths, &before, verb, &scope, accept)?;
    }
    // spec: HOOK-200
    if let Some(note) = hook::log::skipped_note(&hook::log::records()) {
        render::note(note);
    }
    Ok(())
}

fn dispatch_verb(cli: Cli, paths: &Paths) -> Result<()> {
    // Global flags sourced before the match moves cli.command.
    let json = cli.json;
    let yes = cli.yes;
    let ascii = cli.ascii;
    match cli.command {
        Command::Meld(args) => commands::meld_verb(paths, args, yes, json),
        Command::InitSource {
            path,
            template,
            marketplace,
            flat_skills,
            namespace,
        } => commands::init_source(
            path.as_deref(),
            template,
            marketplace,
            flat_skills,
            namespace,
        ),
        Command::Unmeld {
            name,
            keep_items,
            dry_run,
            uninstall_hook,
            accept,
        } => {
            if dry_run {
                commands::unmeld_preview(paths, &name, keep_items, accept.accept(), uninstall_hook)
            } else {
                commands::unmeld(
                    paths,
                    &name,
                    keep_items,
                    yes,
                    accept.accept(),
                    uninstall_hook,
                )
            }
        }
        Command::Learn {
            item,
            all,
            pin,
            kind,
            dry_run,
            force,
            overwrite,
            accept,
            local,
            profiles,
            no_default_profile,
            all_profiles,
            home,
            lobe,
        } => {
            // spec: PROF-33 -- `--profile` with no value lists the source's
            // profiles; an empty value beside named ones is ignored.
            let list_profiles = !profiles.is_empty()
                && profiles.iter().all(|p| p.trim().is_empty())
                && !all_profiles;
            let profiles: Vec<String> = profiles
                .into_iter()
                .filter(|p| !p.trim().is_empty())
                .collect();
            let profile_names = crate::profile::parse_cli_names(&profiles)?;
            let profile_flags =
                crate::profile::flags_given(&profile_names, no_default_profile, all_profiles);
            // spec: HARN-20/HARN-21 -- scope the install to the project lobe when
            // `--local`; guard held for the whole arm (URL, dry-run, glob paths).
            let _local_guard = commands::apply_local_scope(paths, local)?;
            let flow = commands::InstallFlow {
                yes,
                // spec: CLI-246 -- `--overwrite` accepts every conflict.
                clobber: if force {
                    commands::Clobber::Force
                } else if overwrite {
                    commands::Clobber::Overwrite
                } else {
                    commands::Clobber::Prompt
                },
                accept: accept.accept(),
            };
            // spec: LNK-6 -- a deep tree/blob URL one-shots: register the
            // item-link instance, then install its skill. spec: CLI-200 -- `--pin`
            // freezes the link's ref while registering.
            // spec: CLI-297 -- with or without its `https://`.
            if item.contains("://") || commands::is_item_link_spec(&item) {
                // spec: PROF-8 -- an item link is a single item: no profiles.
                crate::profile::reject_on_item_link(&profile_flags)?;
                let item_kind = commands::parse_link_kind(kind, &item)?;
                return commands::learn_link(
                    paths,
                    &item,
                    commands::LinkOpts {
                        pin,
                        item_kind,
                        home: home.as_deref(),
                        lobe: lobe.as_deref(),
                    },
                    dry_run,
                    flow,
                );
            }
            // spec: HOME-12 LOBE-7 -- `--home` and `--lobe` only apply to a
            // source `learn` registers.
            for (flag, given) in [("--home", home.is_some()), ("--lobe", lobe.is_some())] {
                if given {
                    eprintln!(
                        "note: {flag} is ignored for '{}'; it applies only to a deep tree/blob URL",
                        crate::sanitize::strip_ansi(&item)
                    );
                }
            }
            // spec: CLI-239 -- `--kind` describes an item link's file, so a
            // plain item ref (which names an already-melded source's item, whose
            // kind is already known) is a usage error, not a silent no-op.
            if let Some(k) = kind {
                return Err(crate::error::MindError::BadKindFlag {
                    value: k.to_kind().as_str().to_string(),
                    reason: format!(
                        "'{}' is an item ref, not an item link; --kind applies to a deep \
                         tree/blob URL only",
                        crate::sanitize::strip_ansi(&item)
                    ),
                });
            }
            // spec: CLI-200 -- `--pin` only applies to a deep-link URL; for a
            // plain item ref (an already-melded source) it is a no-op, noted here.
            if pin {
                eprintln!(
                    "note: --pin is ignored for '{}'; it applies only to a deep tree/blob URL",
                    crate::sanitize::strip_ansi(&item)
                );
            }
            if no_default_profile && !json {
                eprintln!(
                    "note: --no-default-profile changes nothing for learn, which enables only \
                     the profiles it names"
                );
            }
            if list_profiles {
                return commands::list_profiles(paths, Some(&item), json);
            }
            // spec: PROF-17 -- `learn <source> --profile/--all-profiles`
            // installs those profiles of an already-melded source.
            if !profile_names.is_empty() || all_profiles {
                let selection = crate::profile::Selection {
                    include_default: false,
                    named: profile_names,
                    all: all_profiles,
                };
                return commands::learn_source_profiles(paths, &item, &selection, dry_run, flow);
            }
            // CLI-36: `--all` rewrites the ref into the `<source>#*` selector.
            let item = if all {
                resolve::all_selector(&item)?
            } else {
                item
            };
            commands::learn(paths, &item, dry_run, flow)?;
            // spec: PROF-20 -- a by-name learn marks the item explicit.
            if !all && !dry_run {
                commands::mark_learned_explicit(paths, &item)?;
            }
            Ok(())
        }
        Command::Forget {
            item,
            unmanaged,
            force: _,
            dry_run,
            dropped: _,
            profile: Some(profile),
            accept,
        } if !unmanaged && dry_run => commands::forget_source_profile_preview(
            paths,
            item.as_deref().unwrap_or_default(),
            &profile,
            accept.accept(),
        ),
        Command::Forget {
            item,
            unmanaged: false,
            profile: Some(profile),
            accept,
            ..
        } => commands::forget_source_profile(
            paths,
            item.as_deref().unwrap_or_default(),
            &profile,
            yes,
            accept.accept(),
        ),
        Command::Forget {
            item,
            unmanaged,
            force,
            dry_run,
            dropped,
            profile: _,
            accept,
        } => {
            if dry_run {
                commands::forget_preview(
                    paths,
                    item.as_deref(),
                    unmanaged,
                    dropped,
                    accept.accept(),
                )
            } else {
                commands::forget(
                    paths,
                    item.as_deref(),
                    unmanaged,
                    dropped,
                    yes,
                    force,
                    accept.accept(),
                )
            }
        }
        // spec: CLI-261
        Command::Prune {
            source,
            dry_run,
            accept,
        } => {
            if dry_run {
                commands::prune_preview(paths, source.as_deref(), accept.accept())
            } else {
                commands::prune(paths, source.as_deref(), yes, accept.accept())
            }
        }
        Command::Sync {
            source,
            upgrade,
            skip_new,
            ignore_new,
            accept,
        } => {
            // spec: LIFE-55
            let new_items = commands::NewItems::from_flags(skip_new, ignore_new);
            commands::sync_with_selector(
                paths,
                source.as_deref(),
                upgrade.then_some(new_items),
                yes,
                accept.accept(),
            )
        }
        Command::Upgrade {
            item,
            source,
            no_sync,
            dry_run,
            allow_breaking,
            skip_new,
            ignore_new,
            accept,
        } => {
            let accept = accept.accept();
            // spec: AUP-21
            if !json && !dry_run {
                auto_update::show_unshown(paths);
            }
            // spec: CLI-262 - `dispatch` already resolved a target naming no
            // installed item but a melded source to that `--source` filter.
            commands::upgrade(
                paths,
                commands::UpgradeOpts {
                    item_ref: item.as_deref(),
                    // spec: CLI-169 - default syncs first; --no-sync skips the
                    // fetch, and a dry run reads the current checkouts (CLI-263).
                    no_sync: no_sync || dry_run,
                    // spec: CLI-244 - scope the sync and the pass to one source.
                    sources: source
                        .as_deref()
                        .map_or(commands::SourceScope::All, commands::SourceScope::Filter),
                    preview: dry_run,
                    // spec: VER-63
                    allow_breaking,
                    // spec: LIFE-55
                    new_items: commands::NewItems::from_flags(skip_new, ignore_new),
                    ..commands::UpgradeOpts::new(yes && !dry_run, accept)
                },
            )
        }
        Command::Evolve { check, version } => commands::evolve::run(paths, check, yes, version),
        Command::Recall {
            sources,
            item,
            kind,
            source,
            tree,
            profiles,
        } => {
            // spec: AUP-21
            if !json {
                auto_update::show_unshown(paths);
            }
            // spec: PROF-31
            if let Some(source_ref) = profiles {
                return commands::list_profiles(paths, source_ref.as_deref(), json);
            }
            commands::recall(
                paths,
                sources,
                item.as_deref(),
                kind.map(|k| k.to_kind()),
                source.as_deref(),
                json,
                tree,
            )
        }
        Command::Probe {
            query,
            kind,
            source,
            no_tui,
        } => {
            if probe_launches_tui(no_tui, json, ascii) {
                // TUI mode: the interactive browser manages its own locks.
                // spec: TUI-2
                tui::run(
                    paths,
                    query.as_deref(),
                    kind.map(|k| k.to_kind()),
                    source.as_deref(),
                )
            } else {
                // Fallback listing mode.
                // spec: TUI-2
                commands::probe(
                    paths,
                    query.as_deref(),
                    kind.map(|k| k.to_kind()),
                    source.as_deref(),
                    json,
                )
            }
        }
        Command::Review {
            target,
            alias,
            policy,
            fix,
        } => {
            if let Some(p) = policy {
                commands::review_policy_dispatch(&p)
            } else {
                // CLI-26: no <target> (or an explicit `.`/`./`) reviews the
                // current directory, resolved to an absolute path so a local
                // source is identified.
                let target = match target.as_deref() {
                    None | Some(".") | Some("./") => std::env::current_dir()
                        .map_err(|e| crate::error::MindError::io(".", e))?
                        .to_string_lossy()
                        .into_owned(),
                    Some(t) => t.to_string(),
                };
                commands::review(paths, &target, alias, fix)
            }
        }
        Command::Introspect { fix } => commands::introspect(paths, fix, json),
        Command::Config { action } => match action {
            ConfigCmd::Show => commands::config_show(paths),
            ConfigCmd::Lobes { action } => match action {
                LobesCmd::Add {
                    path,
                    preset,
                    subdir,
                    snapshot,
                    force,
                } => commands::lobe_add_resolved(
                    paths,
                    path.as_deref(),
                    preset.as_deref(),
                    subdir.as_deref(),
                    snapshot,
                    force,
                    "config lobes add",
                ),
                LobesCmd::List => commands::lobe_list(paths),
                LobesCmd::Detect => commands::lobe_detect(paths, yes),
                LobesCmd::Remove {
                    path,
                    snapshot,
                    unlink,
                } => {
                    let links = match (snapshot, unlink) {
                        (true, _) => commands::LobeLinks::Freeze,
                        (_, true) => commands::LobeLinks::Remove,
                        _ => commands::LobeLinks::Leave,
                    };
                    commands::lobe_remove(paths, &path, links)
                }
            },
            ConfigCmd::AutoUpdate { state, every } => {
                commands::config_auto_update(paths, state == OnOff::On, &every)
            }
        },
        Command::AutoUpdate {
            action:
                AutoUpdateCmd::Run {
                    if_stale,
                    background,
                },
        } => commands::auto_update_run(paths, if_stale.as_deref(), background, json),
        Command::LinkProject {
            dir,
            preset,
            subdir,
            snapshot,
            force,
        } => {
            // Default preset is devin (spec: HARN-11 CLI-198).
            let preset_name = preset.as_deref().unwrap_or("devin");
            let (effective_preset, effective_subdir) = if subdir.is_some() {
                (None, subdir.as_deref())
            } else {
                (Some(preset_name), None)
            };
            commands::lobe_add_resolved(
                paths,
                dir.as_deref(),
                effective_preset,
                effective_subdir,
                snapshot,
                force,
                "link-project",
            )
        }
        Command::Absorb {
            item_ref,
            to,
            force,
        } => commands::absorb(paths, &item_ref, to, force, yes),
        Command::Hooks { action } => match action {
            HooksCmd::Run {
                target,
                event,
                force,
                accept,
            } => commands::hooks_run::run(paths, &target, event, force, accept.accept()),
            HooksCmd::List { target } => commands::hooks_run::list(paths, &target),
            HooksCmd::History {
                target,
                failed,
                outcome,
                event,
                since,
                limit,
                show,
            } => commands::hooks_run::history(
                paths,
                &commands::hooks_run::HistoryQuery {
                    target,
                    failed,
                    outcomes: outcome,
                    events: event,
                    since,
                    limit,
                    show,
                },
            ),
        },
        // spec: CUR-1 -- one pass over every registered curator.
        Command::Curate {
            check,
            prune,
            no_sync,
            adopt,
            accept,
        } => commands::curate::run(
            paths,
            commands::curate::CurateFlags {
                check,
                // spec: CUR-9 -- the global `--yes` is the apply gate, as it is
                // for every other prompting verb.
                yes,
                prune,
                no_sync,
                adopt,
                accept: accept.accept(),
            },
        ),
        Command::Dump {
            output,
            whole_sources,
            ranges,
        } => commands::dump::run(paths, output, whole_sources, ranges),
        Command::Completions { shell } => commands::completions(shell),
        Command::Man => commands::man(),
    }
}

#[cfg(test)]
mod tests;
