# CLI

The `mind` command surface. Verbs use a knowledge metaphor.

| command | role |
|---------|------|
| `probe [query] [--kind K] [--source S] [--no-tui]` (alias: `search`) | interactive browser (default); catalog listing with `--no-tui`/`--json` |
| `meld [<repo>] [--register-only] [--learn <NAME\|GLOB>] [--yes] [-N\|--namespace <prefix>] [--root <dir>] [--flat-skills] [--pin <HEAD\|ref\|branch=NAME\|tag=NAME>]` (alias: `add`) | connect a source (default `.`), then install its items (`--learn` narrows to the matching subset) |
| `init-source [<path>] [--template] [--marketplace] [--flat-skills] [-N\|--namespace <prefix>]` | scaffold `mind.toml` + detect references (maintainer) |
| `unmeld <name\|glob> [--keep-items] [--yes] [--uninstall-hook <cmd>] [--accept-hooks[=<events>]]` (alias: `remove`/`rm`) | disconnect a source (or all sources matching a glob) and uninstall its items (`--keep-items` leaves them) |
| `learn <item> [--accept-hooks[=<events>]]` (alias: `install`) | install |
| `forget <item> [--accept-hooks[=<events>]]` (aliases: `unlearn`, `uninstall`) | uninstall |
| `prune [source] [--dry-run]` | uninstall the items no longer part of a melded source (CLI-261) |
| `sync [source] [--upgrade [--skip-new \| --ignore-new]]` (alias: `update`) | refresh sources (all, or one matching `[source]`) |
| `upgrade [--yes] [--no-sync] [--skip-new \| --ignore-new] [item]` | upgrade installed and install items new to sources installed whole (LIFE-54); syncs first by default |
| `recall [item] [--sources] [--kind K] [--source S] [--json]` (aliases: `status`, `list`) | status: sources with their items (install state marked); `--sources` narrows to sources |
| `review [<target>] [-N\|--namespace <prefix>]` (default `.`) / `review --policy <path>` | validate a source / a policy file |
| `introspect` (alias: `doctor`) | diagnose |
| `evolve [--check] [--yes] [--to <v>]` (alias: `self-update`) | upgrade the `mind` binary itself |
| `hooks run <target> [--event E] [--force\|--rerun]` / `hooks list <target>` / `hooks history [target]` | run or list a source's or item's hooks on demand; show past results |
| `link-project [dir] [--preset <name>] [--subdir <rel>] [--snapshot] [--force]` | shorthand: link installed skills into a project's harness skills directory |
| `absorb <item> [--to <path>]` | claim an unmanaged lobe item into a managed source |
| `curate [--check] [--yes] [--prune] [--no-sync] [--adopt <identity>]` (alias: `reconcile`) | apply what your curators now declare: register/install newly listed sources, re-pin, upgrade, report unlisted; `--adopt` claims a pre-existing source a curator lists but does not yet own |
| `dump [--whole-sources] [--output <path>]` | write a super-source `mind.toml` reproducing the melded + installed state |
| `config show` / `config lobes ...` / `config auto-update <on\|off>` | view/edit config |
| `auto-update run` | update the version-pinned sources that were granted a level (auto-update.md) |
| `completions <shell>` | print a shell completion script |
| `man` | print the roff man page |

- `CLI-207` `mind` with no arguments (no verb, no global flag) prints the full
  `--help` text to stdout and exits 0. `command` (the verb) is a required, not
  `Option`al, field, so this is clap's `arg_required_else_help` behavior, not a
  subcommand default: bare `mind` still does not launch the interactive `probe`
  TUI (tui.md TUI-1/TUI-2 stay true -- only `probe` launches it). Without this,
  a required subcommand with no arguments is a clap usage error: 0 bytes on
  stdout, a usage string on stderr, exit 2, which is a poor first command for a
  new install to type.
- `CLI-315` `-h` describes each command, argument, and option in one line of at
  most 170 characters, which is also what a shell completion shows. `--help` and
  the man page have the full text.

## Item refs

- `CLI-1` An item ref is one of: `name`, `<kind>:name` (`skill:name`, and so on
  for each item kind), or `owner/repo#name` (source-qualified, also
  `owner/repo#<kind>:name`). `name` is the effective (installed) name, so a
  namespaced item is referenced as `<prefix>:<bare>`. Because the same `:`
  separates a kind from a name, the pre-colon token is read as a kind only when
  it is a reserved kind word (NS-26).
- `CLI-2` A bare `name` matches across kinds; a `kind:` prefix narrows to one kind.
- `CLI-3` A ref that matches no catalog item is an error (`ItemNotFound`). A ref
  that matches more than one is an error (`AmbiguousItem`) listing the candidates.
- `CLI-4` A malformed ref is an error (`InvalidItemRef`).
- `CLI-5` The source qualifier in `owner/repo#name` is a **filter**, not a
  `unmeld`-style ref requiring the SOURCE itself to resolve uniquely:
  `source_matches` (`resolve.rs`) tests each candidate source's full
  `host/owner/repo` identity or any trailing component suffix (`repo`,
  `owner/repo`, `host/owner/repo`; an item-link identity's `#<path>` stays on
  each form, LNK-4, so `repo#skills/x` selects it and `x` does not)
  independently, with no uniqueness check of
  its own -- a suffix shared by more than one melded source (e.g. two sources
  both ending in `/tools`) matches all of them. What `resolve()`/
  `resolve_installed()`/`select()` actually require unique is the resulting
  ITEM set (by kind and effective name), not the source set: with `a/tools`
  and `b/tools` both melded but only `a/tools` shipping an item named `greet`,
  `tools#greet` resolves silently to that one item even though the qualifier
  matched both sources -- the qualifier's ambiguity across sources is never
  itself reported. An ambiguous suffix is an error only when it also yields
  more than one matching ITEM, and even then the result is `AmbiguousItem`
  (naming each candidate as `source#kind:name`), never `AmbiguousSource` --
  this ref form does not raise `AmbiguousSource` at all. Contrast `unmeld`'s
  `<name>` (CLI-20), which resolves against sources directly (no item identity
  to fall back on for disambiguation) and so DOES require the source match to
  be unique, raising `AmbiguousSource` on a shared suffix; and `sync`'s
  `[source]` argument (CLI-231), a **filter** in the same sense, over sources
  rather than items, acting on every source it matches with no uniqueness
  requirement at all. "Ref" and "filter" name this distinction wherever it
  recurs below (`upgrade`'s `item`, CLI-63/65, whose embedded `owner/repo#`
  qualifier is this same source filter).

## meld

- `CLI-10` `meld <repo>` parses the repo spec, clones it under the sources tree,
  records the current commit, reads `[source].description` from `mind.toml` if
  present, and adds it to the registry.
- `CLI-205` A top-level `meld` that discovers zero items gets a non-success
  glyph and an explicit guidance line instead of a `melded <repo> (0 item(s))`
  line that reads identically to a legitimate empty source. The guidance names
  the convention paths (`skills/<name>/SKILL.md`, `agents/<name>.md`,
  `rules/<name>.md`, `commands/<name>.md`, `workflows/<name>.js`,
  `tools/<name>/`) and the three escapes (`--root <dir>`, `--add-root <dir>`,
  `--flat-skills`), matching `init-source`'s zero-item message. Suppressed for:
  a nested/curated meld (not the caller's decision to act on), an authoritative
  `mind.toml` (`--root`/`--add-root`/`--flat-skills` either don't apply or are
  ignored there, DSC-52/DSC-76), a pure super-source that only curates other
  sources via `[discover].sources` (zero own items is expected, not a discovery
  failure), and a `.claude-plugin/` plugin or marketplace manifest source (which
  has its own guidance path, MKT-15). Suppressed under `--json`; the JSON result
  shape is unchanged.
- `CLI-11` Accepted repo specs: `owner/repo` and `github:owner/repo` (github.com),
  a full git URL (`https://host/owner/repo[.git]`), an SSH form
  (`git@host:owner/repo[.git]`), and a local path or `file://` URL. A spec that
  parses to none of these is an error (`InvalidRepoSpec`). Every form strips
  one trailing `.git` from the repo, so a repo whose name ends in `.git` is
  spelled with a second one (`owner/repo.git.git`), and the recorded url keeps
  that second `.git` so it parses back to the same identity. CLI-297 adds two
  spellings.
- `CLI-204` Each of the `host`, `owner`, and `repo` parts a spec parses to must
  be a single safe path component, or the spec is refused (`UnsafeRepoSpec`,
  naming the offending part). A part is refused when it is empty, is `.` or
  `..`, contains `/` or `\`, or contains a control character. The owner and
  repo of a network spec are also refused when they contain a security-blocked
  Unicode code point (a bidi override, zero-width or other invisible character;
  the set `strip_ansi` drops), so a forge identity prints exactly as it is
  stored; a local path may carry one. The refusal shows the spec and the part
  with each control or blocked character written as a visible `\u{..}` escape.
  Those three parts
  are load-bearing twice: joined with `/` they are the source identity (STO-13),
  which managed policy matches segment by segment (POL-10, POL-67, POL-68), and
  joined as directory components they are the clone path (STO-11), which `meld`
  deletes and re-clones. Without the check the SSH form, which splits only on
  the first `:`, admits a `host` such as `../../elsewhere` or `evil/host@x`: the
  first escapes the sources tree at `remove_dir_all` time, the second forges
  extra identity segments. `@`/`#` legality is per-part (STO-64): `host` refuses
  both; `owner` refuses `#` (it would sit before the repo segment and confuse
  `#`-splitting in item refs and hook targets) but allows `@` (a local path may
  legitimately carry it, `/src/proj@v2/agents`, and it collides with nothing
  there, since the `@<alias>` identity suffix, STO-58, only ever appends to
  `repo`); `repo` refuses both `@` (collides with that alias suffix and with the
  clone-dir leaf, STO-59) and `#` (collides with the item-link marker, LNK-4).
- `CLI-267` A network spec's (URL or SSH form) `host` must be a hostname:
  ASCII letters, digits, `.`, `-`, and `_`, optionally followed by `:<port>`
  digits, or a bracketed IPv6 address. Its `owner` and `repo` must not contain
  `?`. Otherwise it is refused (`UnsafeRepoSpec`). git reads everything from a
  `?` on as a query, so without this `https://evil.example?.corp.example/a/b`
  would carry the identity host `evil.example?.corp.example`, which a POL-10
  pattern like `*.corp.example/*/*` matches, while git connects to
  `evil.example`.
- `CLI-297` A URL may leave out its `https://`, as a browser's address bar and
  `recall --sources` show it: a spec whose first part is a hostname (CLI-267)
  with a `.` in it, followed by at least two more parts, is that https URL
  (`github.com/owner/repo`, or an item link, `learn` included). Two parts stay
  `owner/repo`. The CLI-215 note applies. The SSH form takes any login name in
  place of `git` (`org-12@github.com:owner/repo`), made of ASCII letters,
  digits, `.`, `-`, `_`, and `+` and not starting with `-`; it stays in the
  recorded url and never joins the identity.
- `CLI-310` The owner of the `owner/repo` shorthand holds no `:`
  (`InvalidRepoSpec`), so a prefix other than `github:` (`gh:acme/lib`) is
  refused, not read as the GitHub owner `gh:acme`.
- `CLI-298` A network spec's host may not be `local` (`UnsafeRepoSpec`):
  `local/<owner>/<repo>` is the identity of a repo on disk (STO-13), and a
  remote one would be read, and allowed by the managed policy (POL-56), as one.
- `CLI-265` A URL-form spec's scheme must be one git clones over its built-in
  transports: `https`, `http`, `ssh`, `git`, `git+ssh`, or `ssh+git`, compared
  case-insensitively and recorded in lowercase, the only form git knows
  (`file://` is the local form, CLI-11). Any other scheme is
  refused (`UnsafeRepoSpec`, naming the scheme) before anything is cloned or
  recorded. Git reads `<helper>::<address>` as a call to an installed
  `git-remote-<helper>` program with an address the spec controls (`ext::`
  runs a shell command), and the text before `://` would otherwise be passed
  through as the scheme, so a spec like `ext::sh -c '...'://h/o/r` from a
  curator's `[discover].sources` list, which `curate --yes` registers, would
  reach `git clone`.
- `CLI-12` Re-melding a repo whose source identity is already registered is not
  an error and does not re-clone or re-register. The identity includes the
  consumer alias (STO-58), so a re-meld is `meld` of a `(repo, alias)` that
  already exists; a differing `--namespace` is a fresh meld of a new instance, not a
  re-meld. It ensures the source's items are installed: if any are missing it
  installs them (the default-install flow, CLI-23, honoring `--yes` and
  CLI-306). When nothing remains to install (or with `--register-only`) it
  prints a status of the source's items: each item's effective name, whether it
  is installed, and the commit it was installed from, flagging items whose commit
  lags the source. Items are matched by stable identity (source, kind, bare name).
- `CLI-289` `meld` also takes the exact name of a registered source
  (`host/owner/repo`, with its `#<path>` and `@<alias>`), as `recall` shows it
  and as printed commands use it (VER-82, LNK-24). It is a re-meld (CLI-12) of
  that source. With a `--namespace` that differs, it melds another instance of
  the same repo. Any other value is read as a repo spec (CLI-11).
- `CLI-206` A re-meld (CLI-12) never re-clones or re-registers, so `--root`,
  `--add-root`, `--flat-skills`, and `--install-hook` cannot take effect on it:
  they are discovery/hook-setup flags set only at the meld that first registers
  a source (DSC-51/STO-17, DSC-84/STO-55, DSC-75/STO-44, HOOK-20). `--pin` is
  NOT in this list (see CLI-209: a re-meld honors it). When any of these
  remaining flags is given against an already-melded source, a one-line note
  (not printed under `--json`) lists exactly which flags were ignored and
  directs the user to `mind unmeld <source>` then `mind meld` again to apply
  them, so the drop is not silent. Follows the CLI-203 note pattern.
- `CLI-209` A re-meld (CLI-12) carrying `--pin` re-pins the already-registered
  source, unlike the CLI-206 discovery/hook flags: it resolves the pin request
  (CLI-200/CLI-201) against the source's currently recorded pin (the base
  point a bare `--pin HEAD` freezes, so it freezes whatever the source is
  pinned/following today rather than needing an `unmeld`/`meld` round trip),
  re-checks-out the existing clone at the resolved point (or, for a source
  that is still linked -- local and never pinned -- clones a fresh snapshot
  into the sources tree, same as a first meld's Step 3/4, so the live working
  tree is never touched), and records the resolved pin and commit. Reports
  `re-pinned <old> -> <new>` when the pin or commit changed, or that the
  source is already pinned to the resolved point when the request is a no-op
  (re-pinning to the value already recorded, with no upstream movement).
  Resolution/checkout failure (a bad ref, a network error) is a `Git` error
  that leaves the source's pin, commit, and clone dir exactly as they were
  (CLI-18) -- every git operation runs before any field on the registered
  source is mutated or the registry is saved. The POL-11 allowlist and POL-20
  require-pinned gates apply to the re-pin exactly as they do at a first meld,
  so a source that fell out of policy since it was melded cannot be silently
  re-pinned around the gate. Installed items whose content moved with the
  commit are then reported out of date by `recall`/`upgrade` exactly as any
  other upstream change is (CLI-75/LIFE-11).
- `CLI-13` `--namespace <prefix>` sets the source's namespace, overriding any
  `[source].namespace`. It is persisted and is not changed by `sync`. A `--namespace`
  prefix is an identity alias (STO-58): `meld <repo> --namespace <prefix>` denotes the
  instance `host/owner/repo@<prefix>`, which coexists with a bare meld of the same
  repo and with other aliases of it. It is never an in-place re-prefixing of a
  differently-aliased instance. To change an instance's prefix, edit it in the
  probe TUI (TUI-53, allowed only while no items are installed, CLI-161), or
  `unmeld` it and `meld` again with the new `--namespace`. `--namespace ''` removes the prefix
  (the bare `host/owner/repo` identity).
- `CLI-14` After melding, if a prefix is in effect and `--verbose` is in effect
  (CLI-162), unguarded prose references to siblings are reported as warnings (see
  namespacing.md NS-20). Without `--verbose` the warnings are suppressed. Warnings
  do not fail the command.
- `CLI-15` If the melded repo's `mind.toml` lists `[discover].sources`, each is
  melded recursively (see DSC-38), so one `meld` can pull in a curated set. When
  more than one source is added, `meld` reports the total count.
- `CLI-16` `meld --root <dir>` (repeatable) sets the source's scan roots,
  overriding any `[source].roots` (DSC-51). The roots are persisted on the source
  (STO-17). A root that is not a directory in the clone is `InvalidRoot`.
- `CLI-197` `meld --add-root <dir>` (repeatable) adds convention scan roots that
  compose with the source's authoritative discovery layer instead of replacing
  it (DSC-84): a `.claude-plugin/` manifest or an authoritative `mind.toml`
  keeps its items and each added root is convention-scanned in addition. The
  roots are persisted on the source (STO-55). A value that is not a directory in
  the clone is `InvalidRoot`.
- `CLI-158` `meld --flat-skills` force-enables flat skill discovery for the
  source: skills are bare-name directories at a scan root, with no `skills/`
  container (DSC-74). The flag is one-directional (no `--no-flat-skills`): it
  turns the layout on for a source that did not declare `[source].flat-skills`,
  but cannot disable a source's declared flat layout (DSC-75). It applies to the
  skill kind only; the discovery of every other kind is unaffected. It is
  persisted on the source (STO-44). For an authoritative `mind.toml` it is
  ignored with a note (DSC-76).
- `CLI-17` `meld` takes one pin flag, `--pin`, with a required value. Giving it
  twice is a usage error. The chosen pin is persisted on the source
  (STO-18). With no pin flag, the source's `[source]` pin directive (DSC-41)
  applies, else a remote source declaring `release-tags` pins the caret of its
  highest stable release (VER-50), else the default is following the remote
  default branch. `--pin`
  requires a value, so there is no bare-flag form that could ambiguously consume
  the following positional argument.
- `CLI-18` `meld` clones at the pinned point and records the resolved HEAD commit.
  A `follow` pin (`default-branch` / `follow-branch` / `tag`) checks out that
  branch or tag; a `ref` pin checks out the commit. For a `--pin` value that
  freezes (`HEAD` or a bare ref, CLI-200), the point is first checked out to
  resolve its current commit, which is then persisted as a `ref` pin. A pin that
  does not resolve in the remote is an `InvalidRef` error (kind `invalid-ref`)
  naming the value and what is missing (a branch, a tag, or a commit), without
  git's output, and nothing is registered; a re-pin and a `sync` report it the
  same way. A `branch=` value that names only a tag does not resolve.
  The clone is shallow (DSC-118) unless the source declares `history = "full"`
  (DSC-120).
