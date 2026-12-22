//! The arguments of `meld`.

use super::*;

// The `meld` verb's arguments, split out of `Command` so the probe TUI's
// meld input can parse the same flags (TUI-77). A plain comment, not a doc
// comment: the variant's doc comment above stays the subcommand's about.
#[derive(Debug, Clone, Default, PartialEq, Eq, clap::Args)]
pub struct MeldArgs {
    /// Repo spec to meld. Supported forms:
    ///
    /// - Local path:   `/path/to/repo`, `./repo`, `~/repo`, `.`, or
    ///   `file:///path/to/repo`
    ///
    /// - GitHub HTTPS: `owner/repo`  or  `https://github.com/owner/repo`
    ///
    /// - GitHub SSH:   `git@github.com:owner/repo`
    ///
    /// - Any git URL:  `https://example.com/repo.git`
    ///
    /// - Item link:    `https://host/owner/repo/tree/<ref>/<path>` (or the
    ///   `blob/.../SKILL.md` form): registers a single-item source offering
    ///   just that skill. A `blob/.../<file>.md` link does the same for one
    ///   agent, rule, or command (see `--kind`)
    ///
    /// Defaults to the current directory (`.`) when omitted.
    pub repo: Option<String>,

    /// Namespace every item from this source under this prefix
    /// (overrides the repo's own `[source].namespace`). The prefix is part of
    /// the source's identity: melding an already-melded repo under a
    /// different prefix registers a distinct `host/owner/repo@<prefix>`
    /// instance that coexists with the original, rather than re-prefixing it.
    /// `--as` is a hidden deprecated alias for backwards compatibility.
    // spec: CLI-163 - short moved to -N (uppercase); -n is reserved for --dry-run.
    #[arg(short = 'N', long = "namespace", alias = "as", value_name = "PREFIX")]
    pub alias: Option<String>,

    /// Set the version this source tracks (overrides the repo's [source] pin
    /// directive). Takes one required value. `HEAD` freezes the current
    /// resolved tip (the point that would otherwise be melded) to its commit.
    /// A bare `<tag|sha|branch>` resolves that ref to its current commit and
    /// freezes it (a snapshot, not a track). `branch=<name>` follows that
    /// branch (floating; `sync` advances it); `tag=<name>` follows that tag
    /// (re-points on `sync` if it moves). `version=<range>` follows the
    /// source's semver release tags within a caret range (`^1.2`, `1.2`) or
    /// holds an exact one (`=1.2.3`); `sync` moves to the highest release in
    /// range. With no `--pin`, the repo's
    /// `[source]` pin directive (else the remote default branch) applies.
    /// Unlike the discovery flags below, this ALSO takes effect against an
    /// already-melded source: a re-meld with `--pin` re-pins it, re-checking
    /// out the clone if the resolved commit differs and reporting what changed.
    // spec: CLI-200, CLI-201, CLI-209, VER-20
    #[arg(long, value_name = "HEAD|REF|branch=NAME|tag=NAME|version=RANGE")]
    pub pin: Option<String>,

    /// Deprecated: use `--pin branch=<name>`.
    // spec: CLI-202
    #[arg(long, value_name = "BRANCH", hide = true)]
    pub follow_branch: Option<String>,

    /// Deprecated: use `--pin tag=<name>`.
    // spec: CLI-202
    #[arg(long, value_name = "TAG", hide = true)]
    pub pin_tag: Option<String>,

    /// Deprecated: use `--pin <commit>`.
    // spec: CLI-202
    #[arg(long, value_name = "COMMIT", hide = true)]
    pub pin_ref: Option<String>,

    /// Set the source's convention-scan roots to one or more repo-root-relative
    /// directories (repeatable). Overrides `[source].roots` in mind.toml.
    /// Persisted on the source and used by later scans and sync. Only takes
    /// effect at the meld that registers the source: passing it against an
    /// already-melded source is ignored (a note lists it and points at
    /// `unmeld` + `meld` to change it).
    // spec: CLI-206
    #[arg(long = "root", value_name = "DIR")]
    pub roots: Vec<String>,

