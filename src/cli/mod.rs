//! The `mind` command-line surface.
//!
//! Verbs use a knowledge metaphor:
//!   meld   -> connect to a source repo
//!   learn  -> install an item
//!   forget -> remove an item
//!   sync   -> refresh source catalogs
//!   upgrade -> upgrade installed items
//!   evolve -> upgrade the mind binary itself
//!   recall -> show what's installed
//!   probe  -> find available items
//!   introspect -> diagnose drift

use clap::{Parser, Subcommand, ValueEnum};

mod meld_args;
mod subcommands;

pub use meld_args::*;
pub use subcommands::*;

/// The lifecycle event for `mind hooks run --event`.
// spec: CLI-195
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum HookEventArg {
    /// Run install hooks (default). Valid for source and item targets.
    Install,
    /// Run update hooks: what runs at `upgrade` in place of the install hooks.
    /// Valid for source and item targets.
    /// Not `mind update`, which is the alias of `sync` and runs no hooks.
    Update,
    /// Run uninstall hooks. Valid for source and item targets.
    Uninstall,
    /// Re-install the item through the transactional build path (stage, build,
    /// swap). Valid for item targets only; a source has no build hook.
    Build,
    /// Run items hooks: the source hooks that see its whole installed set.
    /// Valid for source targets only.
    Items,
}

/// A hook event `--accept-hooks` may name.
// spec: CLI-250 HOOK-194
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum AcceptEventArg {
    Install,
    Update,
    Uninstall,
    Build,
    Items,
}

/// `--accept-hooks`, shared by every verb that runs hooks, plus the hidden
/// `--dangerously-skip-*` spellings it replaced.
// spec: CLI-250 CLI-251
#[derive(Debug, Clone, Default, PartialEq, Eq, clap::Args)]
pub struct AcceptHooksArgs {
    /// Run hooks without the safety prompt: every hook, or only those for the
    /// listed events (`--accept-hooks=install,update,uninstall,build,items`). This
    /// executes arbitrary code from the source; only use it for a source you
    /// trust. Without it, a non-TTY run skips each hook and prints a note.
    #[arg(
        long,
        value_name = "EVENTS",
        value_enum,
        num_args = 0..=1,
        require_equals = true,
        value_delimiter = ','
    )]
    pub accept_hooks: Option<Vec<AcceptEventArg>>,

    /// Deprecated: `--accept-hooks=install,update,uninstall`.
    #[arg(long, hide = true)]
    pub dangerously_skip_install_hook_check: bool,

    /// Deprecated: `--accept-hooks=install,update,uninstall`.
    #[arg(long, hide = true)]
    pub dangerously_skip_hook_check: bool,

    /// Deprecated: `--accept-hooks=build`.
    #[arg(long, hide = true)]
    pub dangerously_skip_build_hook_check: bool,
}

impl AcceptHooksArgs {
    /// The events these flags accept. A bare `--accept-hooks` accepts every
    /// event; each legacy flag accepts what it gated before the rename.
    pub fn accept(&self) -> crate::hook::Accept {
        use crate::hook::Accept;
        let mut accept = match &self.accept_hooks {
            None => Accept::default(),
            Some(events) if events.is_empty() => Accept::ALL,
            Some(events) => {
                let mut a = Accept::default();
                for e in events {
                    match e {
                        AcceptEventArg::Install => a.install = true,
                        AcceptEventArg::Update => a.update = true,
                        AcceptEventArg::Uninstall => a.uninstall = true,
                        AcceptEventArg::Build => a.build = true,
                        AcceptEventArg::Items => a.items = true,
                    }
                }
                a
            }
        };
        if self.dangerously_skip_install_hook_check || self.dangerously_skip_hook_check {
            accept.install = true;
            accept.update = true;
            accept.uninstall = true;
        }
        if self.dangerously_skip_build_hook_check {
            accept.build = true;
        }
        accept
    }
}

use crate::kind::ItemKind;

/// An item kind as accepted on the command line
/// (`--kind skill|agent|rule|command|workflow|tool|resource`).
#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum KindArg {
    Skill,
    Agent,
    Rule,
    Command,
    // spec: WF-6 -- a plain comment, not a doc comment: clap renders a doc
    // comment on a value variant as its help text.
    Workflow,
    Tool,
    Resource,
}

impl KindArg {
    pub fn to_kind(self) -> ItemKind {
        match self {
            KindArg::Skill => ItemKind::Skill,
            KindArg::Agent => ItemKind::Agent,
            KindArg::Rule => ItemKind::Rule,
            KindArg::Command => ItemKind::Command,
            KindArg::Workflow => ItemKind::Workflow,
            KindArg::Tool => ItemKind::Tool,
            KindArg::Resource => ItemKind::Resource,
        }
    }
}

/// A file item link's kind, as declared on the command line (`meld`/`learn
/// --kind agent|rule|command`, CLI-239). Narrower than [`KindArg`] (no
/// `skill`/`tool`: a file link can never resolve to a directory kind, LNK-21)
/// so an invalid value is rejected by clap before any clone, with real shell
/// completions, rather than parsed by hand and only caught after a clone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum LinkKindArg {
    Agent,
    Rule,
    Command,
}

impl LinkKindArg {
    pub fn to_kind(self) -> ItemKind {
        match self {
            LinkKindArg::Agent => ItemKind::Agent,
            LinkKindArg::Rule => ItemKind::Rule,
            LinkKindArg::Command => ItemKind::Command,
        }
    }
}