- `CLI-200` `--pin <value>` where the value freezes to an immutable `ref` pin:
  `--pin HEAD` freezes the current resolved tip (the point that would otherwise be
  melded: the remote default branch, a deep-link branch ref (LNK-3), or a
  `[source]` directive) to its current commit sha. `--pin <ref>` (a bare tag name,
  sha, or branch name) resolves `<ref>` to its current commit and freezes that.
  Freezing a branch or tag snapshots its current tip; it does not track it. On
  `learn`, `--pin` is a bare flag that freezes a deep-link URL's ref (LNK-3); for a
  plain (non-URL) item ref it is a no-op and prints a note, and the install still
  proceeds.
- `CLI-201` `--pin branch=<name>` and `--pin tag=<name>` record a floating pin:
  `branch=<name>` tracks that branch (`follow-branch`); `tag=<name>` tracks that
  tag (`tag`), which re-points on sync if the upstream tag moves (CLI-55).
  `--pin version=<range>` records a version pin (VER-20). A value carrying an
  unrecognized `key=` form (anything but `branch=`, `tag=`, or `version=`) is a
  `BadPinSpec` usage error, so a mistyped key is not silently taken as a ref name.
- `CLI-202` (removed) The `--follow-branch`, `--pin-tag`, and `--pin-ref` flags
  are no longer accepted (CLI-281).
- `CLI-203` `learn <url> --pin` freezes the link instance's ref only at
  meld/registration (CLI-200, LNK-3). When the link is already melded, the
  meld+pin step is skipped, so `--pin` has no effect; `learn` prints a one-line
  note that `--pin` was ignored because the instance is already melded, rather
  than dropping the flag silently. The install still proceeds. Suppressed under
  `--json`.
- `CLI-19` An explicit `git@host:owner/repo` (or `ssh://`) spec clones over SSH
  using the user's key/agent, with no username/password prompt. With `ssh = true`
  in `~/.mind/config.toml`, `meld` (and `sync` auto-meld) also rewrites an https
  remote to its `git@host:owner/repo` SSH form before cloning, so the `owner/repo`
  shorthand uses SSH too. A `:<port>` of the https remote is dropped, since it is
  not the SSH one. A local path and an explicit `git@...` / `ssh://` spec
  are left unchanged; the rewritten URL is recorded, so later `sync`s reuse SSH.
  An https remote still authenticates as git normally does (a credential helper,
  or the interactive prompt).
- `CLI-23` By default, after registering the source, `meld` previews its items
  and prompts to install them all (the interactive form of `learn '<source>#*'`),
  installing the whole source on a yes. The prompt defaults to yes (`[Y/n]`, a
  bare Enter installs), since reaching it means the user chose to meld the source;
  it is reversible with `forget`. `--register-only`
  (CLI-165) stops at registering the source; its items remain
  available to `learn` later. `--yes` installs without prompting, including in a
  non-TTY context; without `--yes` a non-TTY `meld` is refused (CLI-306). Only
  the top-level source is offered (a curated super-source's nested sources are not
  auto-installed), and already-installed items are skipped (DEP-23). On a TTY
  the prompt is the unified plan (HOOK-180): it also lists the source's install
  hooks and the items' hooks, and answers them with the install.
- `CLI-306` A `meld` that cannot ask whether to install, because stdin is not a
  TTY or `--json` is given, needs `--yes` or `--register-only`. Without either
  it is an error (`--json` kind `confirmation-required`) that names both, so a
  script's `meld` does not pass having installed nothing. A new source is
  refused before it is cloned, and nothing is registered. A re-meld (CLI-12) is
  refused only while items are missing, and the message counts them, each item
  once (the matches of a `--learn`, a profile's members, and what they depend
  on); a `--pin`, `--home`, `--lobe`, or `--auto-update` given with it has been
  applied by then. `--no-default-profile` alone offers nothing to install
  (PROF-10), so it asks nothing: the items a curator's list would install
  (DSC-54) are left with a note that counts them. With `--recursive` it is
  refused like any other.
- `CLI-236` `meld <repo> --learn <NAME|GLOB>` replaces the CLI-23 install-all
  offer with a subset install: only the source's items matching the patterns are
  installed. The flag is repeatable, and each value may be an exact name
  (`review`), a kind-qualified name (`skill:review`), or a glob (`skill:*`,
  `pdf-*`). It conflicts with `--register-only`, which asks for the opposite. A
  re-meld (CLI-12) honors it too, and still ends with CLI-12's status report.

  *Matching.* A pattern is matched against each item's BARE name as well as its
  effective (prefixed) name, within the melded source only. Requiring the
  effective name would break the first-run case the flag exists for: at meld
  time the consumer has not necessarily seen the source's declared
  `[source].namespace`, and CLI-24 may prompt for it inside this very command, so
  `--learn review` must still find the item that installs as `team:review`.
  Within one source the two readings cannot disagree about which item is meant.
  Each match is then installed by its EXACT, kind-qualified ref
  (`<source>#<kind>:<effective-name>`), so an item name that itself contains
  glob metacharacters is never re-read as a pattern.

  *Rejected values.* A value that is empty, carries a `#` (it selects within the
  source being melded, so a source-qualified ref is a usage error), is not a
  parseable item ref, or is a malformed glob, is `InvalidLearnPattern`, whose
  message names which of the four it was. The check is pure syntax and runs
  BEFORE the clone, so a typo does not leave a registered source behind.

  *No match.* A pattern that parses but matches no item in the source is
  `LearnPatternNoMatch`, not the generic `ItemNotFound`: the user named it
  explicitly, so a typo must not pass as "nothing to install", and the message is
  scoped to the one source that was searched. It points at `mind probe --source
  <name> --no-tui`, which lists what that source OFFERS; `recall` lists what is
  INSTALLED, and after a no-match nothing from the source is installed, so it
  would answer with an empty listing. The message names the two things that most
  often explain a miss: an inventory that does not declare the item, which needs
  `--add-root <dir>` at the meld that REGISTERS the source (`--add-root` is
  ignored on a re-meld, CLI-206, so an already-melded repo must be unmelded
  first), and a super-source whose nested sources register as their own sources.
  The source stays melded, as it does whenever an install pass fails.

  *Install.* The matched items install as one batch through the ordinary `learn`
  path, so their dependency closure (DEP-30/31), the collision checks (CLI-33),
  and the refusals made before anything changes (LIFE-67, LIFE-68) apply to the
  batch as a whole. The gate around the batch is the CLI-23 meld gate, not `learn`'s:
  one preview and one prompt for the whole batch on a TTY, `--yes` installs
  without prompting, and a non-TTY run without `--yes` is refused (CLI-306).
  When every match is already installed, that is
  reported once for the batch rather than once per pattern (CLI-157).

  *Scope.* The curated chain is not walked: a pattern selects within the source
  being melded, so DSC-54/55/58's nested install pass would install items the
  user did not name. Nested sources are still REGISTERED by the meld; only their
  install pass is skipped. Because `--recursive` (DSC-55) has nothing to act on
  under `--learn`, passing both prints a note naming the ignored flag rather than
  dropping it silently, the same disclosure a re-meld gives an inapplicable flag
  (CLI-206).

  *`--json`.* The installed keys fold into the one meld object as CLI-156
  describes.

  This is the one-command form of "meld the whole repo, install just this", which
  is the second half of the remedy an item link's unsatisfiable reference points
  at (LNK-18).
- `CLI-156` In `--json` mode, `meld` is fully non-interactive and never prompts.
  When `--yes` is given the items are installed as part of the single meld result:
  the `installed` array in the JSON object lists the effective keys of every item
  installed in that call. With `--register-only` nothing is installed and the
  array is absent. Without either the meld is refused (CLI-306). In every case
  exactly ONE top-level JSON object is written to stdout (CLI-153).
- `CLI-24` When a source declares `[source].namespace` and no `--namespace` was given, an
  interactive `meld` prompts whether to namespace its items under that prefix:
  accept it, type a different prefix, or choose none. The prompt previews the
  resulting installed names under the declared prefix (e.g. `skill:jk:foo`) so the
  effect is visible before choosing. The choice becomes the source alias and
  applies to the scan and the install (`<prefix>:<name>`). A non-interactive meld
  accepts the declared prefix as-is. An empty alias (`--namespace ''` or the "no prefix"
  answer) explicitly overrides a declared prefix to none. A source that declares
  no prefix is not prompted.
- `CLI-25` `meld` with no `<repo>` argument defaults to the current directory
  (`.`), melding the repo the command is run in. Combined with the default
  install (CLI-23), running `mind meld` inside a source repo (e.g. one with a
  `mind.toml`) registers and installs that source.
- `CLI-27` A local-path source with no pin in effect is *linked*: `mind` reads it
  directly from its working tree (the path `meld` was given) rather than cloning
  it, so the maintainer's in-progress edits -- including an untracked or
  gitignored `mind.toml` -- are seen live by `meld`, `sync`, `upgrade`, and
  `recall`. `mind` never deletes a linked source's directory: `unmeld` removes the
  registry entry (and, by default, its installed items) but leaves the working
  tree, and a failed `meld` never touches it. `sync` does not fetch or reset a
  linked source (it only re-reads its HEAD); a deleted working tree is a per-source
  sync error (CLI-54). A pinned local source (any `--pin` or a `[source]`
  directive) is instead cloned as a snapshot at the pin, so pinning still works.
- `CLI-285` `meld` refuses a repository it could read nothing from, and registers
  nothing: a remote with no commits on its default branch (`NoCommits`), and a
  local path that is itself a bare repository (`BareRepository`), which has no
  working tree to link. Neither is refused when a pin (`--pin`, an item link's
  ref, a curator's) names something else to check out, nor is a bare repository
  under `--pin HEAD`: the source is a clone then. A local directory with no
  commits, or no items yet, is linked as usual.
- `CLI-296` A `meld` that fails leaves no clone behind: neither that of the source
  it named nor of one it curates that had already been cloned. The working tree
  of a linked source is not touched.
- `CLI-274` A pin on a local source, at `meld` or on a re-pin, needs the path to
  be the root of a git repository, since git clones no other directory. A
  directory outside any repository, or a subdirectory of one, fails with
  `NotARepoRoot`, naming the path and that `meld` without a pin reads it as it
  is. Nothing is registered or changed. Another git failure (such as a repository
  owned by another user) is reported as git gave it.

- `CLI-159` `meld --namespace <prefix>` sets the source's namespace, opting the
  source into prefixing (with no flag and no `[source].namespace`, items install bare,
  NS-2). `review` takes the same flag (CLI-133). `--namespace ''` removes the
  prefix (the explicit no-prefix override of a declared `[source].namespace`,
  CLI-13). The short form is `-N` (uppercase, CLI-163).
- `CLI-161` Changing a registered source's namespace in place (the TUI
  source-details editor, TUI-53, via `set_source_namespace`) is allowed only
  while no items from the source are installed; a change requested while items
  are installed is an error naming those items and directing the user to `forget`
  them first, with the namespace unchanged (NS-30). This changes the source's
  effective display prefix (`alias`), not its identity: the identity alias
  (`as_alias`, STO-58) is fixed at meld, so an in-place namespace change never
  renames the source or relocates its clone. To make a repo a distinct instance
  under a new prefix, `meld` it with a different `--namespace` (CLI-13), which registers
  a separate `@<alias>` instance.
- Cross-source collision detection (namespacing.md NS-43/44/45): after catalog
  discovery and before install, `meld` checks incoming items of every kind but
  agents against already-installed items from other sources. An incoming item
  whose effective `(kind, name)` pair matches an installed item from a different
  source is a cross-source collision (distinct from the same-invocation check at
  CLI-33 and from NS-41 for agents). In an interactive session (TTY, no
  `--yes`), `meld` pauses and prompts for a namespace prefix, suggesting the
  repo name (NS-44). In a non-interactive session (no TTY or `--yes`), `meld`
  exits non-zero, lists the conflicts, and suggests re-running with `--namespace
  <repo-name>` (NS-45). A source already carrying a namespace whose effective
  names do not collide is not affected.
- `CLI-177` When the top-level `meld` command fails to clone a remote source due
  to an authentication error (DSC-68 patterns), it prints a remediation hint to
  stderr before surfacing the error. The hint lists three alternatives: (1) the
  SSH remote form of the URL, shell-quoted since a curated source's owner and
  repo may carry shell metacharacters (e.g. `mind meld 'git@host:owner/repo'`), (2) setting
  `ssh = true` in `~/.mind/config.toml` to always prefer SSH for HTTPS remotes,
  and (3) configuring a git credential helper. The hint is suppressed for local
  sources (no SSH alternative applies).
- `CLI-178` When a `meld` (top-level) or `sync` (per-source) git operation fails
  with a proxy error -- matching "Received HTTP code 407", "The requested URL
  returned error: 407", or "Could not resolve proxy" (case-insensitive) -- a hint
  pointing at `HTTPS_PROXY` and `git http.proxy` is printed to stderr before the
  error is surfaced. The check is applied to the same `MindError::Git` stderr
  matching used by `is_auth_failure`.
- `CLI-180` Top-level `meld` clone errors (both the initial default-branch clone
  and the re-clone at pin) lead with git's stderr as the first line printed to
  stderr, so the actual cause is immediately visible. The reconstructed git
  command line and the internal store path are shown only under `--verbose`
  (CLI-162); without it those details are suppressed. The git stderr always
  appears regardless of `--verbose`. In human mode the error returned to the
  caller has its args reduced to `["clone"]` and its stderr set to
  `"(git output above)"` so the display does not repeat the store path and does
  not show the literal `<no stderr>` when output was already printed (CLI-185).
  Under `--json` the stderr is preserved intact in the returned error (CLI-184).
- `CLI-184` Under `--json`, `handle_top_level_clone_err` skips all stderr
  printing and returns the `MindError::Git` with git's stderr field intact and
  args reduced to `["clone"]`, so the CLI-181 JSON envelope's `message` field
  contains the actual cause from git rather than the literal `<no stderr>`.
- `CLI-185` In human mode, after printing git's stderr to the terminal,
  `handle_top_level_clone_err` sets the returned error's stderr field to
  `"(git output above)"` instead of clearing it, so the error trailer never
  displays the misleading literal `<no stderr>`.
- `CLI-186` Git stderr and error text echoed during meld clone failures (the
  top-level clone path) and sync per-source failures are passed through
  `strip_ansi` before being printed, preventing a hostile remote from embedding
  ANSI escape or Unicode bidi-override sequences to corrupt or spoof terminal
  output. A `MindError::Git`'s own message sanitizes its stderr (line by line,
  so its lines stay lines), url, and args the same way, so a git failure
  returned through any other path (a nested clone, `upgrade`, `curate`,
  `review`) is printed clean too.
- `CLI-224` A `review` finding's message (built from source-controlled text: a
  token, a hardcoded path, an `item.key()`) is passed through the same
  `strip_ansi` sanitization CLI-186 applies to git stderr, applied once at
  `Finding::hard`/`Finding::advisory` construction so both the human `error
  [kind]: ...`/`advisory [kind]: ...` text (CLI-131) and the `--json` document
  (CLI-219, including its CLI-221 `details` form on a hard failure) inherit the
  stripped string from the one place rather than each sanitizing separately.
  Serde alone keeps `--json` structurally valid but does not stop an embedded
  ANSI escape or bidi-override sequence from corrupting or spoofing a
  terminal that renders the message. `strip_ansi` (`src/sanitize.rs`) collapses
  a run of C0/DEL/C1 control characters that reach its own filter to a single
  space rather than deleting it -- in practice, the only such character is
  `\n` (every other C0/DEL/C1 control is already consumed with no trace by the
  first pass, `strip_ansi_escapes::strip`, before this function's filter ever
  runs) -- so text built by joining originally-separate lines with `\n` (a
  multi-line hook command embedded in a disclosure, an `item-hook` finding's
  `'{cmd}'`) is not silently fused into one word once the separator is
  stripped. A security-blocked Unicode code point (a bidi override, a
  directional mark U+200E/U+200F/U+061C, or a zero-width character
  U+200B/U+2060/U+FEFF) is still dropped with no space substituted, since none
  of those is a word boundary. A finding or disclosure built from more than
  one source-controlled field sanitizes EACH FIELD before composing them
  together, never the already-composed line: a dangling/incomplete escape
  sequence in one field can otherwise swallow a later field (or the literal
  text between them) once the two are joined, so sanitizing post-composition
  does not reliably clean every field individually.