    /// Add convention-scan roots that compose with the source's own
    /// discovery (repeatable): a plugin/marketplace manifest or an
    /// authoritative mind.toml keeps its items and each added root is
    /// convention-scanned in addition, so items the source does not
    /// declare become installable. Unlike --root, this does not override
    /// or suppress anything. Persisted on the source and used by later
    /// scans and sync. Only takes effect at the meld that registers the
    /// source: passing it against an already-melded source is ignored (a
    /// note lists it and points at `unmeld` + `meld` to change it).
    // spec: CLI-206
    #[arg(long = "add-root", value_name = "DIR")]
    pub add_roots: Vec<String>,

    /// Force-enable flat skill discovery: skills are bare-name directories at
    /// each scan root, with no `skills/` container. Turns the layout on for a
    /// source that did not declare `[source].flat-skills`; there is no way to
    /// disable a source's declared flat layout. Applies to skills only (agent,
    /// rule, command, workflow, and tool discovery are unaffected) and to convention discovery
    /// only (ignored for an authoritative `mind.toml`). Persisted on the source
    /// and used by later scans and sync. Only takes effect at the meld that
    /// registers the source: passing it against an already-melded source is
    /// ignored (a note lists it and points at `unmeld` + `meld` to change it).
    // spec: CLI-206
    #[arg(long)]
    pub flat_skills: bool,

    /// Clone the source's complete git history instead of only the checked-out
    /// commit, for hooks or tools that read it (e.g. `git log`). Persisted on
    /// the source, so every later sync keeps the history too. On an
    /// already-melded source it turns the history on and deepens the clone.
    /// A source can ask for the same with `[source] history = "full"`.
    // spec: DSC-121
    #[arg(long)]
    pub full_history: bool,

    /// The mind home to meld the source into (its clone, store copies, and
    /// registry entry), instead of `~/.mind`. With `MIND_HOMES` or `mind-homes`
    /// set it must be `~/.mind` or one of those homes; otherwise any new or
    /// existing mind home is allowed and recorded under `source-homes`. Outranks
    /// the source's own `[source] mind-home`; the sources it curates follow it
    /// unless they name a home of their own. On a source already melded in
    /// another home, moves it and its installed items there.
    // spec: HOME-4 HOME-8
    #[arg(long, value_name = "DIR")]
    pub home: Option<String>,

    /// The lobe to link this source's items into in place of the default lobe
    /// (`~/.claude`); other lobes still get links. A relative DIR is taken
    /// against the source's mind home. Outranks the source's own `[source]
    /// lobe`. With `MIND_HOMES` or `mind-homes` set it must lie under an
    /// allowed home; otherwise any directory is allowed and the install
    /// confirmation calls it out. On a source already melded, moves its links
    /// there; `--lobe ''` clears it.
    // spec: LOBE-7 LOBE-8
    #[arg(long, value_name = "DIR")]
    pub lobe: Option<String>,

    /// Supply or override the source's install hook: a shell command run
    /// after checkout to build the tooling its items rely on. Before it runs,
    /// a prompt offers three choices: run it (the default, a bare Enter),
    /// skip it but still install the source, or abort and install nothing.
    /// Overriding a declared `[source].install` is shown loudly in that
    /// prompt. The command replaces the source's declared install and
    /// update hooks: `upgrade` offers your command in place of the
    /// author's for either event.
    /// Use `mind review <repo>` to see a source's declared hook
    /// before melding. Only takes effect at the meld that registers the
    /// source: passing it against an already-melded source is ignored (a
    /// note lists it and points at `unmeld` + `meld` to change it).
    // spec: CLI-206
    #[arg(long, value_name = "CMD")]
    pub install_hook: Option<String>,

    // spec: CLI-250
    #[command(flatten)]
    pub accept: AcceptHooksArgs,

    /// Only register the source; do not prompt to install its items. By
    /// default, `meld` previews the source's items and offers to install them
    /// all (the interactive form of `learn '<source>#*'`).
    // spec: CLI-165 - canonical name; --link-only is a hidden deprecated alias.
    #[arg(long, alias = "link-only")]
    pub register_only: bool,

    /// Declare what kind of item a `blob` item link's file is: `agent`,
    /// `rule`, or `command`. Only needed for a file that neither sits under
    /// an `agents/`, `rules/`, or `commands/` directory nor declares
    /// `kind:` in its frontmatter. Item links only. A workflow cannot be
    /// item-linked (a blob link takes a `.md` file, a tree link a skill
    /// directory); meld the repo, or use `learn workflow:<name>` instead.
    // spec: CLI-239, LNK-21
    #[arg(long)]
    pub kind: Option<LinkKindArg>,