// spec: CLI-207 -- with no arguments, print full help to stdout and exit 0
// (clap's default for a required subcommand with no arguments is a usage
// error on stderr at exit 2). `command` stays a required (non-Option) enum:
// bare `mind` still does not launch the TUI (TUI-1/TUI-2), it prints help.
#[derive(Debug, Parser)]
#[command(
    name = "mind",
    version,
    about = "A manager for agent tooling: skills, agents, rules, commands, workflows, and tools.",
    propagate_version = true,
    arg_required_else_help = true
)]
pub struct Cli {
    /// Emit machine-readable JSON instead of formatted text. `dump`,
    /// `completions`, `man`, and `init-source` emit their own artifact
    /// (a TOML/script/roff/manifest document) regardless of this flag.
    #[arg(long, global = true, help_heading = "Global options")]
    pub json: bool,

    /// Skip confirmation prompts (assume yes).
    #[arg(short = 'y', long, global = true, help_heading = "Global options")]
    pub yes: bool,

    /// Force plain ASCII output (no color, no Unicode glyphs).
    #[arg(long, global = true, help_heading = "Global options")]
    pub ascii: bool,

    /// Emit extra advisory output (e.g. unguarded-reference warnings on meld).
    #[arg(short = 'v', long, global = true, help_heading = "Global options")]
    pub verbose: bool,

    /// Draw no progress spinner on stderr.
    ///
    /// By default a slow step (a clone, a fetch, a source refresh) shows a
    /// one-line spinner on stderr when stderr is a terminal. `MIND_PROGRESS`
    /// set to `never` does the same as this flag; `always` draws it even
    /// off a terminal.
    // spec: PRG-2
    #[arg(long, global = true, help_heading = "Global options")]
    pub no_progress: bool,

    /// Ceiling on every metadata file `mind` reads from a source: a `mind.toml`,
    /// an item's frontmatter, a plugin or marketplace manifest, a workflow's
    /// `meta` (default 8MiB).
    ///
    /// Takes a byte count (`16777216`), a suffixed size (`32MiB`, `512KiB`,
    /// `16MB`), or `unlimited` or `none` for no ceiling. A zero value (`0`,
    /// `0B`, `0MiB`) also turns the cap off, with a warning; prefer
    /// `unlimited` to do that on purpose. Raise it for a source with a
    /// legitimately large metadata file; lower it to bound how much a source
    /// you do not trust can make `mind` allocate while scanning it. The flag
    /// applies to this invocation only; set the `max-metadata-size` config key
    /// or `MIND_MAX_METADATA_SIZE` to make a value last (this flag outranks
    /// both).
    // spec: CLI-240 DSC-110
    #[arg(
        long,
        global = true,
        value_name = "SIZE",
        help_heading = "Global options"
    )]
    pub max_metadata_size: Option<String>,

    /// Save each hook's output to a log file, while still showing it.
    ///
    /// Bare, logs go under `~/.mind/hooks/logs` and are deleted when their
    /// entry leaves the hook history (`mind hooks history`). With a
    /// directory (`--hook-log=DIR`, a leading `~` expanded), logs go there
    /// and are never deleted, unless DIR is inside `~/.mind/hooks/logs`.
    /// A logged hook's output is piped rather than written straight to the
    /// terminal, so a tool that colors its output or draws progress bars
    /// only on a terminal will not. The `hook-log` config key makes this
    /// the default.
    // spec: CLI-252 HOOK-165
    #[arg(
        long,
        global = true,
        value_name = "DIR",
        num_args = 0..=1,
        require_equals = true,
        help_heading = "Global options"
    )]
    pub hook_log: Option<Option<std::path::PathBuf>>,

    /// Save no hook output logs for this run, whatever the `hook-log`
    /// config key says.
    // spec: CLI-256
    #[arg(
        long,
        global = true,
        conflicts_with_all = ["hook_log", "hook_log_keep"],
        help_heading = "Global options"
    )]
    pub no_hook_log: bool,

    /// Which hook logs to keep: `all`, or `failed` to delete a successful
    /// hook's log as soon as it exits.
    ///
    /// Turns logging on for this run when neither `--hook-log` nor the
    /// `hook-log` config key did. The `hook-log-keep` config key sets the
    /// default.
    // spec: HOOK-170
    #[arg(
        long,
        global = true,
        value_enum,
        value_name = "WHICH",
        help_heading = "Global options"
    )]
    pub hook_log_keep: Option<crate::hook::log::LogKeep>,

    #[command(subcommand)]
    pub command: Command,
}