- `CLI-225` Every error message or printed note that interpolates a
  source-or-user-influenced identity (a source name, a `meld --namespace`/
  `[source].namespace` alias, an item-link `#<path>` segment, an agent's harness
  `name:`, a suggested namespace prefix derived from a repo name, or any similar
  value) into a RUNNABLE command a reader is invited to copy and paste (`mind
  unmeld ...`, `mind forget ...`, `mind meld ...`, `mind hooks run ...`, or any
  shell command) shell-quotes that identity -- the POSIX single-quote `'\''`
  idiom (`sanitize::shell_quote`) -- before it lands in the command, applied
  unconditionally rather than only when the value "looks dangerous". None of
  these identities is restricted against shell metacharacters (`validate_prefix`
  and `is_safe_manifest_path` reject only path traversal, not `;`/`'`/`$`/a
  backtick/whitespace), so an unquoted splice would let a crafted identity turn
  the pasteable remedy into an injection: a `'` breaks out of a
  single-quote-framed raw value, after which `;`/`$(...)`/a backtick ride along.
  This generalizes the `hooks run` family's rule (HOOK-106) to every printed
  remedy: `LinkedSourceGone` (`mind unmeld`), `AgentCollision` (`mind forget
  agent:<name>`), and `SkillCollision` (`mind meld --namespace <prefix>`) each
  quote their interpolated identity by exactly this rule. A bare mention of the
  same identity in surrounding English prose (naming *what* is wrong, not a
  command to run) is not quoted; only the runnable command is. The rule is not
  limited to a `MindError` variant: an ordinary `println!`/`eprintln!` note in
  `commands/` and `install.rs` that offers a pasteable remedy is the same class
  and is quoted the same way -- the re-meld ignored-flags note (`mind unmeld
  <name>`), the emptied item-link forget hint (`mind unmeld <link-id>`), the
  `learn` not-found hint (`mind probe <query>`, echoing the user's own
  argument) and its melded-source hint (`mind learn --all <query>`), the
  unreachable-lobe note (`mind config lobes remove <path>`, a path taken from
  user config), the DSC-60 add-roots-yourself hint (`mind meld <source>
  --add-root <dir>`), `unmeld --keep-items`'s and the non-TTY post-meld
  install note's remaining-items hints (`mind forget`/`mind learn
  <source>#*`), the agent-collision skip warning (`mind forget
  <kind>:<name>`), a re-meld's per-item "not installed" listing (`mind learn
  <kind>:<name>`), and `init-source`'s `--template` hint (`mind init-source
  <dir> --template`, the user's own path argument).
- `CLI-187` When no sources are melded, all verbs that report the empty state
  (sync, recall, probe) emit the same message: "no sources melded; run `mind
  meld <owner/repo>` to add one". This consistent phrasing always names the
  next command so a first-run user has a clear path forward regardless of which
  verb they tried first.

## unmeld

- `CLI-20` `unmeld <name>` removes the source's clone and registry entry.
  `name` is a **ref** (CLI-5): it must resolve to exactly one source. It is
  the full identity (`host/owner/repo`, plus the `@<alias>` suffix for an
  identity-aliased instance, STO-58) or an unambiguous trailing suffix (e.g.
  `repo`, `owner/repo`, or `repo@<alias>`). The `@<alias>` is part of the
  identity, so a bare suffix reaches only the un-aliased instance: with both a
  bare `repo` and a `repo@jk` melded, `unmeld repo` targets only the bare one and
  `unmeld repo@jk` the aliased one (use a glob, CLI-28, to remove several at
  once). An unknown name is `SourceNotFound` and an ambiguous suffix is
  `AmbiguousSource` -- unlike `sync`'s `[source]` **filter** (CLI-231), which
  intentionally allows a plain name or suffix to match several sources, a
  non-glob `unmeld` ref never widens to more than one. The former visible
  alias `detach` is removed and is now a usage error (CLI-172).
- `CLI-21` `unmeld <name>` by default uninstalls every item installed from the
  source (each via its file registry, then its manifest entry), mirroring meld's
  install-by-default (CLI-23): dropping a source cleans up after itself in one
  step. It first lists the items it will remove and confirms (CLI-260). On a
  TTY that confirmation is the unified plan, which also lists the uninstall
  hooks (HOOK-186).
- `CLI-260` Every `unmeld` confirms before it removes anything or runs any
  uninstall hook: a single-item or empty source, `--keep-items` (CLI-22), and a
  glob (CLI-28) alike. The confirmation defaults to no: `[y/N]`, or the plan's
  `[y/s/r/N]` when it lists hooks (HOOK-186), so Enter and EOF (CLI-258)
  remove nothing. `--yes` (`-y`) skips it. A non-TTY or `--json` run without
  `--yes` refuses with `ConfirmationRequired` (CLI-259, LIFE-45).
- `CLI-22` `unmeld --keep-items` (CLI-166)
  removes only the source (clone and registry entry) and leaves its installed items
  in place. It lists those orphaned items and suggests the `forget` command to
  remove them later. This is the opt-out from the default item removal (CLI-21),
  mirroring `meld --register-only` (CLI-165). It confirms like any `unmeld`
  (CLI-260).
- `unmeld` runs the source's uninstall hooks before removal and accepts
  `--accept-hooks` to run them unattended (CLI-250), and
  `--uninstall-hook <cmd>` to supply or override the uninstall hook (see
  install-hooks.md, HOOK-54, HOOK-59).
- `CLI-227` (removed) `unmeld` and `forget` no longer accept their pre-CLI-250
  spellings (CLI-281).
- `CLI-250` Every verb that runs hooks (`meld`, `learn`, `forget`, `unmeld`,
  `prune`, `upgrade`, `sync --upgrade`, `curate`, `hooks run`) takes one
  consent flag,
  `--accept-hooks[=<events>]`. Bare, it runs every hook without the safety
  prompt; with `=<events>`, a comma-separated list of `install`, `update`,
  `uninstall`, `build`, `items`, only the hooks for those events (HOOK-150,
  HOOK-194). The value
  must be attached with `=`, so a bare `--accept-hooks` never consumes the next
  word as its value. The flag is repeatable. An unknown event, or an empty list
  (`--accept-hooks=`), is a usage error. Naming an event the verb never runs
  (`forget --accept-hooks=build`) is accepted and changes nothing. On `sync`
  it requires `--upgrade`, as the hooks only run in that pass.
- `CLI-251` (removed) The `--dangerously-skip-*` flags `--accept-hooks`
  replaced are no longer accepted on any verb (CLI-281).
- `CLI-230` `unmeld` accepts `remove` and `rm` as additional visible aliases,
  for symmetry with `learn`'s `install` alias and `forget`'s `unlearn`/
  `uninstall` aliases.
- `CLI-28` `unmeld <pattern>` accepts a glob (`*`, `?`, `[`) in place of an exact
  name or suffix (CLI-20), matched against each melded source's `host/owner/repo`
  identity and its trailing-suffix forms, mirroring `learn`/`forget` glob selection
  (CLI-31, CLI-41). The pattern is matched against the identity as a plain string,
  so `*` spans any run including `/`: `mind unmeld '*agents'` removes
  `github.com/jaemk/agents`. Every matching source is unmelded, each per its normal
  path (CLI-21 by default, or CLI-22 under `--keep-items`). A glob is what permits
  a multi-source match: a plain name or suffix (the CLI-20 ref) that resolves to
  several sources is still `AmbiguousSource` (CLI-20), but a glob removes all it
  matches. A glob matching no source is `SourceNotFound`. When a glob matches more
  than one source, `unmeld` lists the matched sources and confirms before removing
  them (the CLI-260 confirmation, once for all of them, defaulting to no);
  `--yes` skips the confirmation.

- `CLI-299` Under `--json`, an `unmeld` whose glob matched more than one source
  answers for all of them in one document. `target` is the glob, `count` the sum
  over the sources, and `sources` has one `{"source", "outcome", "count"}` object
  per source, in the order they were unmelded. `outcome` is that of the sources
  (CLI-153), or `"aborted"` when one of them was. A glob that matched one source
  answers as its full name does.
- `CLI-320` A source argument that is the full name of a melded source names that
  source alone, whether the verb takes a ref (CLI-20) or a filter (CLI-231):
  `unmeld`, `sync`, `upgrade` and its `--source`, `hooks run` and `hooks list`
  (CLI-194), `learn` and `forget` with `--profile`, and `review`. That it is also
  the trailing suffix of a longer name (a GitLab mirror
  `gitlab.com/github.com/a/tools` of `github.com/a/tools`) does not make it
  ambiguous or select both, and a glob character in the name itself (an item link
  to `skills/pdf[x]`) does not make it a pattern. A malformed glob that is not
  such a name is `InvalidPattern` in each of them that takes a glob.
- `CLI-291` The `SourceNotFound` error suggests the sources whose repo the
  selector matches but whose name it does not, because they were melded under a
  namespace or as an item link: `did you mean 'github.com/owner/agents@jk'?` for
  `agents`. It names three at most, and `mind recall --sources`.

## learn

- `CLI-30` `learn <item>` with an exact ref installs the single matching item:
  it copies the item into the store and links it into every configured agent
  home (see lifecycle.md, STO-14), except a store-only tool or resource, which
  installs to the store with no link (TOOL-3, RES-6). It records the item in the
  manifest; a ref matching none is `ItemNotFound` and one matching several is
  `AmbiguousItem`.
- `CLI-31` When the ref name is a glob (`*`, `?`, `[`), `learn` installs every
  matching item. The kind prefix, source qualifier, and glob compose: `'*'` is
  everything, `'skill:*'` all skills, `'owner/repo#*'` all items of one source,
  `'owner/repo#skill:*'` all skills of one source. A glob matching nothing is
  `ItemNotFound`.
- `CLI-32` `--dry-run` (`-n`) lists the items that would be installed and installs
  nothing.
- `CLI-33` The collision check runs before any install: if the selected set
  contains two items that would install under the same `kind:name`, `learn`
  errors (`AmbiguousItem`) and installs nothing.
- `CLI-34` If a later item in a multi-item `learn` fails, the items already
  installed are still recorded in the manifest (state stays consistent with
  disk) and the failure is reported.
- `CLI-35` `learn --force` (`-f`) overwrites a link target that already exists
  and is not managed by mind (the clobber guard, LIFE-41), replacing the user's
  file, directory, or foreign link. Without `--force`, hitting such a conflict
  prompts on a TTY to overwrite that one target (a yes installs it forced, a no
  refuses it, an `a` per CLI-247) and, in a non-TTY context, refuses with
  `LinkOccupied` as before. The forced overwrite stays transactional: it is
  decided before staging, so a refusal changes nothing. `meld --force` applies
  the same to its default install.
- `CLI-246` `meld --overwrite` and `learn --overwrite` accept every overwrite
  of a link target mind did not create in the run, without a prompt per
  conflict, on a TTY or not. For `learn` it is the same as `--force`. For
  `meld` it is only that: unlike `meld --force`, a re-meld does not re-offer
  install hooks already run at the current commit (HOOK-60). `--force` wins
  when both are given.
- `CLI-247` The CLI-35 overwrite prompt reads `[y/N/a]`. `y` overwrites this
  target, `a` (or `all`) overwrites it and every later conflict in the same
  run without asking again, and `n`, a bare Enter, or EOF refuses (CLI-258).
  Any other reply is asked again (CLI-257).
- `CLI-36` `learn <source> --all` is shorthand for `learn '<source>#*'`: it
  appends the `#*` selector to the positional ref, promoting it from an item name
  to a source qualifier and installing every item of that source (CLI-31), deps
  and all. `--all` is rejected with `InvalidItemRef` when the ref already carries
  a `#` selector, since the selector would be doubled.
- `CLI-157` When every item in a `learn` selection is already installed (the
  dependency closure after DEP-23 filtering is empty),
  `learn` exits 0 but treats this as a distinct no-op, not a silent success. In
  human output it prints "already installed; nothing to do" to stdout, with
  `--dry-run` too. Under `--json` (a dry run keeps its `"dry-run"` outcome) it
  emits a single result object whose outcome token is `"up-to-date"`
  rather than `"installed"` (which requires at least one item was actually
  installed), so callers can distinguish a real install from a re-run that
  changed nothing.
- `CLI-275` An item selected by `learn` whose `kind:name` is installed from
  another source counts as installed (DEP-23) and is left alone. `learn` says so
  in a note on stderr, naming both sources and the `mind forget` that makes room
  for it, with `--dry-run` and `--json` too. The outcome and exit code do not
  change.
- `CLI-179` When `learn <name>` finds no item matching the query and at least one
  source is melded (`sources > 0`), the error directs the user to `mind probe
  <query>` to search the available catalog. `probe` searches for a plain
  substring, so a `kind:` or `source#` ref passes on its bare name, and a glob
  or a query with a non-printing character is left out: plain `mind probe`. The
  zero-sources case
  (`sources == 0`) is unchanged: it directs the user to `mind meld` instead.
  `mind sync` is not mentioned because syncing cannot surface an item that does not
  exist in any melded source; only browsing with `probe` can confirm what is
  available.
- `CLI-273` An error about an item ref that matched nothing (`learn`, `forget`,
  `recall <item>`, `hooks run`, `hooks list`) names the whole ref, its `source#`
  and `kind:` qualifiers included. The bare name alone can be false: `review`
  may be installed from another source. The not-installed error also names
  `mind recall`.
- `CLI-208` When `learn <name>` finds no item matching the query (`ItemNotFound`)
  and the query names -- exactly, or as an unambiguous trailing suffix (the same
  match rule as a source qualifier, CLI-5) -- exactly one already-melded source, a
  second stderr hint (alongside CLI-179) names that source and points at
  `mind learn --all <name>` to install all of its items. `learn <source-name>`
  reads like `meld`'s `<repo>` argument, and `install` (the `learn` alias) trains
  exactly that habit, so this is the most common way a query resolves to a source
  rather than an item. Suppressed under `--json`, matching the CLI-179 hint. Not
  printed when the query matches zero or more than one melded source (an ambiguous
  suffix is not a case this hint disambiguates).

## forget

- `CLI-40` `forget <item>` (aliases: `unlearn`, `uninstall`) removes an
  installed item using its file registry and deletes its manifest entry. The ref
  is matched against the manifest by effective name, honoring a `kind:` prefix
  and an `owner/repo#` source qualifier; a bare name that matches more than one
  installed item (e.g. a skill and an agent of the same name) is
  `AmbiguousItem`, and one matching none is `NotInstalled`.
- `CLI-41` When the ref name is a glob, `forget` uninstalls every matching
  installed item, mirroring `learn`'s glob selection (CLI-31). The kind prefix
  and source qualifier compose with the glob. A glob matching no installed item
  is `NotInstalled`.
- `CLI-42` When `forget` would remove more than one item (a glob that matched
  more broadly than intended), it lists the matched items and confirms before
  removing any. `--yes` (`-y`) skips the prompt; a non-TTY run without `--yes`
  refuses (`ConfirmationRequired`) rather than removing silently. Removing a
  single exact match is not prompted.
- `CLI-245` `forget --dropped` removes every installed item its source no
  longer offers: no catalog item shares its stable identity (source, kind, bare
  name), as `recall` marks "removed upstream", or its source is no longer
  melded (`unmeld --keep-items`, CLI-22). An item whose source is melded but
  whose clone is missing is kept, since nothing says it was dropped. An optional
  `<item>` ref or glob narrows the set. CLI-42's confirmation applies when more
  than one item would go. No item uninstall hook runs: an item's hooks are
  read from its source's catalog (HOOK-82), which no longer lists any item in
  this set. With nothing dropped it says so and removes nothing;
  under `--json` the outcome is `no-op`. The hint `upgrade` prints for a drop
  (VER-65) names `mind prune` (CLI-261).

## prune

- `CLI-261` `prune [<source>]` removes the CLI-245 set: every installed item
  whose source is no longer melded, or whose melded source's catalog has no
  item with its stable identity, together with each source's profile
  leftovers (PROF-37, PROF-38). An item of a melded source with no clone is
  kept. `<source>` is `sync`'s filter (CLI-231: an exact name, a trailing
  suffix, or a glob) matched against the source each item was installed from,
  so a source unmelded with `--keep-items` still matches; it narrows the set
  to those items. A filter that matches neither an installed item's source nor
  a melded source is a `SourceNotFound` error, and a malformed glob is
  `InvalidPattern`. CLI-42's confirmation applies when more than one item
  would go. As with `forget --dropped`, no uninstall hook runs for a dropped
  item, and no DEP-60 dependents check applies: the dependency graph is built
  from the catalog, which no longer lists a dropped item, so an installed item
  that still requires one is already broken upstream and is left installed
  (DEP-50). A profile leftover's uninstall hooks do run, under
  `--accept-hooks` (CLI-250); `prune` takes no `--force`, since a leftover
  never has a dependent. Each removal prints `pruned <key>`. With nothing to
  remove it prints `no dropped items or profile leftovers; nothing to prune`. Under `--json` the result's `action`
  is `prune` and its `target` the filter (`*` without one), with outcome
  `removed` (the keys in `removed`) or `no-op`. Narrowing by item is
  `forget --dropped <item>`, the same operation under `forget`. The `recall`
  status view (CLI-74) marks such an item `(removed upstream; run mind
  prune)`, as it marks an outdated one `(outdated; run mind upgrade)`.

## sync

- `CLI-50` `sync` fetches every source, resets its clone to the remote default
  branch, and updates the recorded commit and `[source].description`. A linked
  local source (CLI-27) is not fetched or reset: `sync` only re-reads its HEAD
  and updates the recorded commit from the working tree.
- `CLI-231` `sync` accepts an optional `[source]` **filter**: `mind sync
  <source>` fetches every melded source whose name matches it -- exactly
  (`host/owner/repo`), by trailing suffix (e.g. `repo` or `owner/repo`), or by
  glob -- leaving every other source untouched. A `sync` filter is a
  deliberately different concept from `unmeld`'s **ref** (CLI-20): a filter is
  NOT required to be unambiguous, and is not an error when it is not. A suffix
  shared by more than one melded source (e.g. two sources both ending in
  `/tools`) matches and syncs all of them rather than erroring, the same way a
  glob does -- appropriate because `sync` is a non-destructive refresh, unlike
  `unmeld`, which destroys and refuses to guess. `upgrade --source` (CLI-244)
  and `prune` (CLI-261) take the same filter. A filter that matches no melded
  source (against a non-empty registry) is a `SourceNotFound` error, so a typo
  is reported rather than silently syncing nothing; a malformed glob is an
  `InvalidPattern` error. With a filter, two whole-registry passes are skipped:
  the managed-policy auto-meld provisioning (POL-32) and the
  `[discover].sources`/marketplace nested-source re-walk (DSC-57) run only for a
  full `sync`. This does NOT extend to the `--upgrade` pass (CLI-53): see
  `CLI-232`, which scopes that pass to the same filter rather than leaving it
  global, and `CLI-233`, which names the filter's matches in the confirmation
  when it matched more than one. With no filter, every source is fetched
  (CLI-50, the unchanged default).
- `CLI-51` With no sources melded, `sync` reports that and exits successfully.
- `CLI-52` `sync` does not change consumer aliases.
- `CLI-53` `sync --upgrade` runs an `upgrade` pass after refreshing sources
  (reporting pending upgrades and prompting before applying, exactly like
  `upgrade`), so a single command both fetches upstream and applies pending
  upgrades.
- `CLI-232` With a `[source]` filter, `sync <source> --upgrade`'s `--upgrade`
  pass is scoped to the filter's matched source(s) (CLI-231), the same set
  `sync` itself just refreshed: only installed items whose recorded source is
  in that set are considered for upgrade, and a source's install hook is
  re-run (HOOK-11) only when its source is in that set. Without this,
  `--upgrade` pass ran unscoped regardless of the filter: `mind sync alpha
  --upgrade --yes` would upgrade every installed item from every melded
  source, and re-run install hooks (arbitrary shell) for sources the caller
  never named -- exactly the protection a scoped `upgrade <item>` already
  provides (HOOK-11), silently lost when the same scoping is expressed
  through `sync <source>` instead. With no filter, the pass is unscoped
  (every source), unchanged.
- `CLI-233` When an upgrade pass's scope (CLI-234) spans more than one source,
  the multi-source disclosure (CLI-235) names every source in that scope: a
  filter is allowed to match more sources than a plain name suggests
  (CLI-231), so applying the upgrade pass to all of them -- and possibly
  re-running each one's install hook (HOOK-11), arbitrary shell -- can
  silently widen past what `mind sync skills --upgrade` (or `mind upgrade
  'suffix#*'`, CLI-234) reads as. A scope of exactly one source, or an
  unscoped `--upgrade` pass, leaves the confirmation unchanged: naming a
  single match is not new information. `--yes` does not suppress the
  disclosure (CLI-235): unlike a `[Y/n]` prompt, this is not a confirmation
  step to skip.
- `CLI-234` The multi-source disclosure's scope (CLI-233) is not
  `sync <source> --upgrade`'s filter alone: it covers every scoping
  mechanism in play for the pass (their intersection when more than one
  applies, CLI-244, since the pass touches only sources every one admits) --
  a `sync`/`upgrade` source filter, an
  `upgrade <item>` item-ref filter (whose embedded `owner/repo#` qualifier is
  itself a filter over sources, CLI-63/CLI-5), and the TUI's confirmed-key
  scope (TUI-72/TUI-73) -- each of which can independently span more than one
  source. `mind upgrade '<suffix>#*'` has the identical HOOK-11 blast radius
  as a multi-match `sync <filter> --upgrade` (every source the filter matched
  has its items upgraded and its install hook possibly re-run), so it
  discloses the same way: naming every source its item-ref filter matched,
  before consent.
- `CLI-235` The multi-source disclosure (CLI-233/CLI-234) fires BEFORE
  `upgrade`'s HOOK-11 install-hook re-run pass runs, and unconditionally
  whenever the scope spans more than one source -- independent of whether any
  upgrade ends up pending, and independent of `--yes`. Earlier, the
  disclosure printed only from inside the `--yes`-absent confirmation branch,
  which is reached AFTER the hook re-run pass already ran and only when a
  pending upgrade existed: a filter that re-ran two sources' install hooks
  and then found nothing pending reported "everything is up to date" with no
  disclosure at all, and `--yes` (the common unattended/CI form) skipped the
  confirmation branch entirely, so it never disclosed either -- in both cases
  the wording ("possibly re-running the install hook of") read as a
  forward-looking warning for a side effect that, by the time it printed
  (or would have printed), had either not printed at all or had already run.
  In text mode the disclosure prints directly (before any hook-execution
  output); under `--json`, whose stdout carries exactly one JSON document
  (CLI-181), it prints to stderr instead, since `--json --yes` has no
  `ConfirmationRequired` error to carry it and even `--json` without `--yes`
  reaches the confirmation (where the note is still folded into
  `ConfirmationRequired.action`, CLI-233) only after the hook pass has
  already run. The disclosure names the filter/selector TEXT that produced
  the scope (when the caller has one to offer; the TUI's key-scoped apply
  does not) and every source in that scope -- not only the sources that end
  up contributing a pending upgrade, since the disclosure fires before
  `pending` is computed -- and ends by naming the remedy: narrow with a
  longer suffix, or the full `host/owner/repo` identity.
- `CLI-244` `upgrade --source <filter>` syncs and upgrades the melded sources
  the filter matches and no others. The filter is `sync`'s `[source]` filter
  (CLI-231): an exact name, a trailing suffix, or a glob; one that matches
  nothing is a `SourceNotFound` error and a malformed glob is
  `InvalidPattern`. The pre-pass fetch (CLI-169) is limited to the matched
  sources, so every other source's clone and recorded commit are untouched;
  `--no-sync` still skips the fetch. The pass is the one `sync <filter>
  --upgrade` runs (CLI-232): only items whose recorded source matched are
  considered, only the matched sources' hooks re-run (HOOK-11), and their
  profiles are re-expanded (PROF-21). An `[item]` argument narrows the pass
  further: the scope is the intersection of the two, the multi-source
  disclosure (CLI-233) names that intersection and quotes both filters'
  text (CLI-235), and profiles are not
  re-expanded (PROF-21's `upgrade <item>` rule).
- `CLI-54` A per-source failure (e.g. a network error on one remote) does not
  abort the run: `sync` refreshes each source independently, persists the
  progress made (the recorded commits of the sources that succeeded), reports
  each failure, and exits non-zero (`SyncFailed`). With a failure, the `--upgrade`
  pass is skipped. Under `--json` each failure is reported on stderr, since the
  error envelope only counts them.
- `CLI-248` `sync` and `upgrade`'s pre-pass fetch (CLI-169) refresh their
  sources in parallel, up to 8 at once (CLI-249). Results are reported and recorded in
  registry order, the same output a one-at-a-time sync produces. While more
  than one source is fetching, git runs non-interactively (no credential,
  passphrase, or host-key prompt); a source whose fetch failed where git would
  have prompted is retried on its own afterwards with prompting allowed.
- `CLI-249` `MIND_MAX_PARALLEL_FETCHES` sets the CLI-248 limit. A positive
  integer is used as given; a missing, non-numeric, or zero value means the
  default, 8. A limit of 1 fetches one source at a time with prompting allowed
  throughout, as `sync` did before CLI-248.
- `CLI-55` `sync` resolves each source against its recorded pin (STO-18): a
  source with no pin resets to the tip of the remote's current default branch,
  which may be another branch than the one it was cloned from (a rename); a
  `follow-branch` source resets to that branch's current tip and updates the
  recorded commit; a `pin-tag` source re-fetches but stays at the pinned tag, so
  its recorded commit moves only if the upstream tag was moved (a moved tag is
  reset to); a `pin-ref` source stays at its commit, fetching it only when the
  clone lacks it (DSC-119). A `pin-ref` that names a branch or a tag is resolved
  once, and the source stays at that commit. A version pin re-resolves its range
  (VER-43). `sync` never changes the pin itself (cf. CLI-52 for aliases).
  `upgrade` and `introspect` operate on the synced (pinned) content, so a
  `pin-tag` source does not report drift as upstream's default branch advances
  past the tag.

## upgrade

- `CLI-60` `upgrade` reports pending upgrades and, unless `--yes` is given, prompts
  `[Y/n]` (default Yes, a bare Enter or EOF applies, CLI-258) before applying
  anything. The affirmative is the default because reaching the prompt means the
  user asked to upgrade, and an upgrade is reversible (re-pin and `sync`/`upgrade`,
  or `forget`). Without a TTY and without `--yes`, `upgrade` refuses with
  `ConfirmationRequired` (CLI-259). On a TTY the prompt is the unified plan
  (HOOK-180), which also lists the pending source hooks and each item's hooks;
  the source hook pass runs only after it is answered (HOOK-183).
- `CLI-61` The report lists, per item, the hash and commit deltas, and a compare
  URL when the source host supports one. A namespace change is shown as a rename.
- `CLI-176` The compare URL is produced for https remotes using the GitHub
  `/compare/<old>...<new>` URL shape by constructing
  `https://<host>/<owner>/<repo>/compare/<old>...<new>`. This covers GitHub.com,
  GitHub Enterprise Server, and Gitea/Forgejo instances. SSH remotes and
  local/file paths return no compare URL because there is no web host to link to.
- `CLI-188` Hosts whose hostname contains the substring "gitlab" or "bitbucket"
  (case-insensitive) use a different compare URL shape and therefore return no
  compare URL. This supersedes the broader claim in CLI-176 that the GitHub shape
  applies to any https forge: those two forge families are suppressed because the
  GitHub-shaped link would 404. A self-hosted instance on a neutral hostname (e.g.
  `git.corp.internal`) continues to produce the GitHub-shaped link.
- `CLI-62` `--yes` applies upgrades without prompting.
- `CLI-63` An optional `item` limits upgrade to the matching installed item(s),
  matched against the manifest by effective name and honoring a `kind:` prefix
  and an `owner/repo#` source qualifier (`installed_matches_glob`, `resolve.rs`).
  `item` is itself a **filter** over installed items, not a `unmeld`-style ref:
  it may match several installed items and, unlike `unmeld`'s `<name>`
  (CLI-20), that is never an error -- every match is upgraded, from every
  source it matches. The embedded `owner/repo#` qualifier is this same kind of
  filter, not a ref (CLI-5): `source_matches` tests each candidate source's
  suffix independently, so when it matches more than one source (e.g. two
  melded sources both ending in `/tools`), `upgrade`'s selection spans every
  installed item from every one of them -- silently, in the sense that it is
  not itself an error; CLI-234 separately discloses that scope before the
  confirmation when it spans more than one source. This is never
  `AmbiguousItem` on account of the qualifier alone: `upgrade`'s filter always
  selects every match (CLI-65) rather than requiring a single one, so it never
  goes through the single-match `resolve()` path (CLI-3) that could raise it.
- `CLI-264` `forget --dry-run`, `prune --dry-run`, and `unmeld --dry-run` preview their selected
  removals without changing installed items or running hooks. They report the
  store and lobe paths, dependents, and known hooks, in text or JSON. `forget`
  also previews unmanaged entries, including an exact unmanaged fallback;
  `--profile` reports the profile disable plan, retained dependents, and the
  profiles that would remain. `unmeld` uses the same source selection and
  hook plan as removal and honors `--keep-items`. With nothing to remove the
  text is the line the removal itself prints. The JSON document has the
  outcome `dry-run` (CLI-153). A JSON hook row here and in
  `upgrade --dry-run` (CLI-263) carries the hook's `label` (HOOK-51) and its
  `command`, shown as HOOK-199 shows it. The normal shared-lock
  initialization may create the mind home and lock file.
- `CLI-64` With nothing pending, `upgrade` reports up to date and changes nothing.
- `CLI-263` `upgrade --dry-run` previews the current local checkouts without
  fetching, recording tracking changes, applying upgrades, or running hooks. It
  honors item and source filters, reports pending upgrades, tracked additions,
  removals, ignored additions and hooks for existing items and sources, and
  names in-scope sources that could not be scanned. It also reports each
  in-scope breaking release as not applied (VER-61), each source move a newly
  declared `mind-home` would make (HOME-15), including the curated sources that
  follow it (HOME-5), the dependencies the additions would install beyond
  themselves, and the install hooks of every addition and dependency. JSON
  reports these as structured arrays (`breaking`, `home_moves`, `dependencies`,
  `hooks`), with the outcome `dry-run` (CLI-153). Preview rejects the same
  rename and link collisions (LIFE-46, LIFE-67) as the application pass. It
  discloses that content diffs and build output are not predicted, and in text
  mode says `everything is up to date` when nothing would change;
  `--allow-breaking` cannot be combined with the preview. As with other
  shared-lock commands, the mind home and lock file may be created when absent.
- `CLI-262` An `upgrade` positional that matches no installed item under
  CLI-63/CLI-65 but does match a melded source under `sync`'s filter
  (CLI-231) is read as `--source <filter>` (CLI-244): `mind upgrade
  owner/repo` syncs and upgrades that source. One that matches an installed
  item keeps its CLI-63 meaning; when it also matches a melded source and is
  not a glob, a note on stderr names the `mind upgrade --source <filter>`
  spelling. One that matches neither is CLI-305's error. With `--source`
  given, the positional is always an item filter.
- `CLI-305` An `upgrade` positional, exact or a glob, that matches neither an
  installed item nor a melded source is an `UpgradeTargetNotFound` error
  (`--json` kind `upgrade-target-not-found`) naming it, with or without
  `--dry-run`, before anything is fetched. With `--source` it is that error
  when no installed item from the matching sources matches it. A malformed glob
  is `InvalidPattern`. This is what `forget` (CLI-41), `sync` (CLI-231), and
  `prune` (CLI-261) do with a filter that matches nothing: a typo does not
  pass for "up to date".
- `CLI-65` When the `item` filter's name is a glob (`*`, `?`, `[`), `upgrade`
  limits the pass to every installed item whose effective name matches the
  glob, mirroring `forget`'s glob selection (CLI-41). The `kind:` prefix and
  `owner/repo#` source qualifier compose with the glob exactly as they do for
  an exact match (CLI-63), so `upgrade 'jk:*'` upgrades a namespace, `upgrade
  'skill:*'` a kind, and `upgrade 'owner/repo#*'` a whole source in one pass.
  A glob that matches only items already up to date reports nothing pending
  and changes nothing (CLI-64); one that matches nothing is CLI-305's error.
- `CLI-211` A source `upgrade` cannot scan (its clone is missing, or scanning it
  otherwise fails, e.g. an item-link instance whose linked path vanished) does not
  silently drop out of the delta computation: `upgrade` prints a warning naming the
  source and pointing at `mind sync` / `mind introspect` to diagnose it, and the run
  is never reported as fully up to date (CLI-64) while any source could not be
  checked, even when no OTHER pending upgrade exists -- an unscannable source is
  itself an actionable condition, not silence.
- `CLI-212` A linked local source (`Source::is_linked`, CLI-27) whose working
  tree has vanished since it was melded (the docs' own `/tmp` recipe with no
  teardown, or a repo directory a user deleted) is a `LinkedSourceGone` error
  naming the source and the missing path, with the exact `mind unmeld <name>`
  remedy, raised by `catalog::scan_source` before a less specific error (a
  convention-scan `InvalidRoot`, or `MindToml::load` silently treating the
  missing directory as "no mind.toml") could obscure the real cause.
- `CLI-213` Listing every source's catalog (`recall`, `probe`, `learn`'s item
  resolution) degrades past a single `LinkedSourceGone` source (CLI-212)
  instead of hard-failing the whole call: the dead source is skipped with a
  warning on stderr, and the sources that DID scan are still shown/searched/
  resolved against. Any other scan failure degrades the same way (CLI-283).
  `meld`'s own scan of the source it just cloned, and
  `dump`'s reconstruction, are unaffected: both still hard-fail on any scan
  error, including this one -- a partial dump is worse than none, and naming a
  specific broken source (rather than merely listing everything) should still
  surface the problem plainly. `introspect` (CLI-210) and `upgrade` (CLI-211)
  already scan per-source independently, so they surface `LinkedSourceGone` as
  their existing `source-scan-failed`/unscannable-source finding with no
  further change.
- `CLI-283` A melded source that cannot be scanned for any reason (a `mind.toml`
  that does not parse or sets a removed key, a version gate, a duplicate item, a
  directory that is gone) does not stop a verb from using the others. `recall`,
  `probe`, `learn`, `prune`, `forget --dropped`, the profile verbs, and the
  install step of `meld` go on with the sources they can scan, and print one
  stderr warning per such source, holding its error (CLI-279).
  - `recall` lists the source with `[could not be scanned]` in its header and
    its installed items as installed, without saying they were removed upstream.
    `recall <item>` scans only the item's own source, and `recall --source` only
    the matching ones.
  - `prune` and `forget --dropped` keep the source's items: whether it still
    ships them is unknown.
  - A command that names the source fails with the source's error and prints no
    warning: `learn <source>#<item>` that matches nothing elsewhere,
    `prune <source>` given a name and not a glob (it keeps the items of one
    whose directory is gone, as above),
    and `probe --source <selector>` when no source it selects can be scanned
    (one whose directory is gone stays a warning).
- `CLI-284` Under `--json` the sources CLI-283 leaves out are in the document
  too, each as the `{"kind", "message"}` object of the CLI-181 envelope. In
  `recall --json` it is the `error` member of the source's entry, whose installed
  items carry no `orphaned` flag. `probe --json` and `recall --tree --json` have
  no entry per source, so they carry a top-level `errors` array whose objects add
  `source`. Neither member is present when every source was scanned.
- `CLI-287` A stdout or stderr whose reader is gone (`mind recall | head -1`)
  does not end a command. What the pipe does not take is dropped, a change is
  carried through, and the exit code is the one the command would have had.
- `CLI-294` Any other failure to write stdout (a full disk) does not stop a
  command partway either: a change is carried through. The command then prints
  the error on stderr, with or without `--json`, and exits 1 where it would have
  exited 0, so output that is cut short is never taken for a complete one.

## hooks

- `CLI-194` `mind hooks run <target>` runs a melded source's hooks -- or a
  named item's hooks -- on demand, outside the meld/learn/forget/upgrade flows, so a
  user can run hooks they earlier skipped (HOOK-21/22/72/83), re-run a hook whose
  effect was later lost (a deleted build output or side effect), or re-run an install
  or uninstall whose prior run failed transiently. Every hook it runs goes through the
  same disclosure and consent prompt as an automatic run (HOOK-100); it never runs a
  hook more silently than meld/learn would, and a required hook's failure or abort is a
  non-zero exit (HOOK-53). `<target>` is a source ref (the source's own hooks,
  HOOK-101) or an item ref `<source>#<item>` (that item's hooks, HOOK-102); a ref that
  matches several sources or items runs each in turn.
- `CLI-195` `mind hooks run` selects the lifecycle event with `--event
  <install|update|uninstall|build|items>` (default `install`). `install`, `update`
  (HOOK-126), and `uninstall` are valid
  for a source or an item target; `build` is valid only for an item target (a source
  has no build hook, HOOK-103), and `items` only for a source target (HOOK-196).
  For a source install or update run, only *pending* hooks
  run by default (HOOK-55, HOOK-124); `--force` also re-runs hooks already recorded at
  the current commit (HOOK-101). `--accept-hooks` applies as it does to the automatic flows
  (HOOK-23/74/150, CLI-250).
- `CLI-228` `mind hooks run --rerun` is a visible alias for `--force` (CLI-195):
  same flag, same field, just a name that reads as "re-run recorded hooks"
  rather than the borrowed `meld --force` clobber sense. Both spellings are
  interchangeable in `--help` and on the command line. `-f` is its short form, as
  for every other `--force`.
- `CLI-196` `mind hooks list <target>` lists the hooks in effect for a source
  and its installed items -- each hook's event, required/optional flag,
  command, and, for a recorded source install or update hook, whether it is
  pending and the commit it last ran at -- without running anything
  (HOOK-104). It is the read-only companion to `hooks run` and the detail
  behind the `recall --sources` hook marker (HOOK-58). Under `--json` it
  answers with a document instead of this text listing (CLI-220).
- `CLI-220` `mind hooks list --json` answers with one JSON document instead of
  the CLI-196 text listing, no part of which is written to stderr:

  ```json
  {
    "schema": 1,
    "action": "hooks-list",
    "target": "<target as typed>",
    "sources": [
      {
        "source": "<source name>",
        "hooks": [
          {"event": "install|update|uninstall|items", "required": true,
           "command": "<run>", "status": "<CLI-196 status text>",
           "policy": "accepted|forbidden"}
        ],
        "items": [
          {"item": "<kind:name>", "hooks": [
            {"event": "install|update|uninstall|build", "required": true,
             "command": "<run>", "policy": "accepted|forbidden"}
          ]}
        ]
      }
    ],
    "items": [
      {"item": "<kind:name>", "source": "<source name>", "hooks": ["..."]}
    ]
  }
  ```

  `sources` is populated when `<target>` resolved as a source (HOOK-104's source
  branch, possibly several under a glob); the top-level `items` is populated
  instead when it resolved as an item ref, one entry per matched item, each
  carrying its own `source`. The two are mutually exclusive (a target resolves
  one way or the other, CLI-194) and whichever is empty is omitted rather than
  serialized as `[]`. That elision applies ONLY to the top-level
  `sources`/`items` pair: a nested `hooks` or `items` array is always present,
  empty when the source declares no hooks or has no installed items with hooks.
  `status` is present for a source's install and update hooks (it mirrors the
  text mode's pending/last-ran report, HOOK-55, HOOK-124) and its `items` hooks
  (HOOK-196); an uninstall hook and every item-level hook carry no `status`. A
  source hook that a consumer's override replaces has the status `replaced by
  --install-hook` and carries the override's command as `replaced_by`
  (HOOK-206). A matched source that could not be read is named in a top-level
  `errors` array (HOOK-204). A source's nested installed items are objects (an
  `item` name plus its own `hooks` array), not bare strings, so a later addition
  (e.g. a per-item install/uninstall disclosure record) has somewhere to go
  without a breaking shape change. Any hook entry, source or item, also carries
  `last`, its newest hook history record (HOOK-168), when the history holds one,
  and `policy` when the managed policy accepts or forbids the hook (POL-77,
  POL-78). The text listing ends such a hook's line with `(accepted by the
  managed policy)` or `(forbidden by the managed policy)`.
- `CLI-253` `mind hooks history [target] [--failed] [--limit N]` prints recent
  hook results from the hook history (HOOK-167), oldest first, one line each:
  time, outcome, event, target, label (a source hook's only, since an item
  hook's label is its event), the exit status for a hook that ran,
  the commit, and the verb, plus an indented `log:` line for a saved log.
  `target` is a source filter or `<source>#<item>` ref as for `hooks list`
  (CLI-194), but matched against the recorded identities, so it also finds a
  source that is no longer melded. As for `hooks run` (HOOK-105), a target
  equal to a recorded source identity is that source even when it contains
  `#` (an item-link instance), and a `source:` prefix forces the source
  reading. `--failed` keeps only `failed` results (the same as `--outcome
  failed`); the other filters are CLI-254, and `--show` prints each result's
  saved output (HOOK-169).
  `--limit N` keeps the newest N after filtering. Under `--json` it answers
  `{"schema": 1, "action": "hooks-history", "target": "...", "records":
  [...]}` (`target` omitted when none was given), each record the HOOK-160
  object. It only reads, so it takes the shared lock (STO-41).
- `CLI-254` `hooks history` also filters by `--outcome <list>` (any of `ok`,
  `failed`, `skipped`, `declined`, `aborted`, `forbidden`, `interrupted`, comma-separated),
  `--event <list>` (`install`, `update`, `uninstall`, `build`, `items`), and `--since
  <when>`: a duration (`30m`, `2h`, `7d`, counted back from now) or a UTC date
  or time (`2026-10-28`, `2026-10-28T14:00`, `2026-10-28T14:00:00Z`) that
  keeps records at or after it. Any other `--since` value, including a date
  or time with a field out of range (month 13, day 32, hour 24, minute or
  second 60), is a `bad-history-since` error. Filters combine with AND; within one list,
  values combine with OR, and `--failed` adds `failed` to the `--outcome`
  list.
- `CLI-222` `mind hooks run --json` on a successful run (no `MindError`)
  answers with a count-based result rather than nothing:

  ```json
  {
    "schema": 1,
    "action": "hooks-run",
    "target": "<target as typed>",
    "event": "install|update|uninstall|build|items",
    "existed": 0,
    "ran": 0,
    "skipped": 0
  }
  ```

  `existed`/`ran`/`skipped` are the HOOK-107/HOOK-108 tally, accumulated
  across every matched source or item: how many hooks for the selected event
  were considered, how many actually ran, and how many were skipped
  specifically for want of consent. A run with nothing to do (no hooks
  declared, or every install hook already recorded at the current commit)
  still answers with the document, all three counts zero, rather than
  silence. `--event build`'s tally is always zero (HOOK-103's transactional
  reinstall reports success or failure, not a hook-by-hook count). `skipped`
  counts ONLY skips for want of consent, so it is `0` in every printed success
  document: an interactive decline is the user's own choice and is not a
  consent failure (it reports `existed: 1, ran: 0, skipped: 0`), while a
  non-TTY run that could consent to nothing is the HOOK-107 error path below.
  The three counts therefore need not sum to `existed`. On the
  HOOK-107 failure path (`MindError::HooksNotRun`) no success document is
  printed; the CLI-181 error envelope is the one document (CLI-217).

## recall

- `CLI-70` `recall` (no argument, alias: `status`) is a status view of everything `mind` manages:
  each melded source, with its catalog items nested beneath it. It shows both
  installed and not-yet-installed items, so a single `recall` answers "what is
  melded, and what is installed". The `--kind` / `--source` filters narrow the
  items shown (CLI-83).
- `CLI-71` `recall <item>` shows one installed item's detail: description, source,
  commit, hash, store path, and link path(s). The ref is matched against the
  manifest by effective name, honoring a `kind:` prefix and an `owner/repo#`
  source qualifier; an ambiguous bare name is `AmbiguousItem` and one matching
  none is `NotInstalled`.
- `CLI-72` `recall --sources` narrows the status view to the source list only,
  without the nested items: each source's name, url, and description, and in
  brackets its short commit, pin (CLI-278), auto-update level (AUP-11),
  namespace, install-hook token (HOOK-58), manifest origin and plugin version
  (MKT-10), home (HOME-11), and lobe (LOBE-9), each only when it has one.
- `CLI-303` `recall --sources <filter>`, or `--sources --source <filter>`, lists
  only the sources the filter matches: exactly, by trailing suffix, or by glob,
  as `sync <source>` does (CLI-231). Given both, a source must match both. A
  filter that matches no source is the CLI-292 note, and an empty list says that
  no sources match. `--json` is narrowed the same way.
- `CLI-73` `recall --json` emits the data as JSON on stdout instead of the table:
  the default view emits the sources each with their nested items (carrying the
  installed flag and, when installed, the commit); a lookup emits the single item
  as one object, its fields beside `schema` (CLI-270); `--sources` emits the
  source list. Array
  outputs (default view, `--sources`) are wrapped in the envelope introduced by
  CLI-167. An empty registry emits `{"schema": 1, "items": []}`.
- `CLI-312` A source's entry in `recall --json`, with or without `--sources`,
  has the source's namespace under `namespace`, null when it has none.
  `sources.json` keeps it under `alias` (STO-106), and its `as_alias` is not
  shown: `name` has it as the `@<alias>` suffix (STO-58).
- `CLI-317` `recall --json`, in all three forms, leaves out what `mind` records
  for its own use: a source's `install_hooks`, `items_hooks`,
  `profile_snapshot`, and `whole_snapshot`, and an item's `install_hooks`.
  `hooks list --json` has the hooks.
- `CLI-313` `recall <item> --json` has the item's store copy under `store` as an
  absolute path, in whichever home it is, as `forget --dry-run` and `unmeld
  --dry-run` do. `manifest.json` keeps it relative for the default home.
- `CLI-314` The `commit` of a source without one (HOOK-208), and of an item
  installed from it, is null in `recall --json`, in all three forms. The text
  output shows `-`; `unsynced` is for a source that has a commit to fetch.
- `CLI-74` In the default status view, each item line marks its install state
  inline: an installed item shows that it is installed and its short commit; a
  not-installed item is marked available. Items are grouped under their source, so
  the source a given item comes from is unambiguous.
- `CLI-276` The status view lists installed items whose source is not melded
  (`unmeld --keep-items`, CLI-22) after the melded sources, grouped under the
  source name each records, with a header that says the source is not melded and
  names `mind prune`. With no source melded they follow the CLI-187 line. Under
  `--json` each such source is an entry with `"melded": false`, a null `url`,
  `commit`, and `namespace`, and its items marked `"orphaned": true`; a melded
  source's entry has no `melded` field. `--kind` and `--source` filter them as
  they do other items.
- `CLI-75` The status view marks an installed item out of date exactly when
  `upgrade` would act on it (LIFE-11): its current source-content hash differs from
  the hash recorded at install (LIFE-15), its effective name changed (a
  namespace change), or its store copy is gone (CLI-271). The marker is independent of the source commit: a commit that
  advanced without changing an item's content or effective name does NOT mark that
  item, because `upgrade` would report it up to date and the marker must stay
  actionable -- it appears only when `mind upgrade` will change the item. This still
  surfaces drift for a melded local directory (no upstream commit to advance) and
  for a real checkout whose source files were edited in place (commit unchanged,
  content not). The marker points to `mind upgrade` and matches `introspect`'s
  `drifted` finding (CLI-90) and `upgrade`'s pending condition (LIFE-11). It applies
  to `recall` (the default status view and a single-item lookup, CLI-70/71/74) and
  the `probe` non-interactive listing (CLI-80, CLI-81). The listings have a
  renamed item under its new name, and the marker names the one it is installed
  as, which `forget` and `recall <item>` take.
- `CLI-319` With `--json`, an installed item that is out of date (CLI-75) has
  `"outdated": true` in `recall`, `recall <item>`, and `probe`. In the two
  listings, one that the next `upgrade` renames also has `installed_as`, the
  `kind:name` key it is installed under, since the listing has it under the new
  name. An item that is up to date, or whose source could not be scanned, has
  neither.

## probe

`probe` launches the interactive TUI by default (tui.md, TUI-1). The IDs below
define the non-interactive catalog listing, which `probe` prints instead when
`--no-tui` or `--json` is given or stdout is not a TTY (TUI-2).

- `CLI-80` `probe [query]` lists available catalog items (effective name, source,
  one-line description), filtered to those whose effective name contains `query`.
  An empty query lists everything.
- `CLI-81` `probe` marks installed items with a leading `*` and shows each item's
  short content hash.
- `CLI-82` List outputs (`probe`, `recall`) left-align columns padded to the
  widest value in each column, so rows stay aligned regardless of item-name
  length.
- `CLI-83` `probe` and `recall` accept `--kind
  <skill|agent|rule|command|workflow|tool|resource>` and `--source <selector>`
  filters that narrow the listing, composing with `probe`'s substring query. For
  `recall` they apply to the installed-items listing, not to a single-item
  lookup (use a `kind:` / `owner/repo#` ref there); passing them with `--tree`
  or a single item, or `--kind` with `--sources`, prints a note that they are
  ignored. `--source` with `--sources` is CLI-303.
- `CLI-84` `probe --json` emits the rows on stdout instead of the table, wrapped
  in the envelope introduced by CLI-167; each row carries the installed flag,
  kind, effective name, source, content hash, and description.
- `CLI-85` `probe`'s query matches an item whose effective name *or* description
  contains the query, case-insensitively. This supersedes the name-only matching
  of CLI-80 so an item is found by what it does, not only by its name. The
  `--kind` / `--source` filters (CLI-83) still compose with the query.
- `CLI-86` The `probe` / `recall` `--source <selector>` filter (CLI-83) accepts a
  glob (`*`, `?`, `[`), matched against each source's `host/owner/repo` identity
  and its trailing-suffix forms as a plain string (so `*` spans `/`), mirroring
  `unmeld`'s source glob (CLI-28). `--source '*agents'` narrows the listing to
  items from every source whose identity matches. A non-glob value keeps the
  exact/unambiguous-suffix match. Unlike `unmeld`, a multi-source match is the
  normal, non-error case for a filter: every matching source's items are shown,
  with no confirmation. A glob matching no source yields an empty listing, as any
  fully-excluding filter does. The non-interactive `probe` applies the source
  filter before scanning catalogs, so a scan failure in an excluded source
  does not affect the listing. `recall` does too.
- `CLI-292` A `probe` or `recall` listing with nothing in it says so and exits
  zero: `no items match '<query>'`, `no items match the filters` (`--kind`,
  `--source`), or that the melded sources offer no items. A `--source` that
  matches no source is a note on stderr, also under `--json`, with the text of
  the `SourceNotFound` error (CLI-291).

## review

`review` is the author-side counterpart to `introspect`: it validates a source
*before* it is published or melded, surfacing the problems that would otherwise
only appear at meld or install time. It is read-only and installs nothing.

- `CLI-130` `review <target>` validates a source for publishing. `<target>` is a
  local path, a repo spec (the forms accepted by `meld`, CLI-11; cloned to a temp
  area for the check), or the selector of an already-melded source (matched like
  `unmeld`, CLI-20). A melded source is reviewed as it is registered: with its
  scan roots, and only the item (LNK-7) or the plugin (MKT-19, MKT-27) it is.
- `CLI-214` Between the registry-selector match and repo-spec parsing, `review`
  checks whether `<target>` names an EXISTING directory (resolved against the
  cwd) and, if so, reviews it as that local path regardless of what the string
  would otherwise parse as. This closes a disagreement with `init-source`
  (which takes a bare `PATH` and always treats it as a directory): without
  this check, a two-segment relative path like `skills/greet` parses as
  `owner/repo` (`meld`'s repo-spec grammar recognizes only `/abs/path`,
  `./rel/path`, `../rel/path`, or `file://` as local) and `review`
  shallow-clones it from `github.com` -- a surprise network call for a
  directory the user meant literally. `review` is read-only, so taking this
  branch persists nothing. When `<target>` ALSO parses as a valid remote repo
  spec, `review` prints a note naming which reading it took and the exact
  command to force the remote one instead (`mind review github:<target>`).
  `parse_spec` itself is NOT changed to prefer an existing directory
  globally: `meld` persists an identity and a clone path from it, and a repo
  whose name happens to match a local directory must not silently change
  meaning depending on the caller's cwd (contrast CLI-215, which only warns).
- `CLI-215` `parse_spec`'s bare `owner/repo` / `github:owner/repo` branch
  prints a stderr note, before any clone, when the given spec ALSO names an
  existing directory relative to the cwd, pointing at the `./` form that would
  mean the directory instead (e.g. `mind meld skills/greet` warns and then
  still melds `github.com/skills/greet`, naming `./skills/greet` as the
  local-path alternative). This does not change which reading `parse_spec`
  takes; it is advisory only, so a script relying on the remote reading is
  unaffected, while an interactive user gets a chance to notice the ambiguity
  before the clone runs. `MindError::InvalidRepoSpec`'s message also names the
  local-path forms it previously omitted (`/abs/path`, `./rel/path`,
  `../rel/path`, `file:///abs/path`), matching what `mind review --help` (and
  now CLI-214) already document as accepted.
- `CLI-216` The CLI-215 note is printed at most ONCE per ambiguous spec, by the
  parse that DECIDES which reading gets cloned. A caller that parses a spec to
  answer a question rather than to act on it uses the non-printing
  `parse_spec_quiet`: deriving a registry identity (`instance_name`, the
  already-registered guards, the clone-failure arms that name the entry that
  just failed, the install walks over an already-melded chain), classifying an
  entry (the DSC-93 predicate), or building a different note about a reading
  already taken. The note is about which reading a clone is ABOUT to take, so
  from those sites it is at best a duplicate and at worst a contradiction.
  The motivating case is `review`, which emits at most one note about how it
  read its target: when it takes the CLI-214 local-directory reading, its own
  note (naming that reading and the `mind review github:<target>` escape) is the
  only one, because CLI-215 would tell the user to write `./<target>` to get the
  local reading, which is the reading `review` just took. The same rule bounds
  `meld`: melding a shadowing spec (`mind meld skills/greet` where
  `./skills/greet` exists) notes it exactly once even though the dispatcher, the
  verb, and the recursion each parse it, and a curated `[discover].sources`
  entry that shadows a directory in the CONSUMER's cwd is noted once by the
  recursion that clones it, not again by each identity lookup along the way.
  This is a discipline at the call sites rather than a special case inside
  `parse_spec`, so the parse on the path that really is about to clone a remote
  still notes the ambiguity exactly as CLI-215 requires.
- `CLI-26` `review` with no `<target>` (or an explicit `.`/`./`) validates the
  current directory, so a maintainer can `mind review` in their repo. It is the
  read-only counterpart to `init-source` (init-source.md). `--policy` is the
  separate policy-validation mode and takes no current-directory default.
- `CLI-131` `review` reports, for the source and per item: `mind.toml` parse and
  schema errors (DSC-30, DSC-31), items whose frontmatter yields no description
  (DSC-20), `{{ns:}}` tokens whose referent is not a real sibling (which would be
  `BadReference` at install), and unguarded prose references to siblings under the
  effective prefix (the meld-time heuristic, CLI-14).
- `CLI-288` `review` reports a source that offers no items as an advisory
  `no-items` finding. It names the convention paths, or the `mind.toml` inventory
  when that is authoritative (DSC-30) and matches nothing. A source that lists
  other sources, or that has a plugin or marketplace manifest, is not reported
  (as CLI-205), nor is one whose items were each dropped for a reason of its own
  (CLI-295).
- `CLI-295` `review` reports each item the scan does not offer although the
  source ships or declares it (an unsafe name, DSC-96; an unreadable item
  manifest, DSC-98; a declared path that is not the item, DSC-108, DSC-129; a
  plugin's component path with no component, a component key with a map it cannot
  have, or a `plugin.json` that does not load, MKT-26; an invalid marketplace
  entry, MKT-29) as a hard `item-not-offered` finding, in place of the warning
  other verbs print. A `[discover]` `include` pattern that matches no item is an
  advisory `empty-glob` finding, which says what a glob of that kind matches.
- `CLI-132` `review`'s exit status: a hard error (malformed `mind.toml`, an unknown
  item kind, a conflicting `[source]` pin, or an unresolved `{{ns:}}` / path token
  in a markdown item file) exits 4 (CLI-308); advisory findings only (unguarded
  references, missing descriptions, hardcoded paths, bare tool references, and an
  unresolved `{{ns:}}` / path token in a non-markdown item file) exit zero. It
  changes nothing on disk in either case, except under `--fix` (CLI-138). An
  unresolved `{{ns:}}` token is hard only in a file install expands
  (`namespace::expands_tokens`, NS-53): a markdown file, a workflow's own `.js`
  (workflows.md WF-25, WF-27), or a file an item's `expand:` list names
  (NS-57, CLI-226). The identical unresolved token in any other item file (a
  script, data) is dead text that cannot break an install and is downgraded to
  advisory, mirroring the path-token treatment (CLI-135).