    /// Install only the items matching this name or glob instead of
    /// offering the source's whole set (repeatable). The pattern selects
    /// within the source being melded, so pass just an item name or glob
    /// (`review`, `skill:*`, `pdf-*`), never a source-qualified ref; quote
    /// a glob so the shell does not expand it first.
    /// `*`, `?`, and `[` are always glob syntax here, so an item whose
    /// name contains one of them cannot be selected as a literal.
    /// A name matches whether or not the source namespaces its items, so
    /// `--learn review` finds an item that installs as `team:review`.
    /// Each match installs through the ordinary `learn` path, so its
    /// intra-source dependencies come with it, and `--yes` (or a TTY
    /// prompt) still gates the install. A pattern matching nothing in
    /// the source is an error. Scoped to the melded
    /// source's own items: the sources a super-source curates are still
    /// registered, but none of their items are installed. Conflicts with
    /// `--register-only`.
    // spec: CLI-236
    #[arg(
        long = "learn",
        value_name = "NAME|GLOB",
        conflicts_with = "register_only"
    )]
    pub learn_patterns: Vec<String>,

    /// Enable this install profile of the source in addition to its
    /// `default` profile (repeatable; a comma-separated list is accepted).
    /// A profile is a named set of the source's items declared in its
    /// `mind.toml` `[profiles]` table; the install offer then covers the
    /// enabled profiles' items instead of the whole source. Composes with
    /// `--learn` (the union is offered). A name the source does not declare
    /// is an error that lists the declared ones. Conflicts with
    /// `--register-only`. On a re-meld of a source with profiles enabled, the
    /// profile flags replace the enabled profiles; `mind prune <source>`
    /// then removes the items only the old ones wanted.
    // spec: PROF-9 PROF-14 PROF-15 PROF-40
    #[arg(
        long = "profile",
        value_name = "NAME",
        conflicts_with = "register_only"
    )]
    pub profiles: Vec<String>,

    /// Do not enable the source's `default` profile. With no `--profile`,
    /// nothing is installed: the source is registered and `mind learn
    /// <source> --profile <name>` installs a profile later.
    // spec: PROF-10
    #[arg(long)]
    pub no_default_profile: bool,

    /// Enable every profile the source declares. An item in no profile is
    /// still not installed; `mind learn <source> --all` installs the whole
    /// source. Conflicts with `--register-only`.
    // spec: PROF-11 PROF-15
    #[arg(long, conflicts_with = "register_only")]
    pub all_profiles: bool,

    /// Offer to install the items of every nested source a super-source
    /// curates (`[discover].sources`), not just the super-source's own items
    /// and the nested sources the curator marked `install = true`.
    #[arg(short = 'r', long)]
    pub recursive: bool,

    /// When installing, overwrite link targets that already exist and are not
    /// managed by mind. Without it, a conflict prompts on a TTY (answer `a` to
    /// overwrite the rest without asking). On a re-meld
    /// of an already-melded source, `--force` ALSO re-offers every one of the
    /// source's install hooks, even those already run at the current commit
    /// (not just the pending ones an ordinary re-meld re-offers).
    // spec: HOOK-60
    #[arg(short = 'f', long)]
    pub force: bool,

    /// Accept every overwrite of a link target mind did not create, without a
    /// prompt per conflict. Unlike `--force`, a re-meld does not re-offer
    /// install hooks that already ran.
    // spec: CLI-246
    #[arg(long)]
    pub overwrite: bool,

    /// Install the source's item(s) into ONLY the current project's lobe --
    /// a registered lobe whose directory lives under the current working
    /// directory -- instead of fanning them into every configured agent
    /// home (the default). Errors when the current directory is not inside
    /// any registered project lobe.
    // spec: HARN-20 HARN-21
    #[arg(long)]
    pub local: bool,

    /// Let `mind auto-update run` update this source without asking.
    /// `--auto-update` alone grants the level the source declares
    /// (`[source].auto-update`, else `compatible`); `=compatible` takes
    /// releases inside the range, `=breaking` also takes the new major the
    /// source recommends (`pin-version`), and `=off` revokes the
    /// grant. Applies to a version range pin only. Unlike the discovery
    /// flags, this also takes effect against an already-melded source.
    // spec: AUP-8
    #[arg(
        long,
        value_name = "LEVEL",
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "declared"
    )]
    pub auto_update: Option<String>,
}