// Parsed once per process, so the `Meld` variant's size costs nothing;
// boxing it would only add indirection at every `MeldArgs` use (TUI-77).
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Meld with a source repo and install its items (prompts to install; use `--register-only` to skip).
    // spec: CLI-173
    #[command(
        visible_alias = "add",
        after_help = "\
EXAMPLES:
    mind meld owner/repo
    mind meld https://github.com/owner/repo --namespace acme
    mind meld owner/repo --learn review --yes
    mind meld . --register-only"
    )]
    Meld(MeldArgs),

    /// Scaffold a `mind.toml` and report the references among a source's items.
    ///
    /// For source maintainers: discovers the items the repo offers, reports which
    /// items reference which siblings, and creates a starter `mind.toml` if none
    /// exists. With `--template`, also rewrites bare sibling references into
    /// `{{ns:}}` tokens so the source stays resolvable under a prefix.
    InitSource {
        /// The source repo directory (default the current directory).
        path: Option<String>,

        /// Rewrite bare sibling references into `{{ns:name}}` tokens. This edits
        /// the repo's item files; it is heuristic, so review the result. Like
        /// `review --fix`, it leaves `.js` files (workflows) alone.
        #[arg(long)]
        template: bool,

        /// Generate `.claude-plugin/marketplace.json` for Claude plugin
        /// compatibility. Skipped if the file already exists.
        #[arg(long)]
        marketplace: bool,

        /// Set `flat-skills = true` in `[source]` in `mind.toml` and use flat
        /// skill layout for discovery. With `--marketplace`, populates the
        /// `skills` array in the generated manifest.
        #[arg(long)]
        flat_skills: bool,

        /// Override the plugin name / `[source].namespace` written to `mind.toml`
        /// and the marketplace manifest `name` field.
        // spec: CLI-163 - short moved to -N (uppercase).
        #[arg(short = 'N', long)]
        namespace: Option<String>,
    },

    /// Unmeld a source, uninstalling every item the source installed.
    ///
    /// Unmelds a source and uninstalls every item the source installed; use
    /// `--keep-items` to keep them.
    ///
    /// It always asks before removing anything, defaulting to no; `--yes`
    /// skips the question and is required without a terminal.
    ///
    /// `<name>` is a REF: it must resolve to exactly one source. It may be the
    /// full `host/owner/repo` or an unambiguous trailing suffix (e.g. `repo`
    /// or `owner/repo`); a non-glob name matching more than one source errors
    /// instead of guessing. A glob (`*`, `?`, `[`) removes every matching
    /// source. Contrast `sync`'s `[source]`, which is a FILTER: it may match
    /// several sources even without a glob, and every match is acted on.
    // spec: CLI-174 - long_about leads with the uninstall default.
    // spec: CLI-172 - the former `detach` alias is removed.
    // spec: CLI-230 - `remove`/`rm` visible aliases, for symmetry with learn's
    // install/uninstall aliases.
    #[command(visible_aliases = ["remove", "rm"], after_help = "\