- `CLI-286` `review` reports each symlink in an item's tree, or an item that is
  one, as a hard `item-symlink` finding naming the item and the path in the
  source, since it fails the install (LIFE-42). An entry the item's `ignore`
  excludes is not reported.
- `CLI-133` `review --namespace <prefix>` evaluates the source under a prospective
  namespace, so token expansion and the unguarded-reference scan are checked as
  they would install under that prefix. With no flag each item is checked under
  the prefix `meld` without one gives it: the source's own `[source].namespace`, a
  plugin's name (MKT-5, MKT-13), or none. The scan reports only a name the prefix
  changes, so not an agent's (NS-42).
- `CLI-134` Supplying both `<target>` and `--policy` to `review` is a usage
  error: clap rejects the combination before any logic runs, exits non-zero, and
  prints a conflict diagnostic to stderr. So is `--policy` with `--namespace` or
  `--fix`, which are for a source.
- `CLI-135` `review` validates an item's path-reference tokens the same way it
  validates `{{ns:}}` (CLI-131): a `{{self}}` / `{{tools:name}}` / `{{path:ref}}`
  token whose referent does not resolve in this source (a `{{tools:}}` naming a
  non-tool or a tool with no entrypoint, a `{{path:}}` miss or cross-kind
  ambiguity) is a hard `bad-reference` finding, which would be a `BadReference` at
  install (tooling.md, TOOL-11/12), in a file install expands
  (`namespace::expands_tokens`, NS-53): a markdown file, a workflow's own `.js`
  (workflows.md WF-25), or an `expand:`-listed file (NS-57, CLI-226). The
  identical unresolved token in any other item file (a script, data) is only an
  advisory `bad-reference` finding, never hard: install never expands any token
  there either, so it is dead text that cannot break an install, matching how
  Check 9 (CLI-136) and Check 11 (CLI-139) already treat such a file. Every bad
  token is reported, not just the first.
