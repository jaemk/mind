//! The nested subcommands of `config` and `hooks`.

use super::*;

#[derive(Debug, Subcommand)]
pub enum ConfigCmd {
    /// Print the current config and where the file lives.
    Show,

    /// Manage agent homes ("lobes") - the directories items are linked into.
    // spec: CLI-172 - the former `target` alias is removed.
    Lobes {
        #[command(subcommand)]
        action: LobesCmd,
    },

    /// Install (`on`) or remove (`off`) the auto-update trigger.
    ///
    /// The trigger is a Claude Code `SessionStart` hook, in each Claude lobe's
    /// `settings.json`, that runs `mind auto-update run` in the background.
    // spec: AUP-20
    #[command(name = "auto-update")]
    AutoUpdate {
        /// Whether to install the trigger or remove it.
        #[arg(value_enum)]
        state: OnOff,

        /// How often the trigger may run (`30m`, `12h`, `1d`).
        #[arg(long, value_name = "DURATION", default_value = "1d")]
        every: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum LobesCmd {
    /// Add an agent home, by path or by a `--preset <name>` harness preset.
    ///
    /// With `--preset`, the lobe is the preset's directory under `[base]`. For a global
    /// preset (gemini, codex, universal, devin-cli) the default base is `~`; for
    /// a project preset (devin, windsurf) the default base is cwd. An explicit
    /// positional `base`
    /// overrides the default. With `--subdir <REL>` (no preset), the lobe path is
    /// `[base]/<REL>` with a skill-only kinds filter; base defaults to cwd.
    // spec: HARN-10 CLI-199
    Add {
        /// Base directory for the lobe.
        ///
        /// With `--preset`, the lobe is the preset's directory under `base`; with `--subdir`,
        /// `base/<REL>`; as a bare argument, the lobe IS the directory (all kinds, no filter). A
        /// leading `~` is expanded. Omitting this for a project preset defaults to cwd; omitting it
        /// with no preset and no `--subdir` is an error: `add` needs a path or `--preset <name>`.
        // spec: CLI-311
        #[arg(value_parser = NonEmptyStringValueParser::new())]
        path: Option<String>,

        /// Add a known harness preset (gemini, codex, universal, devin, devin-cli, windsurf;
        /// windsurf is the legacy name for devin's project lobe).
        ///
        /// Resolves the lobe path and kinds filter from the preset definition. May be combined with
        /// a positional base directory.
        #[arg(long, value_name = "NAME")]
        preset: Option<String>,

        /// Lobe subdirectory under the base (or cwd when base is omitted).
        /// The lobe path is `base/<REL>` with a skill-only kinds filter.
        /// Conflicts with `--preset`.
        #[arg(long, value_name = "REL", conflicts_with = "preset")]
        subdir: Option<String>,

        /// Write frozen real-file copies of installed items instead of registering a managed lobe.
        ///
        /// No config entry is created. A colliding target blocks the copy unless `--force` is also
        /// given.
        #[arg(long)]
        snapshot: bool,

        /// Overwrite a colliding target: a snapshot file, or a foreign file
        /// blocking backfill of already-installed items into a newly added lobe.
        #[arg(short = 'f', long)]
        force: bool,
    },

    /// List configured agent homes.
    List,

    /// Detect installed agent homes (lobes) and offer to add their presets.
    /// Honors the global `-y`/`--yes` flag to add without prompting.
    Detect,

    /// Remove an agent home.
    Remove {
        /// The configured directory to drop. With `--unlink`, also one dropped
        /// earlier that still holds links.
        // spec: CLI-311
        #[arg(value_parser = NonEmptyStringValueParser::new())]
        path: String,

        /// Before removing the config entry, convert symlinks confined under this lobe to frozen
        /// real-file copies of the store content (detach mode).
        ///
        /// The links are stripped from the manifest and the entry is dropped from config. Without
        /// this flag or `--unlink`, symlinks are left in place and the lobe is simply unregistered.
        // spec: HARN-12 CLI-199
        #[arg(long)]
        snapshot: bool,

        /// Also remove the symlinks mind made under this lobe. Files that are
        /// not mind's stay.
        // spec: HARN-30
        #[arg(long, conflicts_with = "snapshot")]
        unlink: bool,
    },
}

/// Subcommands of `mind hooks`.
// spec: CLI-194 CLI-195 CLI-196
#[derive(Debug, Subcommand)]
pub enum HooksCmd {
    /// Run a source's or item's hooks on demand, outside meld/learn/forget/upgrade.
    ///
    /// `<target>` is a source FILTER (e.g. `repo`, `owner/repo`, or a glob
    /// like `'*'`) or an item ref `<source>#<item>` (e.g. `agents#skill:scan`).
    /// There is no ambiguity check: a filter matching several sources, or an
    /// item ref matching several items, runs the hook for each in turn.
    ///
    /// For a source or item target with `--event install` (the default) or
    /// `--event update`, only *pending* hooks run by default -- those that
    /// never ran or did not run at the current commit. `--force` re-runs every
    /// install or update hook regardless, for both a source target and an item
    /// target. Uninstall hooks (source or item) carry no recorded run state and
    /// always run.
    ///
    /// Every hook goes through the same disclosure and consent prompt as an
    /// automatic run; it never runs more silently than meld/learn would run it.
    // spec: CLI-194 CLI-195
    #[command(after_help = "\
EXAMPLES:
    mind hooks run owner/repo                    # pending install hooks
    mind hooks run owner/repo --rerun            # every install hook again
    mind hooks run 'owner/*' --event update      # update hooks, every matching source
    mind hooks run owner/repo --event uninstall
    mind hooks run 'owner/repo#skill:scan'       # one item's install hooks
    mind hooks run 'owner/repo#tool:cli' --event build
    mind hooks run owner/repo --accept-hooks=install --hook-log")]
    Run {
        /// The hook target: a source filter (e.g. `repo`, `owner/repo`, `'*'`)
        /// or an item ref `<source>#<item>` (e.g. `agents#skill:scan`).
        target: String,

        /// The lifecycle event to run (default: install).
        ///
        /// `install`, `update`, and `uninstall` are valid for source and item targets.
        /// `build` is valid only for an item target and re-installs the item
        /// through the transactional path (stage, expand, build, swap), leaving
        /// the existing copy untouched if the build fails. `items` is valid only
        /// for a source target.
        #[arg(long, value_enum, default_value = "install")]
        event: HookEventArg,

        /// Re-run every install or update hook even if it was already recorded at the current
        /// commit, mirroring `meld --force`.
        ///
        /// It is for lost outputs or transient failures, and applies to a source and an item
        /// target.
        ///
        /// No effect on `--event uninstall` or `--event build`, neither of which filters by a
        /// recorded commit. `--rerun` is a visible alias that names this flag's actual meaning here
        /// more directly than the borrowed `--force`.
        // spec: CLI-228
        #[arg(short = 'f', long, visible_alias = "rerun")]
        force: bool,

        // spec: CLI-250
        #[command(flatten)]
        accept: AcceptHooksArgs,
    },

    /// List the hooks for a source or item without running any.
    ///
    /// For a source target, shows all hooks declared in the source's `mind.toml`
    /// with their event, required/optional flag, and command; for recorded
    /// source install and update hooks, also shows whether the hook is pending
    /// and the commit it last ran at. Also lists any hooks declared by the
    /// source's installed items, including a tool's build hook.
    ///
    /// For an item ref `<source>#<item>`, shows only that item's hooks.
    ///
    /// Under each hook it also shows the hook's last result from the hook
    /// history (`mind hooks history`), when there is one.
    // spec: CLI-196
    #[command(after_help = "\
EXAMPLES:
    mind hooks list owner/repo
    mind hooks list 'owner/*'
    mind hooks list 'owner/repo#skill:scan'
    mind hooks list owner/repo --json")]
    List {
        /// The hook target: a source filter or `<source>#<item>` item ref.
        target: String,
    },

    /// Show recent hook results: what ran, how it exited, and where its
    /// output was saved.
    ///
    /// Reads `~/.mind/hooks/history.jsonl`, which keeps the newest
    /// `hook-history` results (default 100; `0` turns it off), oldest first.
    /// Every hook mind considers is recorded, including ones skipped or
    /// declined. Output is saved only for runs with `--hook-log` (or the
    /// `hook-log` config key).
    // spec: CLI-253 HOOK-167
    #[command(after_help = "\
EXAMPLES:
    mind hooks history
    mind hooks history owner/repo --failed
    mind hooks history 'owner/*' --limit 10
    mind hooks history 'owner/repo#skill:scan' --limit 5
    mind hooks history 'source:host/owner/repo#skills/x'
    mind hooks history --event update --outcome skipped,declined --since 7d
    mind hooks history owner/repo --failed --limit 1 --show
    mind hooks history --json")]
    History {
        /// Only results for this source filter (e.g. `repo`, `owner/repo`,
        /// `'*'`) or item ref `<source>#<item>`.
        target: Option<String>,

        /// Only hooks that failed (the same as `--outcome failed`).
        #[arg(long)]
        failed: bool,

        /// Only hooks with these outcomes, comma-separated.
        // spec: CLI-254
        #[arg(long, value_enum, value_delimiter = ',', value_name = "OUTCOMES")]
        outcome: Vec<crate::hook::log::Outcome>,

        /// Only hooks for these events, comma-separated.
        // spec: CLI-254
        #[arg(
            long,
            value_delimiter = ',',
            value_name = "EVENTS",
            value_parser = ["install", "update", "uninstall", "build", "items"]
        )]
        event: Vec<String>,

        /// Only results from this recent: a duration (`30m`, `2h`, `7d`) or a
        /// UTC date or time (`2026-10-28`, `2026-10-28T14:00`).
        // spec: CLI-254
        #[arg(long, value_name = "WHEN")]
        since: Option<String>,

        /// Show at most this many results (the newest).
        #[arg(long, value_name = "N")]
        limit: Option<usize>,

        /// Print each shown result's saved output after it.
        // spec: HOOK-169
        #[arg(long)]
        show: bool,
    },
}