EXAMPLES:
    mind unmeld github.com/acme/agents
    mind unmeld acme/agents --keep-items
    mind unmeld '*agents' --yes")]
    Unmeld {
        /// The source ref (see `mind recall --sources`): must resolve to
        /// exactly one source, unless it is a glob.
        name: String,

        /// Remove only the source, leaving its installed items in place (the
        /// opt-out from the default item removal, mirroring `meld --register-only`).
        // spec: CLI-166 - canonical name; --unlink-only is a hidden deprecated alias.
        #[arg(long, alias = "unlink-only")]
        keep_items: bool,

        /// Preview the sources and items to remove, without running hooks.
        #[arg(short = 'n', long)]
        dry_run: bool,

        /// Supply or override the source's uninstall hook: a shell command run
        /// in the clone before the source is removed. Replaces the source's
        /// declared uninstall hook(s); the override is shown loudly in the prompt.
        #[arg(long, value_name = "CMD")]
        uninstall_hook: Option<String>,

        // spec: CLI-227 CLI-250
        #[command(flatten)]
        accept: AcceptHooksArgs,
    },

    /// Install items into every configured agent home (default ~/.claude).
    ///
    /// The item ref may be exact, or a glob to install many: `'*'` for everything,
    /// `'skill:*'` for all skills, `'owner/repo#*'` for all of one source.
    ///
    /// When selecting a subset of a source's items, `learn` also installs the
    /// intra-source `{{ns:}}` dependencies those items reference (the closure),
    /// printing a dependency tree and prompting before installing; `--dry-run`
    /// previews the closure without installing anything and `--yes` skips the prompt.
    // spec: CLI-172
    #[command(
        visible_alias = "install",
        after_help = "\
EXAMPLES:
    mind learn review
    mind learn 'skill:*'
    mind learn owner/repo --all"
    )]
    Learn {
        /// Item ref or glob: `name`, `skill:name`, `owner/repo#name`, `'review*'`, `'*'`.
        /// Also accepts a deep tree/blob URL to one item
        /// (`https://host/owner/repo/tree/<ref>/<path>` for a skill,
        /// `.../blob/<ref>/<file>.md` for one agent, rule, or command): the repo
        /// registers as a single-item source and the item installs in one step.
        item: String,

        /// Install every item of the source named by the ref. Shorthand for the
        /// `<source>#*` selector; rejected if the ref already has a `#` selector.
        #[arg(long, conflicts_with_all = ["profiles", "all_profiles"])]
        all: bool,

        /// Install this profile of the source named by the ref (an
        /// already-melded source, selected as for `--all`) and add it to the
        /// source's enabled profiles (repeatable; a comma-separated list is
        /// accepted). Only the named profiles are installed; `default` is not
        /// added. The dependency-closure prompt and `--dry-run` apply as for
        /// any `learn`. With no NAME, lists the source's profiles instead of
        /// installing anything.
        // spec: PROF-17 PROF-33
        #[arg(
            long = "profile",
            value_name = "NAME",
            num_args = 0..=1,
            default_missing_value = ""
        )]
        profiles: Vec<String>,

        /// Accepted for symmetry with `meld`; `learn` never enables the
        /// `default` profile on its own, so it changes nothing here.
        // spec: PROF-17
        #[arg(long)]
        no_default_profile: bool,

        /// Install every profile the source named by the ref declares, and add
        /// them all to its enabled profiles. Unlike `--all`, an item in no
        /// profile is not installed.
        // spec: PROF-17
        #[arg(long)]
        all_profiles: bool,

        /// For a deep tree/blob URL, freeze the link's branch ref to its current
        /// commit when registering the single-item source, so the instance is an
        /// immutable snapshot instead of tracking the branch. This is a bare flag
        /// that takes NO value (unlike `meld --pin <REF>`, which takes one): the
        /// ref to freeze comes from the URL itself, so there is nothing to
        /// supply. Ignored (with a note) for a non-URL item ref, which names an
        /// already-melded source.
        // spec: CLI-200 - learn's --pin is intentionally bare (arity 0), NOT
        // symmetric with meld's `--pin <value>`: learn resolves items from an
        // already-melded source or a URL whose ref is in the URL, so there is no
        // ref value for the flag to accept.
        #[arg(long)]
        pin: bool,

        /// For a deep tree/blob URL, the mind home to register the single-item
        /// source in, or move it to, as `meld --home`. Ignored (with a note)
        /// for a non-URL item ref.
        // spec: HOME-12
        #[arg(long, value_name = "DIR")]
        home: Option<String>,

        /// For a deep tree/blob URL, the lobe to link the single-item source's
        /// item into in place of the default lobe, as `meld --lobe`. Ignored
        /// (with a note) for a non-URL item ref.
        // spec: LOBE-7
        #[arg(long, value_name = "DIR")]
        lobe: Option<String>,

        /// Declare what kind of item a `blob` item link's file is: `agent`,
        /// `rule`, or `command`. Same rule as `meld --kind`; item links only.
        // spec: CLI-239, LNK-21
        #[arg(long)]
        kind: Option<LinkKindArg>,

        /// Show what would be installed without installing anything.
        #[arg(short = 'n', long = "dry-run")]
        dry_run: bool,

        /// Overwrite a link target that already exists and is not managed by
        /// mind (a user's file/dir/foreign link). Without it, a conflict prompts
        /// on a TTY (answer `a` to overwrite the rest without asking) and
        /// otherwise refuses.
        #[arg(short = 'f', long)]
        force: bool,

        /// Accept every overwrite of a link target mind did not create, without
        /// a prompt per conflict. The same as `--force` for `learn`; kept so
        /// `learn` and `meld` share the flag.
        // spec: CLI-246
        #[arg(long)]
        overwrite: bool,

        // spec: CLI-250
        #[command(flatten)]
        accept: AcceptHooksArgs,

        /// Install the item(s) into ONLY the current project's lobe -- a
        /// registered lobe whose directory lives under the current working
        /// directory -- instead of fanning them into every configured agent home
        /// (the default). Errors when the current directory is not inside any
        /// registered project lobe.
        // spec: HARN-20 HARN-21
        #[arg(long)]
        local: bool,
    },

    /// Remove an installed item, or many via a glob.
    ///
    /// With `--unmanaged`, the removal is scoped to unmanaged lobe items only
    /// (the deliberate inverse of the default, which matches managed items only).
    /// With no `<item>` and `--unmanaged`, every unmanaged item across all
    /// configured lobes is removed.
    // spec: CLI-172 - added `uninstall` visible alias; `unlearn` kept.
    #[command(
        visible_aliases = ["unlearn", "uninstall"],
        after_help = "\
EXAMPLES:
    mind forget review
    mind forget 'skill:*' --yes
    mind forget 'owner/repo#review'                  # one item from a source
    mind forget 'owner/repo#*' --yes                 # every item from a source
    mind forget 'owner/repo#skill:*'                 # every skill from a source
    mind forget 'local/projects/agents#review'       # one item from a local source
    mind forget 'local/projects/agents#*' --yes      # every item from a local source
    mind forget 'local/projects/agents#skill:*'      # every skill from a local source
    mind forget owner/repo --profile full
    mind forget --unmanaged
    mind forget --dropped                            # the same as `mind prune`

    A source goes before `#`; `mind recall --sources` lists the identities (a
    local path melds as `local/<parent dir>/<dir>`). Quote a glob so the shell
    does not expand it. To drop the source too, use `mind unmeld`."
    )]
    Forget {
        /// The installed item ref or glob: `name`, `skill:name`, `'review*'`, `'*'`,
        /// or source-qualified `owner/repo#name`, `'owner/repo#*'`.
        /// With `--unmanaged`: the ref or glob scopes removal to unmanaged items only;
        /// omit to remove every unmanaged item across all lobes.
        /// With `--profile`: the melded source whose profile to disable.
        /// With `--dropped`: narrows the dropped items to this ref or glob.
        #[arg(required_unless_present_any = ["unmanaged", "dropped"])]
        item: Option<String>,

        /// Remove every installed item its source no longer offers (marked
        /// "removed upstream" by `recall`), or whose source is no longer
        /// melded. With `<item>`, only the dropped items it matches.
        // spec: CLI-245
        #[arg(long, conflicts_with_all = ["unmanaged", "profile"])]
        dropped: bool,

        /// Disable this install profile of the source named by `<item>`: drop
        /// it from the source's enabled profiles and forget each item that was
        /// installed only for disabled profiles (an item you learned by name,
        /// or one another installed item depends on, is kept). `--profile
        /// default` disables the default profile.
        // spec: PROF-25
        #[arg(long, value_name = "NAME", conflicts_with = "unmanaged")]
        profile: Option<String>,

        /// Scope removal to unmanaged lobe items only (the deliberate inverse of the
        /// default, which matches managed items only). With no ref it removes every
        /// unmanaged item across all configured lobes.
        #[arg(long)]
        unmanaged: bool,

        /// Skip the dependents confirmation when removing a single item that
        /// other installed items depend on. Without this flag, `forget` warns
        /// and prompts; with it, removal proceeds immediately. The global
        /// `--yes` also skips this same prompt, but additionally skips the
        /// separate confirmation shown when a glob would remove more than one
        /// item; `--force` alone skips only the dependents prompt.
        // spec: DEP-60 CLI-42
        #[arg(short = 'f', long)]
        force: bool,

        /// Preview the selected removals without changing files or running hooks.
        #[arg(short = 'n', long)]
        dry_run: bool,

        // spec: CLI-227 CLI-250
        #[command(flatten)]
        accept: AcceptHooksArgs,
    },

    /// Remove installed items that are no longer part of a melded source.
    ///
    /// Removes every installed item its source no longer offers (marked
    /// "removed upstream" by `recall`), or whose source is no longer melded
    /// (`unmeld --keep-items`): the `forget --dropped` set. An item of a
    /// melded source whose clone is missing is kept. No uninstall hooks run
    /// for these, since a dropped item's hooks went with it.
    ///
    /// Also removes profile leftovers: items installed only for a source's
    /// profiles that its enabled profiles no longer include (a profile was
    /// disabled or shrank upstream). An item you learned by name, or one
    /// another installed item depends on, is kept. A leftover's uninstall
    /// hooks run. Removing more than one item asks first; `--yes` skips that.
    // spec: CLI-261 PROF-38
    #[command(after_help = "\