- `CLI-290` A `review` finding about a token or a path in an item's text names the
  file, relative to the item, when that is not the item's main file (its
  `SKILL.md` or `TOOL.md`, or the one file it consists of):
  `skill:scan: resources/run.py: ...`. So does the `BadReference` that stops an
  install.
- `CLI-136` `review` reports, as an advisory `hardcoded-path` finding, an item
  file that hardcodes a mind install path that a path token should replace. It
  recognizes the three install layouts (`.mind/store/<kind>/...`, the agent-home
  `.claude/<kinddir>/...`, and `.agents/<kinddir>/...`) under any home-root
  spelling: a leading `~`, `$HOME`, `${HOME}`, or an absolute `/home/<user>` or
  `/Users/<user>` path. When the path maps confidently to a token (the item's
  own dir -> `{{self}}`, a sibling tool's entrypoint -> `{{tools:name}}`,
  another sibling -> `{{path:kind:name}}`) the finding names the suggested
  token. A path that names no item is not a finding: the harness's own files
  (`~/.claude/settings.json`), a whole kind directory (`~/.claude/skills/`), and
  one with a pattern or placeholder for the name (`~/.mind/store/**`,
  `~/.claude/skills/<name>/`). The same path is reported once per file. The item
  name in the path may carry the source's own prefix (`jk:review`, the installed
  name), and punctuation ending the sentence (`.`, `:`, `!`, `?`) is not part of
  the path. The message reflects what the path resolves to at runtime (CLI-145).
  Advisory, not hard: `--fix` rewrites the confidently-mapped ones, but only in
  a markdown file (CLI-138, NS-54); the identical finding in a non-markdown file
  is reported and left unrewritten. It is non-prescriptive about resources an
  item bundles: keeping a helper in the item's own directory, or having an
  install hook place it at a fixed location and referencing it there, are
  equally valid; the advisory points out only that a literal mind install path
  is fragile, not that tokens are required. (CLI-146 adds the install-hook-safe
  note to the message.)
- `CLI-137` `review` reports, as an advisory `bare-tool-reference` finding, a
  sibling tool named in an item's prose without a token. Unlike the unguarded
  sibling-reference scan (CLI-131), which only matters under a prefix, a bare tool
  reference is flagged regardless of prefix, since a tool item is reached by a path
  token, never by name. Non-prescriptive: a source need not adopt the `tool` kind
  at all. Bundling the helper with the item, or installing it to a well-known
  location via an install hook and calling it there, are equally valid; the
  advisory only flags a `tool` item named by bare name where a token would be
  needed. (CLI-146 adds the install-hook-safe note to the message.)
- `CLI-138` `review --fix` rewrites the source in place and is the sole
  exception to `review` being read-only (CLI-132). It applies only to a
  local-path target; a registry selector or a repo spec (whose clone is a
  discarded temp) refuses `--fix` and changes nothing. For each markdown item
  file (NS-53, NS-54) it rewrites confidently recognized hardcoded install paths
  into the matching token (CLI-136), un-wraps misplaced `{{ns:}}` tokens
  (CLI-139) back to the bare name, and templatizes bare sibling names into
  `{{ns:}}` (the `init-source --template` transform, INIT-5; an item's own name
  in its own text is left alone, NS-21, and so is a name only a tool or resource
  has, CLI-192), then reports each file it changed. A non-markdown item file is
  never rewritten, even one whose tokens do expand (a workflow's own `.js`,
  WF-25): the rewrite gate stays on the markdown-extension test alone, not on
  whether a token there would actually expand (NS-54). A finding there is still
  reported by the CLI-135..139 checks, which scan every text file regardless of
  extension; it is just left unrewritten.
- `CLI-139` `review` flags a misplaced `{{ns:}}` token -- one in a non-prose
  context (NS-24) where name-substitution is wrong. A token inside a fenced code
  block, an inline code span, or adjacent to a path separator is an advisory
  `misplaced-reference` (a name token belongs in prose; code and paths use the
  path tokens, tooling.md). A token in the frontmatter `name:` field is a hard
  `misplaced-reference`: an item must not namespace its own name. This is the dual
  of the unguarded-reference scan (CLI-131): one finds a bare name that should be
  a token, the other a token that should be a bare word. The finding is reported
  in any text file, markdown or not, but `--fix` only un-wraps it in a markdown
  file (CLI-138, NS-54); in any other file the misplaced token is left as
  written. For a file that does not expand, it never expanded there either
  (NS-53); for a workflow's `.js`, which does expand (WF-25), `--fix` still
  leaves it alone, because the rewrite passes match sibling names as words and a
  workflow file is code (WF-27).