EXAMPLES:
    mind prune
    mind prune --yes
    mind prune owner/repo                            # only one source's items
    mind prune '*skills'                             # sources matching a glob

    To narrow by item, use `mind forget --dropped <item>`. A source can prune
    for you: `[source] prune = true` in its mind.toml makes `mind upgrade`
    remove the items a new commit no longer offers, and its profile
    leftovers.")]
    Prune {
        /// Only prune items from the source(s) matching this filter: an exact
        /// name, a trailing suffix like `repo` or `owner/repo`, or a glob, the
        /// filter `sync [source]` takes. It matches the source an item was
        /// installed from, so a source unmelded with `--keep-items` still
        /// matches.
        source: Option<String>,

        /// Preview the selected removals without changing files or running hooks.
        #[arg(short = 'n', long)]
        dry_run: bool,

        // spec: CLI-250 PROF-38
        #[command(flatten)]
        accept: AcceptHooksArgs,
    },

    /// Refresh melded source clones and catalogs (all, or only those matching
    /// `[source]`).
    ///
    /// `[source]` is a FILTER, not a ref (contrast `unmeld`'s source-name
    /// selection, which must resolve to exactly one source): it may match
    /// several sources with no ambiguity check, and every match is synced --
    /// that is intentional, since `sync` is a non-destructive refresh.
    // spec: CLI-172
    #[command(
        visible_alias = "update",
        mut_arg("accept_hooks", |a| a.requires("upgrade")),
        mut_arg("dangerously_skip_install_hook_check", |a| a.requires("upgrade")),
        mut_arg("dangerously_skip_hook_check", |a| a.requires("upgrade")),
        mut_arg("dangerously_skip_build_hook_check", |a| a.requires("upgrade"))
    )]
    Sync {
        /// Only sync the source(s) matching this filter: an exact name, a
        /// trailing suffix like `repo` or `owner/repo` (every source it
        /// matches is synced -- unlike `unmeld`'s ref-style source
        /// selection, a filter is never ambiguous: more than one match is
        /// normal, not an error), or a glob. With no filter, every melded
        /// source is synced. A filter also skips the whole-set-only steps:
        /// managed-policy auto-meld provisioning and the nested-source
        /// re-walk run only on an unscoped `sync`.
        // spec: CLI-231 CLI-50
        source: Option<String>,

        /// After refreshing, run an `upgrade` pass (report + prompt) to apply
        /// upgrades, scoped to the source(s) the filter matched (every
        /// installed item when no filter is given). When the scope spans more
        /// than one source, a disclosure names every matched source before
        /// the install-hook re-run pass -- even when nothing is pending --
        /// since a filter's blast radius can exceed what the name alone
        /// suggests; unlike the `[Y/n]` confirmation itself, this disclosure
        /// is NOT suppressed by `--yes`. Deprecated: prefer `mind upgrade`,
        /// which now syncs first by default (`mind upgrade --source <filter>`
        /// for a scoped sync and upgrade).
        // spec: CLI-169 CLI-232 CLI-233
        #[arg(long)]
        upgrade: bool,

        /// With `--upgrade`: do not install items new to a source installed
        /// whole, or newly in an enabled profile, in this run. They are
        /// offered again on the next upgrade pass.
        // spec: LIFE-55
        #[arg(long, requires = "upgrade", conflicts_with = "ignore_new")]
        skip_new: bool,

        /// With `--upgrade`: record items new to a source installed whole, or
        /// newly in an enabled profile, as seen without installing them.
        // spec: LIFE-55
        #[arg(long, requires = "upgrade")]
        ignore_new: bool,

        // spec: CLI-250 -- applies to the `--upgrade` pass, so every spelling
        // requires `--upgrade` (the `mut_arg`s on the variant).
        #[command(flatten)]
        accept: AcceptHooksArgs,
    },

    /// Upgrade installed items to their latest source version.
    ///
    /// By default, syncs each involved source first (fetches from remote), then
    /// reports pending upgrades and prompts before applying. Use `--no-sync` to
    /// skip the fetch and compute deltas from the current clone.
    // spec: CLI-169
    Upgrade {
        /// Only upgrade this item; default is every installed item. This is a
        /// filter over installed items: a glob may match several, and a bare
        /// non-glob name multi-matches only across kinds (the manifest is
        /// keyed `kind:name`, e.g. `upgrade greet` hitting both `skill:greet`
        /// and `agent:greet`) -- item names themselves are never
        /// suffix-matched. An embedded `owner/repo#` source qualifier is a
        /// filter too, not a ref like `unmeld`'s source name: it is a
        /// trailing-suffix match with no ambiguity check, so it can match
        /// several sources at once, upgrading every matched source's items
        /// and re-running each one's install hook. When the resolved scope
        /// spans more than one source, a disclosure names every matched
        /// source before the install-hook re-run pass -- even when nothing is
        /// pending -- and this disclosure is NOT suppressed by `--yes`.
        /// A value that matches no installed item but does match a melded
        /// source (`mind upgrade owner/repo`) upgrades that source, the same
        /// scope as the source filter below; when it matches both, the item
        /// wins.
        // spec: CLI-63 CLI-262
        #[arg(value_name = "ITEM|SOURCE")]
        item: Option<String>,

        /// Only sync and upgrade sources matching this filter: an exact name,
        /// a trailing suffix (e.g. `owner/repo`), or a glob, the same filter
        /// `sync <source>` takes. Every other source is neither fetched nor
        /// upgraded, and its hooks do not run. Combines with `[item]` to
        /// narrow further.
        // spec: CLI-244
        #[arg(long, value_name = "SOURCE")]
        source: Option<String>,

        /// Skip the automatic source sync before computing deltas. By default,
        /// `upgrade` fetches each involved source before checking for changes.
        // spec: CLI-169
        #[arg(long)]
        no_sync: bool,

        /// Preview changes against the current checkouts without fetching or running hooks.
        #[arg(short = 'n', long, conflicts_with = "allow_breaking")]
        dry_run: bool,

        /// Take every breaking release a version-pinned source has (a release
        /// outside its range, such as 2.0.0 under `^1.4`) without prompting:
        /// the range moves to the new major and the source's items upgrade.
        /// `--yes` alone never takes one; without this flag, and without a
        /// terminal or under `--json`, breaking releases are listed and
        /// skipped.
        // spec: VER-63
        #[arg(long)]
        allow_breaking: bool,

        /// Do not install items new to a source installed whole, or newly in
        /// an enabled profile, in this run. They are offered again on the next
        /// `upgrade`.
        // spec: LIFE-55
        #[arg(long, conflicts_with = "ignore_new")]
        skip_new: bool,

        /// Record items new to a source installed whole, or newly in an
        /// enabled profile, as seen without installing them, so later upgrades
        /// do not offer them. `mind learn <item>` still installs one.
        // spec: LIFE-55
        #[arg(long)]
        ignore_new: bool,

        // spec: CLI-250
        #[command(flatten)]
        accept: AcceptHooksArgs,
    },

    /// Upgrade the `mind` binary itself to the latest release (or a version
    /// pinned with `--to`). Distinct from `sync`'s `update` alias, which
    /// refreshes melded sources, not the binary.
    ///
    /// Downloads the release binary for this platform and replaces the running
    /// executable in place. `--check` reports whether a newer release is
    /// available and changes nothing. A prerelease running version (e.g. a
    /// `-dev` source build) is offered its own matching release even though
    /// the version numbers match. Without `--yes` it prompts before replacing.
    // Disable clap's auto `--version` flag on this subcommand so the explicit
    // `--to <VERSION>` argument below (pin a target release) owns the name
    // rather than shadowing the global `-V`/`--version` flag other verbs carry.
    // spec: CLI-172
    #[command(disable_version_flag = true, visible_alias = "self-update")]
    Evolve {
        /// Report whether a newer release is available, then exit without
        /// changing anything.
        #[arg(long)]
        check: bool,
        /// Upgrade to this exact version instead of the latest release. This
        /// is the only way to reach a prerelease (e.g. `--to 1.2.3-rc1`),
        /// since the latest-release lookup never surfaces one. A single
        /// leading `v` is accepted and stripped (`--to v1.2.3` works).
        /// `--version` is a deprecated alias kept for backwards compatibility.
        // spec: CLI-229 - renamed from --version, which shadowed the global
        // -V/--version flag other verbs carry; old spelling is a hidden alias.
        #[arg(long = "to", alias = "version", value_name = "VERSION")]
        version: Option<String>,
    },

    /// List installed items, or show one item's details.
    // spec: CLI-172 - added `list` visible alias; `status` kept.
    #[command(visible_aliases = ["status", "list"])]
    Recall {
        /// Show melded sources instead of installed items.
        #[arg(long)]
        sources: bool,

        /// Show details for a single installed item.
        item: Option<String>,

        /// Only list items of this kind (listing only).
        #[arg(long, value_enum)]
        kind: Option<KindArg>,

        /// Only list items from a source matching this filter: an exact
        /// name, a trailing suffix, or a glob (listing only; a multi-source
        /// match is normal, not an error).
        #[arg(long)]
        source: Option<String>,

        /// Render installed items as a dependency forest. With no item, shows
        /// the full forest; with an item ref, scopes to that item's subtree.
        // spec: DEP-61
        #[arg(long)]
        tree: bool,

        /// List the install profiles of every melded source that declares
        /// them, or of SOURCE: each profile's members, whether it is enabled,
        /// how many of its items are installed, and the `mind learn <source>
        /// --profile <name>` command that enables it.
        // spec: PROF-31
        #[arg(
            long,
            value_name = "SOURCE",
            num_args = 0..=1,
            conflicts_with_all = ["sources", "item", "kind", "source", "tree"]
        )]
        profiles: Option<Option<String>>,
    },

    /// Search melded catalogs for available items, or launch the interactive TUI.
    ///
    /// With a TTY and no opt-out, `probe` launches the interactive browser.
    /// Falls back to the catalog listing when `--no-tui`, `--json` (global), or
    /// stdout is not a TTY (piped or redirected). The query, `--kind`, and
    /// `--source` arguments seed the initial search/filter state in both modes.
    // spec: CLI-172
    #[command(visible_alias = "search")]
    Probe {
        /// Case-insensitive substring matched against item names and descriptions; empty lists everything.
        query: Option<String>,

        /// Only list items of this kind.
        #[arg(long, value_enum)]
        kind: Option<KindArg>,

        /// Only list items from a source matching this filter: an exact
        /// name, a trailing suffix, or a glob (a multi-source match is
        /// normal, not an error).
        #[arg(long)]
        source: Option<String>,

        /// Skip the interactive TUI and use the plain catalog listing.
        // spec: CLI-164, TUI-54 - long-only; former -n short removed (CLI-163 reserves -n for --dry-run).
        #[arg(long)]
        no_tui: bool,
    },

    /// Validate a source or a managed policy file (author-side, read-only).
    ///
    /// Source mode: `<target>` may be a local path, a melded-source selector
    /// (same forms as `unmeld`), or a repo spec (same forms as `meld`). A repo
    /// spec is shallow-cloned to a temp area and removed afterward. With no
    /// `<target>`, the current directory is validated.
    ///
    /// Policy mode: `--policy <path>` validates a managed policy TOML file at an
    /// explicit path without consulting the system policy path or env. Supplying
    /// both `<target>` and `--policy` is an error.
    Review {
        /// The source to validate: a local path, melded-source selector, or repo
        /// spec. Defaults to the current directory (`.`) when omitted.
        /// Cannot be used with `--policy`.
        #[arg(conflicts_with = "policy")]
        target: Option<String>,

        /// Evaluate the source under this prospective prefix (affects effective
        /// names, `{{ns:}}` expansion, and the unguarded-reference scan).
        /// Ignored when `--policy` is given. `--as` is a hidden deprecated
        /// alias for backwards compatibility.
        // spec: CLI-163 - short moved to -N (uppercase).
        #[arg(short = 'N', long = "namespace", alias = "as", value_name = "PREFIX")]
        alias: Option<String>,

        /// Validate a managed policy TOML file at this path instead of a source.
        /// Cannot be used with `<target>`; supply exactly one of the two.
        #[arg(long, value_name = "PATH", conflicts_with = "target")]
        policy: Option<std::path::PathBuf>,

        /// Rewrite the source in place: hardcoded install paths become tokens and
        /// bare sibling names become `{{ns:}}`. Local-path target only; the sole
        /// `review` mode that writes to disk. Ignored with `--policy`.
        #[arg(long, conflicts_with = "policy")]
        fix: bool,
    },

    /// Diagnose drift, broken symlinks, and unsynced sources.
    // spec: CLI-172
    #[command(visible_alias = "doctor")]
    Introspect {
        /// Repair what is fixable without changing versions (recreate missing links).
        #[arg(long)]
        fix: bool,
    },

    /// View and edit configuration (`~/.mind/config.toml`).
    Config {
        #[command(subcommand)]
        action: ConfigCmd,
    },

    /// Link installed skills into a project's harness skills directory.
    ///
    /// A shorthand for `config lobes add [dir] --preset <name>`. The project
    /// directory `dir` defaults to the current working directory; `--preset`
    /// defaults to `devin` (lobe at `<dir>/.devin`, skill-only; Devin Desktop,
    /// formerly Windsurf, reads `<dir>/.devin/skills`). `--preset windsurf`
    /// keeps the legacy `<dir>/.windsurf`, which Devin still reads. Existing
    /// installed skills are linked (or, with `--snapshot`, copied as real files)
    /// into the project dir immediately.
    ///
    /// For a managed (non-snapshot) add, gitignore guidance is printed: the skills
    /// directory contains symlinks into `~/.mind/store` and should be gitignored so
    /// the symlinks are not committed.
    // spec: CLI-198 HARN-11
    #[command(name = "link-project")]
    LinkProject {
        /// Project directory to link into (default: current working directory).
        dir: Option<String>,

        /// Harness preset to use (default: devin).
        #[arg(long, value_name = "NAME")]
        preset: Option<String>,

        /// Lobe subdirectory under the project dir instead of the preset default.
        /// Conflicts with `--preset`.
        #[arg(long, value_name = "REL", conflicts_with = "preset")]
        subdir: Option<String>,

        /// Write frozen real-file copies instead of registering a managed lobe.
        ///
        /// The copies are real files, not managed by mind: they are committable to
        /// the repo, but a later `mind learn` does not propagate into them (no
        /// auto-propagation). Managed (non-snapshot) lobes use symlinks instead.
        #[arg(long)]
        snapshot: bool,

        /// Overwrite a colliding target: a snapshot file, or a foreign file
        /// blocking backfill of already-installed items into a newly added lobe.
        #[arg(short = 'f', long)]
        force: bool,
    },

    /// Print a shell completion script to stdout.
    Completions {
        /// Shell to generate completions for.
        #[arg(value_enum)]
        shell: clap_complete::Shell,
    },

    /// Print the mind man page (roff) to stdout.
    Man,

    /// Run or list a source's or item's hooks on demand, outside the
    /// meld/learn/forget/upgrade flows.
    ///
    /// Lets you run hooks that were skipped earlier, re-run a hook whose effect
    /// was later lost (a deleted build output or side effect), or re-run an
    /// install or uninstall whose prior run failed for a transient reason.
    ///
    /// Subcommands:
    ///   `hooks run <target>`  -- run hooks with the same disclosure+consent model
    ///   `hooks list <target>` -- list declared hooks without running any
    ///   `hooks history [target]` -- show recent hook results
    ///
    /// `<target>` is a source filter (`repo`, `owner/repo`, a glob like
    /// `'owner/*'`) or an item ref `<source>#<item>`.
    // spec: CLI-194 CLI-195 CLI-196
    #[command(after_help = "\