- `CLI-223` `review` reports, as an advisory `inert-token` finding, every
  `{{...}}` token found in a non-markdown item file, regardless of whether the
  token would resolve. The exceptions are the two files a token does reach
  outside markdown: one on an item's NS-57 `expand:` list, and a `workflow`
  item's own file (workflows.md, WF-25, WF-27). Outside those, no token family
  expands outside markdown (NS-53), so a
  token there never reaches install either way, and one that would resolve if
  the file were markdown (e.g. a `{{tools:name}}` naming a real sibling tool,
  in a bundled `.sh`) is otherwise silently left literal and breaks at
  runtime -- CLI-135 only flags an unresolved one, and CLI-139 only covers
  `{{ns:}}`, so a resolvable path/self token in a non-markdown file was
  previously unreported by either. The finding names the file and the
  token(s), states that tokens expand in markdown only, and names the three
  remedies: move the reference into markdown prose, have the script
  self-locate, or list the file in the item's `expand:` frontmatter to expand
  it there (NS-57). "Markdown only" is the message's shorthand for the full
  rule (a token expands when the file has a markdown extension, or the item
  is of the `workflow` kind, or the file is on the item's `expand:` list) and
  stays accurate where it is read: the two non-markdown files a token does
  reach are exempt from this check above, so every file that draws the finding
  really is one where only a markdown extension would have expanded it. Never
  hard, and `--fix` never rewrites the file (CLI-138,
  NS-54). A token this generic net
  would otherwise re-report is excluded when another check already reported
  the same span for the same file, so a single broken or dead reference draws
  one finding, not two or three: every `{{ns:...}}` token in a non-markdown
  file is excluded (CLI-139's `misplaced-reference` unconditionally covers all
  of them there, whether or not they resolve, which also subsumes what
  CLI-135's downgraded `bad-reference` would report, since that is always an
  `{{ns:}}` token too), and the one path token (`{{tools:}}`/`{{path:}}`/
  `{{self}}`) CLI-135 reported as `bad-reference` for the file, if any, is
  excluded as well. A resolvable path/self token that no other check mentions
  -- the case this finding exists for -- is unaffected and still reported.
- `CLI-226` A file listed in an item's `expand:` frontmatter (NS-57) is treated
  as markdown by every `review` token check: its tokens do expand at install, so
  no `inert-token` finding (CLI-223) is raised for it, an unresolved token in it
  is a hard `bad-reference` (CLI-135) rather than the downgraded dead-text
  advisory a non-markdown file gets, and a `{{ns:}}` in it is not `misplaced`
  (CLI-139). An `expand:` entry naming a file the item does not ship is itself a
  hard `bad-expand` finding, matching the install-time `BadReference` (NS-57), so
  `review` catches a typo before a meld does. `--fix` still never rewrites a
  non-markdown file, `expand:`-listed or not (NS-54).
- `CLI-144` `review` reports, as an advisory `duplicate-tooling` finding, a
  non-markdown helper file whose contents are byte-identical across two or more
  items. The finding names the file and the items that carry it and notes the
  duplicate COULD be shared once as a `tool` referenced by a path token
  (`{{tools:name}}` / `{{path:}}`), while stating that keeping the per-item copies
  is equally valid: a source that namespaces its items and deliberately silos each
  helper with the skill that uses it is not doing anything wrong, and adopting a
  tool means buying into mind's token references. The message is non-prescriptive
  (it presents both as acceptable), not a defect to fix. Markdown is excluded (it
  is prose, not tooling) and empty files are ignored. Advisory only, and `--fix`
  never touches it: adopting a shared tool is an opt-in structural change the
  author re-references deliberately.
- `CLI-145` The `hardcoded-path` advisory (CLI-136) classifies the reference by
  what it resolves to at runtime, because the cases differ in severity. An item
  that hardcodes its OWN resources (the `{{self}}` case) or a sibling `tool` works
  as written but assumes one location, and the token generalizes it (fragile, not
  broken): a path through an agent home breaks once a prefix renames the item or
  a second home is configured, and a store path (`~/.mind/store/...`) once a
  prefix renames it or `MIND_HOME` names another directory. A tool's path
  through an agent home is broken regardless of prefix: a tool is store-only and
  never linked there (tooling.md TOOL-3), so the hardcoded location does not
  exist. Any other hardcoded item path is reached by a token, not an install
  path. The advisory's message states which of these cases it is.
- `CLI-146` The `hardcoded-path` (CLI-136) and `bare-tool-reference` (CLI-137)
  advisory messages note that a location the source's own install hook populates
  is safe: when a `[[hooks]]` step installs the resource or
  tool to that path, referencing it there is intentional, not a defect. The
  findings stay advisory and are still emitted regardless of prefix (CLI-137), so
  the maintainer keeps the visibility, but the message no longer reads as a flaw
  for a source that deliberately installs to a fixed location. The `{{self}}`
  self-resource case (CLI-145), which a hook does not populate, keeps its
  fragile-not-broken wording.
- `CLI-190` `review` reports, as an advisory `unshipped-tooling` finding, a
  `tool` whose entrypoint resolves in the author's working tree only through a
  file git does not track, so the tool ships without that file and
  `{{tools:name}}` references to it break on a clone/remote meld though they
  resolve locally. It checks the resolved entrypoint script and, when present,
  the tool's `TOOL.md` (which declares the `bin`), and names each untracked
  file. It applies only to a local working-tree target that is a git repository:
  a remote/clone target already contains only what ships, so the discrepancy
  cannot arise there (a missing entrypoint is a `missing-file`, CLI-304, or, for
  a tool that declares no `bin`, a `bad-reference`, CLI-135), and a non-repo
  local dir cannot be assessed for shippability. A tool with a per-item build
  hook (HOOK-70) is skipped -- its entrypoint is generated in staging, so its
  absence from git is intentional. Advisory, and `--fix` never touches it:
  committing the file or adding a build hook is the author's decision. This is
  the working-tree counterpart of the install-time entrypoint `BadReference`
  (tooling.md TOOL-17), caught before a push rather than at a consumer's meld.
- `CLI-191` `review` extends the `unshipped-tooling` advisory (CLI-190) to any
  item's bundled files, not just a tool's entrypoint: a file addressed by a
  `{{self}}/...`, `{{path:[kind:]name}}/...`, or `{{resources:name}}/...`
  reference (TOOL-10, TOOL-11, RES-10) that is present in the author's working
  tree but git does not track is flagged, because the whole item directory is
  copied on a local meld (picking up the gitignored file) while a clone contains
  only tracked files, so the reference resolves locally and breaks on a remote
  meld. It names the untracked file and the token that addresses it. A token
  with no `/`-path remainder addresses the item directory itself, not a specific
  file, and is not checked. Local working-tree git target only and `--fix` never
  touches it, exactly as CLI-190. A file that does not exist at all is CLI-304's
  finding, not this one.
- `CLI-266` The path remainder of a reference that CLI-191 and CLI-304 check is
  used only when it is relative and has no `..` component; any other remainder
  is not resolved, so prose in a reviewed source cannot make `review` report
  whether an arbitrary file on the machine exists. For the same reason CLI-304
  follows no symlink on the way. The remainder ends before a `#section`. One
  with a pattern or a placeholder in it (`*.sh`, `<name>.sh`, `$NAME`) names no
  one file and is not resolved either.
- `CLI-304` `review` reports, as an advisory `missing-file` finding, a path that
  names nothing once installed: the remainder of a `{{self}}/...`,
  `{{path:[kind:]name}}/...`, or `{{resources:name}}/...` reference (CLI-266), in
  a file whose tokens expand (TOOL-19), that is neither a file nor a directory of
  the item it points into, and a tool's declared `bin` (TOOL-5) that the tool
  does not have. The install does not fail on either, since a reference is
  resolved to its item only. Each path is reported once per item. Nothing is
  reported where an install step can make the file: the item it points into has a
  `build` (HOOK-70) or install hook (HOOK-81), or the source has an install hook
  (HOOK-50), nor for a path the item ignores (IGN-11). It applies to every
  target, local or not.
- `CLI-316` `mind` does not fetch submodules: a clone it makes has an empty
  directory for each, so an item in one is not offered, and an item that holds
  one installs without its files. `review` reports each such item as an advisory
  `submodule` finding that names the submodule. A nested repository added to the
  index without a `.gitmodules` entry is the same to a clone, and is reported the
  same. A submodule the item ignores (IGN-11) is not. Local working-tree git
  target only, as CLI-190.
- `CLI-268` Every `git` child `mind` runs has `core.fsmonitor` turned off, so a
  local working tree given to `review` (or any repo `mind` runs git in) cannot
  make a read-only call such as `ls-files` run a command named in that repo's
  own `.git/config`. The override is passed as a `GIT_CONFIG_COUNT` entry
  appended after any the environment already sets (git 2.31 or later).
- `CLI-269` When `mind` reads `core.sshCommand` / `ssh.variant` for a `git`
  child with no working tree (a clone), it reads only the system and global
  config, so a repository in the shared temp dir it runs that read from cannot
  supply the ssh command a non-interactive clone is given.
- `CLI-272` Every `git` child `mind` runs gets `LANGUAGE=en`, so git's messages
  are untranslated whatever the user's locale. `mind` recognizes an
  authentication failure (DSC-68, CLI-177), a proxy failure (CLI-178), and a
  suppressed prompt (PRG-6) by that text. The other locale variables are left
  alone.
- `CLI-282` Every `git` child and every hook `mind` runs acts on the directory it
  runs in, not on the repository `mind` was started from: `GIT_DIR`,
  `GIT_WORK_TREE`, `GIT_INDEX_FILE`, and the other variables that name one
  repository (`git rev-parse --local-env-vars`, less the `GIT_CONFIG_*` settings)
  are not passed on. Git exports them to its own hooks, so `mind upgrade` in a
  `post-merge` hook would otherwise write to the user's repository.
- `CLI-192` `review` reports, as an advisory `ns-tool-reference` finding, a
  `{{ns:name}}` reference (namespacing.md) whose only matching siblings are
  store-only, a `tool` or a `resource` (reached by `{{resources:name}}`,
  RES-10). A tool is store-only (tooling.md TOOL-3), reached by `{{tools:name}}`
  for its entrypoint or `{{path:tool:name}}` for its directory; its bare name is
  not a runnable path and is never linked into an agent home, so a `{{ns:tool}}`
  expands to a name that resolves to nothing at runtime -- the silent failure
  mode of a `{{tools:}}` mistyped or "fixed" into a `{{ns:}}`. It fires only
  when the name matches no sibling of another kind, so a genuine
  skill/agent/rule reference that merely shares a name with a tool is not
  flagged. It applies to any target (a wrong-token content smell, not a
  shippability check).
- `CLI-193` `review` reports, as an advisory `unshipped-tooling` finding, an
  authoritative `mind.toml` (one declaring `[[items]]` or `[discover]` globs, so it
  turns off convention scanning) that git does not track. A linked local source
  reads even an untracked/gitignored `mind.toml` live (CLI-27), so its declared
  inventory, prefix, and bins apply to the author's working tree yet are absent
  from a clone, which falls back to convention discovery or a different item set --
  the source-wide form of the working-tree-vs-clone discrepancy. A metadata-only
  `[source]` block changes no discovery and is not flagged. Local working-tree git
  target only.
- `CLI-237` `review` reports, as an advisory `command-content` finding, a
  `command` item whose frontmatter declares `allowed-tools` or whose body
  contains a `!` bash-execution directive -- the one item payload the
  harness executes with no `mind` hook at all. This is disclosure only:
  `mind` still neither reads nor validates a command's frontmatter or body
  (spec/commands.md CMD-3), and the finding does not gate, block, or refuse
  the meld. Whether to add a consent prompt at install time for a command
  carrying `allowed-tools` is a separate, deliberately deferred design
  decision, not something this advisory implements. The command file is read
  through the same size-capped path (DSC-91) every metadata read in the
  codebase uses, since `review` runs against an untrusted, not-yet-melded
  source; an over-cap file is a hard `metadata-too-large` finding rather than
  a silently skipped disclosure. The `workflow` kind has its own analogous
  set of four `review` codes, each covered in [workflows.md](workflows.md):
  `workflow-content` (WF-53), the unconditional disclosure counterpart of
  `command-content` above, since `mind` neither reads nor validates a
  workflow's body either; `workflow-unloadable` (WF-30), a file the harness
  would skip; `workflow-name` (WF-24), a `meta.name` diverging from the
  installed name; and `workflow-name-collision` (WF-29), two workflows
  answering to one harness name. All four are disclosure only, like
  `command-content`.
- `CLI-238` The `item-hook` advisory (HOOK-85) states whether each hook is
  required or optional, reusing the same `required`/`optional` composition
  as the source-hook `install-hook` advisory above it (Check 6). Without
  this, an optional item hook read identically to a required one on a
  surface whose entire job is pre-install disclosure.
- `CLI-239` `meld <url> --kind <agent|rule|command>` and `learn <url> --kind
  <...>` declare what an item link's file is (item-link.md LNK-21), for a file
  that does not sit under a conventional `agents/`, `rules/`, or `commands/`
  directory and carries no frontmatter `kind:`. The flag applies to an item
  link only: passing it with a plain repo spec is an error naming the link
  forms, since nothing else about a meld is kind-scoped. The value is recorded
  on the instance (STO-81) and reused by every later scan (LNK-22).
- `CLI-219` `mind review --json` (either mode: a `<target>` source, or
  `--policy <path>`) answers with one JSON document instead of the CLI-131/132
  text findings:

  ```json
  {
    "schema": 1,
    "action": "review",
    "outcome": "clean|advisory|failed",
    "hard": [{"kind": "<slug>", "message": "<text>"}],
    "advisory": [{"kind": "<slug>", "message": "<text>"}],
    "fixed": ["<path>"]
  }
  ```

  `outcome` is `"clean"` when both `hard` and `advisory` are empty,
  `"advisory"` when only `advisory` findings exist, and `"failed"` when any
  hard finding is present (the last value appears only inside the CLI-221
  `details` member, never in a printed success document); `kind` is the same
  machine-stable finding tag the text mode prints in `error [kind]: ...` /
  `advisory [kind]: ...` (e.g. `bad-reference`, `missing-description`). `fixed`
  lists the files `--fix` rewrote (CLI-138), empty otherwise. When any hard
  finding is present, `review` still exits 4 (CLI-132 is unconditional):
  the document above is not printed as a success envelope in that case, but
  recorded and folded into the CLI-181 error envelope's `details` member
  (CLI-221) instead, so a machine caller sees exactly what failed without
  scraping stderr's `error [kind]: message` lines. The envelope's own `kind`
  (CLI-182) is the fixed slug `review-failed` (`MindError::ReviewFailed`), so
  a machine caller can branch on the failure before even looking at
  `details`. `review --policy`'s document
  uses the same shape (`hard`/`advisory` only; `fixed` is always empty, since
  `--policy` has no `--fix` mode).

## introspect

- `CLI-90` `introspect` reports: sources with no clone or never synced, installed
  items whose links are missing, items no longer present upstream, items whose
  namespace changed, and items whose source content drifted. It reports a clean
  summary when there are no issues. A working tree whose `.git` file points to
  a valid Git directory counts as present. A linked source (CLI-27) has no clone,
  so its directory need not be a repository.
- `CLI-91` `introspect --fix` repairs what it can without changing versions: it
  recreates missing link(s) for installed items from their file registry
  (re-linking the existing store copy). If the store copy itself is gone the link
  is left reported, not recreated (CLI-271). A recorded link outside every lobe recovery
  trusts (LIFE-61) is not recreated either (HARN-31; one in the lobe its item
  recorded is named in a warning), so a doctored
  manifest cannot have `--fix` plant a link at an arbitrary path. Drifted or
  renamed items are still left to `upgrade`.
- `CLI-92` `introspect --json` emits the findings as JSON on stdout: an object
  with an `issues` array (each carrying a stable `kind` tag, a `target`, and a
  `message`) plus the source and item counts. An empty `issues` array means clean.
  The exit status is 0 with issues too, as with `curate` (CUR-14): the report is
  the result.
- `CLI-189` The `introspect --json` output includes a top-level `"schema": 1`
  field, matching the envelope version used by other `--json` verbs (CLI-167).
  The full shape is `{"schema": 1, "issues": [...], "sources": N, "items": N}`
  where `sources` and `items` are integer counts, not arrays. This field is
  additive; existing consumers keying on `issues`, `sources`, or `items` are
  unaffected.
- `CLI-300` A link `introspect --fix` cannot recreate does not stop it: the link
  stays a `missing-link` issue, whose message gives the reason, and the other
  repairs are made. When a check does fail, what was repaired before it is
  recorded. Under `--json`, `repaired` is an array with one line for each repair,
  absent when there was none.
- `CLI-301` An installed item whose files in the source cannot be read is an
  `unreadable-upstream` issue.
- `CLI-210` A source `introspect` cannot scan (its clone is missing, or scanning
  it otherwise fails, e.g. an item-link instance whose linked path vanished) does
  not abort the run: `introspect` scans each source independently, reports the
  failure as a `source-scan-failed` issue naming the source, and completes with
  the findings computed from the sources that DID scan successfully (CLI-90/92).
  A missing clone is one issue, `no-clone`, and a linked source whose directory
  is gone (CLI-212) is one `source-scan-failed`. Any other verb that needs a
  missing clone fails with `NoClone`, which names `mind sync`.
- `CLI-293` A clone that git cannot use (its `.git` is gone, or lacks `HEAD`,
  `objects`, or `refs`) is treated as a missing one: `introspect` reports it as
  `no-clone`, and `sync` and `upgrade` clone the source again. What is left of the
  old one is removed once the new one is there, and kept when the clone fails. A
  linked source's directory is the user's and is never replaced.
- `CLI-271` An installed item whose store copy is gone (deleted by hand, or lost)
  is broken although its links still exist: they dangle. `introspect` reports it
  as a `missing-store` issue, with or without `--fix`. `upgrade` treats it as
  pending and reinstalls it even when nothing changed upstream, printing `store
  missing, to be reinstalled` for it; a pass that does only that is headed `N
  items to restore:`. Each out-of-date marker (CLI-75, TUI-63) covers it, and
  `learn` of such an item changes nothing but names the `upgrade` command on
  stderr. When the source no longer offers the item there is nothing to
  reinstall it from, so `introspect` names `mind forget` instead. Only an absent
  path counts. A store copy whose contents were edited is not detected: hashes
  compare source with source (LIFE-15).
- `CLI-277` `introspect` tells apart the causes of an installed item that no
  source offers. An item its melded source no longer ships is `removed-upstream`,
  and one whose source is not melded (`unmeld --keep-items`) is
  `source-not-melded`; both messages name `mind prune`. An item of a source that
  could not be scanned gets neither, since nothing says it was dropped: the
  source's `source-scan-failed` issue (CLI-210) covers it.
- `CLI-278` `recall` and `recall --sources` show what a source is pinned to in
  its bracket, after the commit: `tag <name>`, `branch <name>`, `pinned` for a
  commit, or a release and its range (VER-90). A source that follows the default
  branch shows only the commit.
- `CLI-279` A warning that ends with an error (a source `upgrade` could not
  check or fetch, a source left in its mind home, a breaking release that could not
  be taken, hooks `unmeld` could not read), and an `introspect` finding that does
  (`source-scan-failed`, `profiles-not-expanded`), keeps the error's line breaks, each line
  sanitized (CLI-186), so a TOML error's caret stays under the text it points at.
  A remedy after it is on its own line.
- `CLI-280` A clone's remote is named `origin` whatever the user's
  `clone.defaultRemoteName` says, since every later fetch names it. The setting
  is overridden the way CLI-268 overrides `core.fsmonitor`.

## evolve

`evolve` upgrades the `mind` executable itself (distinct from `upgrade`, which
upgrades installed items, and `sync`, which refreshes sources). It makes its own
HTTPS requests, with no `curl` or `wget` on `PATH`, and resolves the same
release artifacts as the install script and the Homebrew formula.

- `CLI-140` `evolve` compares the running version against the latest published
  release. With nothing newer it reports up to date and changes nothing. With a
  newer release it replaces the running executable in place with the release binary
  for the current platform. The target passed to `decision()` is not a plain
  dotted-numeric string: it is the release tag `evolve` resolved (the latest
  `releases/latest` tag, or an explicit `--to`), validated by
  `mindfile::is_plausible_release_tag` -- not `is_plausible_version`, which still
  governs `min-mind-version` and policy version pins (STO-76) -- before
  `decision()` ever sees it, so it may itself carry a semver prerelease/build
  suffix: `evolve --to 1.2.3-rc1` is accepted. A prerelease running version (a
  version string carrying a `-suffix`, e.g. `0.23.1-dev` or the dotted
  `1.0.0-rc.2` -- this repo's own releases never carry one, but a fork's or
  packager's build might) is treated as strictly below a release target of the
  same numeric version: `evolve` on a `0.23.1-dev` build offers the `0.23.1`
  release rather than reporting up to date, and an explicit `--to 0.23.1` onto
  its own base is an update, not a no-op. This tie-break requires the target to
  NOT itself be a prerelease (the `!is_prerelease(target)` guard at
  `decision()`'s numeric-tie branch): a target that is itself a prerelease is
  excluded from the tie-break and falls through to the ordinary numeric
  comparison instead, rather than being offered as an update onto another
  prerelease at the same numeric version.
  The numeric comparison strips the `-suffix` from the WHOLE version string
  before splitting on `.` (not per dotted component), so a dotted prerelease
  like `1.0.0-rc.2` parses as `[1, 0, 0]` and ties with `1.0.0` in both
  directions, rather than a per-component strip mis-parsing it as `[1, 0, 0,
  2]` (reading numerically ABOVE the release it should tie with, which would
  report up to date instead of offering the update). A numerically newer
  prerelease (`0.24.0-dev` vs release `0.23.1`) is unaffected: see `CLI-147`,
  which governs the opposite direction (an explicit `--to` strictly below the
  running version) and would otherwise read as the wrong case for a newer
  prerelease build.
- `CLI-141` Unless `--yes` is given, `evolve` prompts `[y/N]` (default No, a bare
  Enter or EOF declines, CLI-258) before replacing the binary, mirroring `upgrade` (CLI-60). `--check`
  reports the latest available version and whether an update is pending, then exits
  without downloading or replacing anything.
- `CLI-142` The release artifact is selected exactly as the install script and the
  Homebrew formula select it (`mind-<version>-<target>.tar.gz` from the GitHub
  release for the running platform), so every install path resolves the same
  binary. A platform with no published artifact is an error and nothing is changed.
- `CLI-143` The replacement is atomic: the new binary is downloaded and verified,
  then swapped for the running executable, so any failure leaves the existing
  binary intact. `evolve` replaces whatever binary it runs from, except a
  Homebrew-managed one (CLI-243). A target path that is not writable is
  `TargetNotWritable` and nothing is changed.
- `CLI-147` `evolve` never downgrades the binary. When `--to V` is given
  explicitly and V is strictly below the running version, `evolve` exits 0 without
  downloading anything and reports that the pinned version is below the running
  version (e.g. "pinned 0.1.0 is below the running 0.3.0; not downgrading"). This
  is distinct from the "up to date" message, which applies when V equals the running
  version or when no `--to` is given and the running version is already current.
  `--check` surfaces the same message. Under `--json`, the outcome is
  `"not-downgrading"` rather than `"up-to-date"`, so callers can distinguish the
  two cases.
- `CLI-229` `evolve`'s pin-a-version flag is `--to <VERSION>`. On every other
  verb `--version`/`-V` prints the running `mind` version and exits; `evolve`
  takes neither, so its original `--version <VERSION>` spelling is refused
  (CLI-281) instead of printing a version and changing nothing.
- `CLI-243` `evolve` refuses to replace a Homebrew-managed binary: one whose
  canonicalized path (so the `<prefix>/bin/mind` symlink resolves) has a
  `Cellar` component. Replacing it would leave brew's record of the installed
  version stale, so the update belongs to `brew upgrade`. The refusal is
  `HomebrewManaged` (kind `homebrew-managed`), names the resolved path and
  `brew upgrade mind`, and happens before any network call. `evolve --check`
  is not refused: it reports as usual and, in human mode when an update is
  available, adds a note pointing at `brew upgrade mind`. Other package
  managers are not detected.

## config

- `CLI-110` `config show` creates the config if absent (STO-15), then prints the
  config file path and its key/value pairs (`lobes`, with the default shown when
  unset). It also notes when `MIND_AGENT_HOMES` is set and overrides `lobes`.
- `CLI-111` `config lobes list` lists the configured agent homes, or the default
  home when none are configured. `target` was formerly a visible alias of `lobes`;
  as of CLI-172 it is removed and `config target` is a usage error.
- `CLI-318` With `--json`, each entry of `lobes` in `config show` and `config
  lobes list` is an object with the lobe's `path` and `kinds` (HARN-1), which is
  null for a lobe without the filter. `config.toml` has such a lobe as a string.
- `CLI-112` `config lobes add <path>` appends an agent home to `config.toml`,
  creating the file if needed; adding one already present is a no-op.
- `CLI-113` `config lobes remove <path>` drops a configured agent home; a path
  that is not configured is an error (`UnknownLobe`). Removing the last one leaves
  the default home in effect (STO-14), and a note says so.
- `CLI-311` An empty path given to `config lobes add`, `config lobes remove`,
  `link-project`, or `review` is a usage error (exit 2). It is what an unset
  shell variable gives, and is not read as the current directory.

`config lobes add` also accepts `--preset <name>` to add a non-Claude harness
home with its canonical path and `kinds` filter in one step, and `config lobes
detect` scans the machine for known harness directories and offers to add the
matching presets (opt-in; nothing is added without confirmation). Both are
covered by HARN-4 and HARN-5; see harness-lobes.md for the preset names, paths,
and per-harness `kinds` defaults.

- `CLI-198` `link-project [dir] [--preset <name>] [--subdir <rel>] [--snapshot]
  [--force]` is a shorthand for `config lobes add` aimed at a project directory.
  `dir` defaults to cwd; `--preset` defaults to `devin` (HARN-24). It is subject to the
  same HARN-7 backfill contract and the same HARN-9 claude_home preservation as
  `config lobes add`. For a managed add, gitignore guidance is printed (the skills
  dir contains symlinks into `~/.mind/store`). `--snapshot` writes frozen real-file
  copies instead of registering a lobe (HARN-12). The command takes the exclusive
  lock (STO-41).
- `CLI-199` `config lobes add` is extended with three new optional flags: `--subdir
  <REL>` (the lobe path is `base/<REL>`, `kinds = [skill]`; conflicts with
  `--preset`), `--snapshot` (write frozen copies, no config entry; HARN-12), and
  `--force` (overwrite a colliding target in snapshot mode). `--preset` no longer
  conflicts with the positional base path: `config lobes add <dir> --preset
  devin` resolves the lobe as `<dir>/.devin`. `config lobes remove` gains
  `--snapshot` (convert symlinks to frozen copies before dropping the config entry;
  HARN-12) and `--unlink` (remove them; HARN-30).

## completions / man

- `CLI-120` `completions <shell>` writes a shell completion script for the named
  shell (bash, zsh, fish, elvish, powershell) to stdout, generated from the
  command tree.
- `CLI-121` `man` writes the roff man pages for `mind` to stdout, generated
  from the command tree: the top-level page followed by one page per visible
  subcommand (`mind-meld(1)`, `mind-learn(1)`, ...), so the top-level page's
  SUBCOMMANDS cross-references resolve within the same output rather than
  dangling. Hidden subcommands get no page.

## Prompts

Status: done. Every fixed-choice prompt (`src/prompt.rs`) behaves the same
way. Before these rules an unrecognized reply took a fallback that varied by
prompt (a hook prompt skipped, a `[Y/n]` confirmation proceeded, a `[y/N]`
confirmation declined), and EOF declined everywhere. HOOK-20, HOOK-52,
HOOK-109, CLI-60, CLI-141, CLI-247, CUR-9, DEP-31, and LIFE-45 point here.

- `CLI-257` A fixed-choice prompt accepts only its listed replies (trimmed, any
  case, with `yes`/`no` accepted for `y`/`n`) and a bare Enter, which takes the
  prompt's default. Any other reply is rejected: `mind` names the valid replies
  and asks again until it gets one. This covers every confirmation (`[Y/n]`,
  `[y/N]`, CLI-23, CLI-42, CLI-60, CLI-141, CUR-9, DEP-31, the breaking-release
  and lobe-detection confirmations), the overwrite prompt (CLI-247), the hook
  prompts (HOOK-20, HOOK-52, HOOK-72, HOOK-83), and the unified install prompt
  (HOOK-181, HOOK-186). Free-text prompts (the namespace prefix, CLI-24; a
  collision rename; the profile picker, PROF-13) accept any text and are out of
  scope.
- `CLI-258` EOF at a fixed-choice prompt takes the prompt's default, exactly as
  a bare Enter does: the user ran the command, so the intent is to run it
  fully. A `[Y/n]` prompt proceeds and a `[y/N]` prompt declines.
- `CLI-259` A fixed-choice prompt is shown only on a TTY (HOOK-109's test).
  Without one, a run that would prompt does not proceed unless `--yes` (or
  `--accept-hooks`, for a hook) answers it. Where a verb already defines a
  non-TTY fallback, that fallback stands: hooks are skipped (HOOK-22), and
  `curate` reports its plan (CUR-9). Everywhere
  else the run refuses with `ConfirmationRequired`, as `forget` (CLI-42) and
  `evolve` (CLI-141) do. This covers `meld` (CLI-306), every `unmeld` (CLI-260), a text-mode
  `upgrade` (CLI-60), and a `learn` that pulls in dependencies (DEP-31), which used to read stdin without
  a TTY and decline on EOF. So CLI-258's EOF rule is only ever reached on a
  TTY, and a piped command never applies changes nobody was shown.

## Output and global flags

- `CLI-150` `--json`, `--yes`, and `--ascii` are global flags accepted before or
  after the verb. They apply uniformly to every command: the parser resolves them
  at the top level so no verb needs to declare them individually, and a flag given
  in any position (e.g. `mind --json recall` or `mind recall --json`) is
  equivalent.

- `CLI-151` The color/Unicode capability gate is ON when ALL of the following hold:
  stdout is a TTY; the locale is UTF-8 (the first of `LC_ALL`, `LC_CTYPE`, `LANG`
  that is set contains the substring `UTF-8` or `utf8`, case-insensitively); the
  environment variable `NO_COLOR` is unset; the `--json` flag is not in
  effect; and the `--ascii` flag is not in effect. An unset locale (none of the
  three variables is set) is treated as non-UTF-8. When the gate is OFF, all output
  is plain ASCII with no ANSI escape sequences. (`NO_COLOR` set to an empty string
  still forces the gate OFF, same as any other value: see CLI-154.)

- `CLI-152` When the capability gate (CLI-151) is ON, output uses ANSI color and
  Unicode glyphs with these semantics: green = installed / ok; yellow = warning /
  drift / removed-upstream / installed-but-stale; red = error; dim = available /
  inactive. When the gate
  is OFF, output uses a plain-ASCII fallback for every glyph and no color escapes.
  The ASCII fallback replaces each glyph with a visually equivalent ASCII character
  or short string (e.g. `+` for installed, `^` for installed-but-stale, `!` for
  warning, `x` for error, `-` for available), so all information is preserved
  without terminal support.

- `CLI-153` Every mutating verb (`meld`, `learn`, `forget`, `prune`, `sync`, `upgrade`,
  `unmeld`, `absorb`, `config lobes add`/`remove`, and `link-project`) emits one
  JSON result object on stdout under `--json` and writes nothing else there. Its
  stable fields are:

  ```json
  {
    "schema":  1,
    "action":  "<verb>",
    "target":  "<what the verb acted on>",
    "outcome": "<token>"
  }
  ```

  `action` is the CLI verb (e.g. `"learn"`, `"forget"`, `"meld"`), with hyphens
  for a verb of two words (`"auto-update-run"`); `config lobes add`/`remove` and
  `link-project` report `"lobe-add"`/`"lobe-remove"`.

  `target` is the item ref, source ref, or filter the verb was given, and `"*"`
  for a run that takes one and got none (`sync`, `upgrade`, `prune`, `forget
  --dropped`, `forget --unmanaged`). An `upgrade` given both an item and
  `--source` has the item. A verb that acts on one source names its full
  identity: `meld`, an `unmeld` that matched one source (CLI-299), and `learn
  --profile`. `learn <url>` has the `<identity>#*` it installs, and a lobe verb
  the lobe's path.

  `outcome` is a short token for what the verb did:

  | action | outcomes |
  |--------|----------|
  | `meld` | `melded`; `already-melded` when the source was registered already; `aborted` when the user aborted at an install-hook prompt and nothing was registered |
  | `learn` | `installed`; `up-to-date` (installed already); `no-op` (every selected item is of a source the policy does not allow, POL-76) |
  | `forget` | `removed`; `no-op` (`--dropped` with nothing dropped, CLI-245, or `--profile` with a profile that is not enabled); `disabled` (`--profile`, PROF-25) |
  | `prune` | `removed`; `no-op` with nothing to remove (CLI-261) |
  | `unmeld` | `removed`; `unlinked` (`--keep-items`); `aborted` when the user aborted at an uninstall-hook prompt and the source stays melded (`count` is the items already removed) |
  | `sync` | `synced`; `no-op` when no source is melded |
  | `upgrade` | `upgraded`; `renamed`; `pruned` when it only removed items (LIFE-58); `up-to-date`; `incomplete` when nothing is pending but a source could not be checked (CLI-211) |
  | `absorb` | `absorbed` |
  | `lobe-add` | `added`; `snapshot` (`--snapshot`, HARN-14); `no-op` when the lobe was configured already or there was nothing to copy |
  | `lobe-remove` | `removed`; `detached` (`--snapshot`, HARN-14); `unlinked` (`--unlink`, HARN-30) |

  With `--dry-run`, `learn`, `forget`, `prune`, `unmeld`, and `upgrade` have the
  outcome `dry-run`, and the `target` of the real run.

  A verb MAY add extra fields where it genuinely returns more data (for example,
  `learn` MAY include an `"installed"` array listing the effective names of all
  items installed in that call, including dependency-closure items, and
  `forget`, `prune`, `upgrade`, and `sync --upgrade` include a `"removed"` array
  of the keys they removed, omitted when they removed none). The read-only verbs
  (`recall`, `probe`, `introspect`) keep their own shapes (CLI-73, CLI-84,
  CLI-92). See ABS-11 for `absorb`'s extra field, CUR-13 for `curate`, and
  AUP-13 and AUP-20 for `auto-update run` and `config auto-update`. `hooks
  run` is a mutating verb too (HOOK-101/HOOK-103), but its result is a
  count-based tally rather than an `action`/`target`/`outcome` object; see
  CLI-222 for its distinct shape.

- `CLI-217` Under `--json`, stdout carries exactly one JSON document and nothing
  else, and that document answers the verb the user INVOKED. Two failure modes
  are ruled out, and both are enforced structurally rather than by a rule each
  call site has to remember:

  1. *Anything that is not the document.* An advisory note (`note: lobe '...' is
     unreachable`, `note: skipped install hook ...`), a warning about a step that
     failed without stopping the verb (HARN-17's unlinkable backfill target), a
     progress line (`running install hook '...' for ...`), and the output of a
     hook mind ran on the source's behalf all belong on stderr while `--json` is
     in effect. Printed ahead of the JSON they leave stdout holding prose
     followed by an object, which no longer parses; a hook's output is the worst
     case, since it is arbitrary text chosen by the source author and could
     otherwise forge a result envelope. Mechanically, a verb covered by this
     statement runs with the process's stdout pointed at stderr for its whole
     duration, so no `println!` on any path -- and no child process that inherits
     stdout -- can reach stdout at all. Notes are not dropped: they stay visible
     on stderr. `render::note` / `render::warn` remain the way to write a line
     that belongs on stdout in text mode (byte for byte what a `println!` would
     have written) and on stderr under `--json`.
  2. *A second document.* A verb that performs another verb's work internally
     (`meld` and `sync` installing items through `learn`, `sync --upgrade`
     running the upgrade pass) must fold that outcome into its own CLI-153
     object rather than letting the inner verb emit one: `mind meld <repo>
     --json` answers with a `meld` object whose `installed` array names what the
     install step did, `mind sync --json` with one `sync` object covering the
     POL-58 provisioning pass and the `--upgrade` pass, never N+1 objects. This
     holds on the already-melded (re-meld) branch as well as the fresh one, and
     a re-meld that installs nothing still answers with its object rather than
     with silence -- a CLI-153 mutating verb always tells a machine caller what
     happened. On failure the CLI-181 error envelope REPLACES whatever a verb
     recorded before failing, so stdout is one document either way.

  The statement binds the verbs that answer `--json` with a document. It does
  not apply where another statement makes stdout a different product: `dump`
  writes TOML (DUMP-9), `completions` and `man` write their script and roff
  page, and `evolve` writes its own document from `commands/evolve.rs` on a path
  that never goes through this module. `init-source` defines no JSON output at
  all, so it prints its human text on stdout in every mode. CLI-218 states the
  exclusion list this paragraph draws from as a closed boundary rather than an
  enumeration; `review` (CLI-219) and `hooks list` (CLI-220) are NOT
  exclusions, and both answer `--json` with a document like every other verb.

- `CLI-218` `--json` is universal: every verb answers it with exactly one JSON
  document on stdout (CLI-217), except a closed, named exclusion list -- the
  boundary is a rule, not an enumeration of what a given release happens to
  implement. The excluded verbs, and why each is excluded: `dump` writes TOML
  by design (DUMP-9); `completions` and `man` print the artifact itself (a
  shell script, a roff page) as their entire output; `evolve` writes its own
  result document from `commands/evolve.rs` rather than through the CLI-153/CLI-217
  machinery (its document IS JSON, just emitted on a separate path); and
  `init-source` is a maintainer scaffolder that edits the target repo in place
  and has no JSON result to offer. Every other verb answers with a document,
  including `review` (CLI-219) and `hooks list` (CLI-220), which for earlier
  releases had none. A verb added later that is neither given a JSON shape nor
  added to this exclusion list is a bug, not a silent gap: the boundary is
  meant to be closed at every point in time, not merely today.

- `CLI-154` `NO_COLOR` being set (to any value, including empty) forces the
  capability gate (CLI-151) OFF regardless of TTY or locale. A non-UTF-8 locale or
  an unset locale also forces the gate OFF even on a TTY. `--ascii` forces the gate
  OFF regardless of `NO_COLOR`, locale, or TTY state. These conditions are
  independent: any one of them alone is sufficient to disable color and Unicode
  glyphs.

- `CLI-155` In the `recall` status view (narrowed with `--source` or not), an
  installed-but-out-of-date item (CLI-75) uses a distinct left-edge marker from
  a current install: the stale glyph (Unicode `↑` in yellow, ASCII `^`) rather
  than the installed glyph (Unicode `✓` in green, ASCII `+`). This marks a third
  state between installed-and-current and not-installed, so the out-of-date
  condition is visible from the marker alone and not only from the trailing
  `(outdated)` text.

- `CLI-162` `--verbose` (short `-v`) is a global flag accepted before or after the
  verb, resolved at the top level like `--json`, `--yes`, and `--ascii` (CLI-150).
  It enables extra advisory output that is otherwise suppressed: the unguarded-
  reference warning emitted during `meld` when a prefix is in effect (CLI-14,
  NS-20). It does not affect the color/Unicode capability gate (CLI-151).

- `CLI-240` `--max-metadata-size <SIZE>` is a global flag accepted before or after
  the verb, resolved at the top level like `--json`, `--yes`, and `--ascii`
  (CLI-150). It sets the ceiling on every source-controlled metadata read for
  that invocation (DSC-103), outranking `MIND_MAX_METADATA_SIZE` and the
  `max-metadata-size` config key (DSC-104). The accepted forms and the refusal
  of an unparseable one are DSC-105. Being global, it applies to every verb that
  reads a source, including the ones that read one without installing anything
  (`review`, `probe`, `recall`, `introspect`).

- `CLI-241` `config show` reports `max-metadata-size` alongside `lobes` and
  `ssh`, as the effective cap rather than the config key's value (DSC-106), so a
  run under a flag or an environment override does not report a number that is
  not in force. `--json` carries it twice: `max_metadata_size` as the rendered
  string a human reads, and `max_metadata_size_bytes` as the byte count a
  consumer compares against, with an unlimited cap rendering as `"unlimited"` /
  `9223372036854775807` (CLI-242).
  It also reports `hook-history` (the effective cap, default 100, HOOK-164),
  `hook-log` (HOOK-165), and `hook-log-keep` (default `all`, HOOK-170).
  These two are also the ones in force: when `--hook-log` or
  `--hook-log-keep` (CLI-252) changes them for the run, the line shows what
  the flags set (`true` for the owned directory, else the absolute
  directory) and a note says so; otherwise it shows the keys as written.

- `CLI-302` `config show` reports `absorb-to` (CLI-171) as written when it is set;
  `--json` carries it as `absorb_to`, `null` when unset.
- `CLI-252` `--hook-log[=DIR]` is a global flag that saves each hook's output
  for that invocation (HOOK-165). Bare, the logs go under
  `~/.mind/hooks/logs` and are pruned with the history (HOOK-166); with a
  directory, which must be attached with `=` so a bare `--hook-log` never
  consumes the next word, they go there and are never pruned (unless that
  directory is inside `~/.mind/hooks/logs`, HOOK-166). A leading `~` is
  expanded to the home directory, since a shell leaves one after `=`
  unexpanded. A relative directory is resolved against the working directory;
  an empty one (`--hook-log=`) is a usage error. It outranks the `hook-log` config
  key. The companion `--hook-log-keep <all|failed>` is HOOK-170.

- `CLI-256` `--no-hook-log` is a global flag that turns output logging off
  for that invocation, whatever the `hook-log` config key says (HOOK-165).
  Given with `--hook-log` or `--hook-log-keep`, it is a usage error.

- `CLI-242` Every integer mind emits in `--json` fits a signed 64-bit integer,
  so a consumer that parses numbers as `i64` never overflows. The one value that
  could exceed it, the unlimited metadata cap (held as `u64::MAX`), is emitted
  as `max_metadata_size_bytes: 9223372036854775807` (`i64::MAX`). The rendered `max_metadata_size` string
  still reads `unlimited`.

- `CLI-163` The short flag `-n` is reserved for `--dry-run` on `learn` (CLI-32),
  which already owned it. As a consequence, `--namespace` on `meld`, `review`, and
  `init-source` moves to short `-N` (uppercase). No other short is assigned to
  `--namespace`; the long form and `-N` are the two accepted spellings.

- `CLI-164` `probe --no-tui` is long-only; its former short `-n` (TUI-3) is removed
  to free `-n` globally (CLI-163). See also TUI-54.

- `CLI-165` `meld --register-only` registers the source without installing its
  items (CLI-23).

- `CLI-166` `unmeld --keep-items` removes the source but leaves its installed
  items in place (CLI-22).

- `CLI-281` A removed flag is a usage error (exit 2) that names the current one
  as a tip. The removed spellings are `meld --link-only` (`--register-only`),
  `unmeld --unlink-only` (`--keep-items`), `meld`/`review --as` (`--namespace`),
  `meld --follow-branch`, `--pin-tag`, and `--pin-ref` (`--pin branch=<name>`,
  `--pin tag=<name>`, `--pin <commit>`), `evolve --version` (`--to`), and
  `--dangerously-skip-install-hook-check`, `--dangerously-skip-hook-check`, and
  `--dangerously-skip-build-hook-check` on every verb (`--accept-hooks`). The
  `probe` TUI's meld input refuses them with the same tip (TUI-77).

- `CLI-167` `probe --json` and `recall --json` (default view, `--sources`, `--tree`)
  wrap their array output in a versioned envelope:

  ```json
  {"schema": 1, "items": [...]}
  ```

  The top-level `"schema"` field is a monotonically increasing integer; readers
  should treat an absent field as `1`. Single-item `recall <item> --json` is one
  object and has no `items` (CLI-270). This supersedes the bare-array form of
  CLI-73 and CLI-84.

- `CLI-270` Every `--json` document is an object with a top-level `"schema": 1`,
  whatever verb wrote it: a result, a listing, a single item (`recall <item>`,
  with or without `--tree`), `config show`, `config lobes list` and `detect`,
  `evolve`, and the CLI-181 error envelope. No document is a bare array. The
  number changes only when a field is removed or changes meaning; an added field
  does not change it, so a reader ignores fields it does not know. The check is in
  the one serializer every document goes through, so a verb added without the
  field fails a debug build.

- `CLI-309` A `--json` value from a fixed set (`action`, `outcome`, a `skipped`
  entry's `reason`, a finding's or an error's `kind`) is lowercase words joined
  by hyphens, e.g. `source-not-allowed`, `auto-update-run`. Field names are joined
  by underscores (`duration_ms`). A debug build checks these values in every
  document, where it checks CLI-270.

- `CLI-168` The mutation result envelope (CLI-153) gains a top-level `"schema": 1`
  field. Existing stable fields (`action`, `target`, `outcome`, and verb-specific
  extras) are unchanged; `"schema"` is additive.

- `CLI-169` `upgrade` fetches each involved source before computing deltas (syncs
  first by default). The sync uses the same per-source resilience as CLI-54:
  individual source failures are reported and skipped; the upgrade pass runs on
  the sources that did succeed. Pass `--no-sync` to skip the fetch and compute
  deltas from the current (potentially stale) clone. `sync --upgrade` (CLI-53)
  stays supported: unlike `upgrade`, it runs all of `sync`, including the DSC-57
  re-walk, and skips the upgrade pass when a fetch fails (CLI-54).

- `CLI-170` `MIND_DEFAULT_LOBE` is the primary environment variable for setting the
  default agent home (lobe). When set, it takes precedence over `CLAUDE_HOME`.
  `CLAUDE_HOME` is kept as a documented legacy fallback: if `MIND_DEFAULT_LOBE` is
  unset, `CLAUDE_HOME` is used; if neither is set, the default is `~/.claude`, or
  the directory `CLAUDE_CONFIG_DIR` names (CLI-307).

- `CLI-307` `CLAUDE_CONFIG_DIR` is Claude Code's own variable for the directory it
  reads in place of `~/.claude`. With neither variable of CLI-170 set, the
  directory it names is the default lobe when `config.toml` names no lobe (it is
  then the one written into a fresh config, STO-15), or names that directory and
  not `~/.claude`. Any other config keeps `~/.claude` as the default, so setting
  the variable for some sessions does not move an existing setup's items;
  `introspect` notes the difference (HARN-35). A config that names no lobe
  (`mind` writes none) has nothing to keep it by: its default is the one of each
  session.

- `CLI-171` The `absorb-to` config key in `~/.mind/config.toml` is the canonical
  (kebab-case) spelling. The underscore form `absorb_to` is accepted as a
  backwards-compatible alias during parsing; new writes always emit `absorb-to`.

- `CLI-172` Visible aliases added: `add` for `meld`, `install` for `learn`,
  `uninstall` for `forget`, `update` for `sync`, `search` for `probe`, `list` for
  `recall`, `doctor` for `introspect`, `self-update` for `evolve`, `reconcile`
  for `curate`. Former aliases `detach` (for `unmeld`) and `target` (for
  `config lobes`) are removed and are now usage errors; `unlearn` (for
  `forget`) and `status` (for `recall`) remain visible.

- `CLI-173` The one-line help for `meld` reflects that melding installs items by
  default (interactive prompt): "Meld with a source repo and install its items."

- `CLI-174` The long help (`--help` body) for `unmeld` leads with: "Unmelds a
  source and uninstalls every item the source installed; use `--keep-items` to keep
  them."

## Exit status

- `CLI-100` A command that completes its work exits 0. Any `MindError` is printed
  to stderr (with its source chain) and exits non-zero.
- `CLI-175` The exit-code contract: 0 for success, 1 for a runtime error
  (`MindError`), and 2 for a usage error (clap parse failure), except the two
  hook codes of CLI-255 and the `review` code of CLI-308. Clap handles code 2
  automatically. `main` takes every other code from `MindError::exit_code`.
- `CLI-255` A run that stops because a hook failed (`hook-failed`, HOOK-30)
  exits 3; one stopped by a Ctrl-C during a hook (`hook-interrupted`,
  HOOK-171) exits 130, the shell's code for SIGINT. A script can tell a hook
  failure from any other error without `--json`. Other hook errors (a user's
  abort, `hook-aborted`; hooks skipped for want of consent, `hooks-not-run`)
  stay at 1.
- `CLI-308` A `review`, of a source or with `--policy`, that reports a hard
  finding (`review-failed`) exits 4, with or without `--json`. One that could not
  check its target (a selector or path that names nothing, a clone that fails, a
  policy file that cannot be read) exits 1 like any other error, so a CI job can
  tell a source with problems from a run that did not happen.
- `CLI-181` Under `--json`, when a `MindError` occurs the process emits a JSON
  error envelope on stdout and exits with the error's code (CLI-175). The
  envelope shape is `{"schema": 1, "error": {"kind": "<slug>", "message":
  "<display-text>"}}`. The `schema` field matches the success-envelope version
  (currently 1). The `message` field is the full `Display` text of the error.
  The error is not also written to stderr, where notes and warnings still go
  (CLI-217). In non-json mode the existing behavior is unchanged: the error
  message and its source chain (without a cause the line above it already
  quotes) are printed to stderr and the process exits 1. In both modes a hook
  failure or interruption, or a `review` finding, exits with its own code
  (CLI-255, CLI-308) instead.
- `CLI-182` The `kind` field in the JSON error envelope (CLI-181) is a stable
  kebab-case slug assigned once per `MindError` variant and never changed. Scripts
  may branch on `kind` to handle specific failures. Example slugs: `ItemNotFound`
  -> `"item-not-found"`, `DigestMismatch` -> `"digest-mismatch"`,
  `SelfUpdatePolicy` -> `"self-update-policy"`, `ReviewFailed` ->
  `"review-failed"` (the `review --json` hard-failure kind, CLI-219). The slug
  set is exhaustive: every variant has exactly one slug.
- `CLI-221` The CLI-181 error envelope carries an optional `details` member when
  the failing verb recorded structured findings before returning its error (a
  hard-finding `review` under `--json`, CLI-219, is the first user). `details`
  is whatever that verb recorded, verbatim; its shape is verb-specific and
  documented at the verb's own JSON-shape entry (e.g. CLI-219), not here.
  Absent entirely -- not `null` -- for the ordinary case of a `MindError` with
  no recorded findings. This gives a machine caller the full structured
  picture on the non-zero exit, not just the CLI-182 `kind` slug and a prose
  `message`.
- `CLI-183` Clap argument-parse failures (exit code 2) are not JSON-enveloped.
  They occur before flag parsing settles and are rendered by clap as plain text
  to stderr. Scripts may treat exit 2 as a usage error without inspecting
  stdout. Only the post-parse `MindError` path (exit 1, or a CLI-255 or CLI-308
  code) emits the envelope.