EXAMPLES:
    mind hooks list owner/repo
    mind hooks run owner/repo
    mind hooks run 'owner/repo#skill:scan' --event build
    mind hooks history owner/repo --failed")]
    Hooks {
        #[command(subcommand)]
        action: HooksCmd,
    },

    /// Apply what your curators now declare.
    ///
    /// A curator is a melded source that lists other sources
    /// (`[discover].sources`, or a Claude marketplace catalog). Unlike `sync`
    /// (which registers a newly listed entry but installs nothing) and
    /// `upgrade` (which only ever acts on already-installed items), `curate` is
    /// the one command that applies a curator's own decisions: entries listed
    /// upstream but not registered (registered and installed here), items a
    /// curator declares that are not installed, sources whose pin no longer
    /// matches the curator's directive, curated sources whose items are out of
    /// date, and sources no curator lists any more.
    ///
    /// `curate` only ever changes a source it (or a curator) actually
    /// registered: it fetches every curator and every source it owns, then
    /// prints the plan and asks once before applying it. A source curated
    /// before this changed nothing: run `mind curate --adopt <identity>` (the
    /// identity is named in the plan's `adopt` line) to let a curator that
    /// lists it start managing it.
    #[command(visible_alias = "reconcile")]
    Curate {
        /// Report the plan and change nothing. Outranks `--yes`.
        #[arg(long)]
        check: bool,

        /// Also apply `unlist` changes, which uninstall a source's items and
        /// drop the source. Without it they are reported and left alone, so an
        /// unattended `curate --yes` never uninstalls anything.
        #[arg(long)]
        prune: bool,

        /// Plan against the clones already on disk instead of fetching first.
        /// Without it, `curate` (even under `--check`) still fetches every
        /// curator and every source it owns, so a --check run is read-only
        /// with respect to the plan but not with respect to those clones.
        #[arg(long)]
        no_sync: bool,

        /// Claim ownership of one listed-but-unowned identity (named in the
        /// plan's `adopt` line) on behalf of the curator that lists it, and do
        /// nothing else. Never implied by `--yes`.
        #[arg(long, value_name = "IDENTITY")]
        adopt: Option<String>,

        // spec: CLI-250
        #[command(flatten)]
        accept: AcceptHooksArgs,
    },

    /// Write a super-source `mind.toml` reproducing the current melded and
    /// installed state so melding the output recreates the same source set.
    ///
    /// By default, `dump` filters each source to the items actually installed
    /// and stamps the per-entry install directive accordingly. Pass
    /// `--whole-sources` to emit `install = true` for every source regardless
    /// of how many items are installed.
    Dump {
        /// Write to this file instead of stdout.
        #[arg(long, value_name = "PATH")]
        output: Option<std::path::PathBuf>,

        /// Emit `install = true` for every melded source, ignoring how many
        /// of its items are currently installed.
        #[arg(long = "whole-sources")]
        whole_sources: bool,

        /// Emit a version-pinned source's range as `pin-version` instead of
        /// freezing it to its recorded commit, so the output tracks
        /// compatible releases.
        // spec: VER-120
        #[arg(long)]
        ranges: bool,
    },

    /// Claim an unmanaged lobe item into a version-controlled source and install
    /// it as a managed item (the constructive inverse of `forget --unmanaged`).
    ///
    /// Resolves <ref> to a single unmanaged item (an exact `kind:name`; a kind
    /// prefix disambiguates across kinds). Moves the item to the destination source
    /// at the convention path for its kind (`skills/<name>/`, `agents/<name>.md`,
    /// `rules/<name>.md`, `commands/<name>.md`, `workflows/<name>.js`), commits it, melds the source if not yet registered, and
    /// installs it via `learn`. After absorb the item is an ordinary managed item.
    ///
    /// The destination source is resolved from, in precedence order:
    ///   1. `--to <path>` (this flag) takes precedence over all others
    ///   2. `MIND_ABSORB_TO` environment variable
    ///   3. `absorb-to` key in `~/.mind/config.toml` (the legacy `absorb_to`
    ///      spelling is still read)
    ///
    /// If none of these is set and the run is interactive, `absorb` prompts for
    /// a destination and offers `~/.mind/personal` as the built-in default,
    /// creating and `git init`-ing it on demand. Passing `--yes` with no configured
    /// destination automatically uses (and persists) `~/.mind/personal` without
    /// prompting. In a non-interactive (non-TTY) run with no destination configured,
    /// `absorb` refuses with an error.
    Absorb {
        /// The unmanaged item ref: `name`, `skill:name`, `agent:name`,
        /// `rule:name`, `command:name`, or `workflow:name`. A kind prefix disambiguates when the same name exists
        /// across kinds. Glob refs are rejected (absorb claims exactly one item).
        item_ref: String,

        /// Destination source directory. Takes precedence over `MIND_ABSORB_TO`
        /// and the `absorb-to` key in `config.toml`.
        #[arg(long, value_name = "PATH")]
        to: Option<String>,

        /// Overwrite the destination convention path if it already exists
        /// (a `kind:name` collision). Without `--force`, a collision is an error.
        #[arg(short = 'f', long)]
        force: bool,
    },

    /// Update version-pinned sources without being asked, at the level you
    /// granted each one (`meld --auto-update`).
    ///
    /// `mind config auto-update on` installs a trigger that runs `auto-update
    /// run` when an agent session starts; `run` can also be scheduled from
    /// cron. A run never prompts: a source whose move would run a hook is held
    /// back and reported by the next `recall` or `upgrade`.
    // spec: AUP-15
    #[command(name = "auto-update")]
    AutoUpdate {
        #[command(subcommand)]
        action: AutoUpdateCmd,
    },
}

/// Subcommands of `mind auto-update`.
#[derive(Debug, Subcommand)]
pub enum AutoUpdateCmd {
    /// Sync and upgrade every source whose auto-update level is not off.
    Run {
        /// Do nothing when the last completed run is more recent than this
        /// (`30m`, `12h`, `1d`).
        // spec: AUP-19
        #[arg(long, value_name = "DURATION")]
        if_stale: Option<String>,

        /// Start the run detached and return at once, printing nothing. What
        /// the session-start trigger uses, so a session never waits on it.
        // spec: AUP-20
        #[arg(long)]
        background: bool,
    },
}

/// `config auto-update on|off`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum OnOff {
    On,
    Off,
}
