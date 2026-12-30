# The `mind.toml` file

A source repo may place a `mind.toml` at its root to declare what it offers and
how `mind` should treat it. It is always optional: a repo with no `mind.toml` is
discovered by [convention](source-layout.md). `mind.toml` is enrichment, never a
gate.

There are four discovery layers, in precedence order:

1. **Convention** (default, no file): the scanner finds
   `skills/<name>/SKILL.md`, `agents/<name>.md`, `rules/<name>.md`,
   `commands/<name>.md`, `workflows/<name>.js`, `tools/<name>/`, and
   `resources/<entry>` (a resource is offered only when an item references it).
2. **Frontmatter** (always read): each item's `description` (and a tool's
   `bin` / `build`) come from the frontmatter it already carries -- except a
   workflow, which has no frontmatter at all; its description and
   `whenToUse` come from its `export const meta` object instead.
3. **Claude plugin manifest** (optional): a `.claude-plugin/plugin.json` or
   `.claude-plugin/marketplace.json` in the repo is read as a discovery input. It
   is authoritative for the items it declares (convention scanning is skipped for
   the paths it covers) but an authoritative `mind.toml` overrides it. See
   [Claude plugins and marketplaces](marketplace.md).
4. **`mind.toml`** (optional): `[source]` metadata is read regardless. Declaring
   `[[items]]` or `[discover]` item globs makes the file **authoritative**:
   convention scanning and the plugin-manifest layer are both turned off and only
   what the file lists is offered.

## When does `mind.toml` take over discovery?

| `mind.toml` contains | convention scan | result |
|----------------------|-----------------|--------|
| nothing / no file | on | items found by convention (or by a `.claude-plugin/` manifest, if present) |
| `[source]` only | on | convention items, plus metadata (namespace, pin, ...) |
| `[discover].sources` only | **on** | convention items, plus a curated chain |
| `[[items]]` | off | exactly the declared items |
| `[discover]` with kind globs | off | exactly the glob matches |

The last two are *authoritative*. A bare `[discover].sources` list (curating
other repos) does **not** turn off convention scanning, so a repo can ship its
own items by convention and curate others at the same time (see
[Regular plus super-source](#regular-plus-super-source)).

When a repo has no authoritative `mind.toml` but does carry a Claude
`.claude-plugin/plugin.json` or `.claude-plugin/marketplace.json`, that manifest
supplies the items instead of convention scanning. An authoritative `mind.toml`
overrides it (and `meld` notes the manifest was ignored). See
[Claude plugins and marketplaces](marketplace.md).

## `[source]` - repo metadata

All keys are optional.

```toml
[source]
description = "James's agent library"   # shown in recall/probe
namespace = "jk"                         # items install as jk:<name>
min-mind-version = "0.5"                 # older mind versions warn before melding
follow-branch = "main"                   # pin: track a branch ...
# pin-tag = "v2"                          # ... or fix to a tag ...
# pin-ref = "a1b2c3d"                     # ... or to an exact commit (pick one)
roots = ["packages"]                     # scan under these dirs, not the repo root
ignore = ["scratch/", "**/*.tmp"]        # exclude from install + hash
# history = "full"                        # clone the whole history, not just the tip
# prune = true                            # upgrade removes the items a new commit dropped
```

- **`namespace`**: every item installs as `<namespace>:<name>`
  (identity, store path, symlink, and ref), except an agent's harness link, which
  stays bare. A consumer's `meld --namespace <ns>` overrides it; `meld --namespace ''`
  removes it. See [namespacing](namespacing.md).
- **`min-mind-version`**: the oldest `mind` the source supports, as a dotted
  numeric version. An older `mind` warns that the source may not work as
  expected and asks before melding it (`meld --yes` carries on; with no
  terminal and no `--yes` the meld is refused). Once melded, other verbs warn
  and carry on. `mind init-source` writes the running version here when it
  creates the file. Run `mind evolve` to update.
- **`follow-branch` / `pin-tag` / `pin-ref` / `pin-version`**: how `sync`
  tracks upstream. `pin-version` takes a release range such as `"^1"`, or
  `"*"` to track every tagged release; an exact
  version (`"=1.2.3"`) reads as its caret (`"^1.2.3"`), since a consumer holds
  one release with `--pin version==1.2.3`. Declare
  at most one; two is an error. A consumer `meld --pin` overrides it (see
  [Pin a source to a version](pinning.md)).
- **`release-tags`**: how the source's release tags are named, a template with
  one `{version}` and literal text around it (`"skills-v{version}"`,
  `"release/{version}"`), or `true` for the default `v{version}` or bare
  `{version}`. The version part must be full semver. A plain meld of a source
  that declares it pins the caret of its highest stable release. See
  [Name your release tags](releasing.md#name-your-release-tags).
- **`yanked`**: release versions (`["1.4.1"]`) a version pin never selects.
  A source already on one stays there until a newer release in its range.
- **`auto-update`**: `true` / `"compatible"` or `"breaking"`, the level you
  ask consumers to let `mind auto-update run` take. It is a request: it sets
  what `meld --auto-update` grants and what a first meld asks, and the
  consumer's choice always wins. See
  [Ask for automatic updates](releasing.md#ask-for-automatic-updates).
- `release-tags`, `yanked`, `pin-version`, and `auto-update` are read from the
  default branch. An older `mind` rejects them, so set `min-mind-version` alongside.
- **`roots`**: convention discovery scans under each listed directory instead of
  the repo root, for a monorepo or subtree layout. Ignored when the file is
  authoritative (`[[items]]`/`[discover]` paths are always repo-root-relative).
- **`flat-skills`**: `true` when the skill directories sit directly under the
  repo root (or each of `roots`), with no `skills/` container. Default `false`.
  See [Skills at the repo root](authoring.md#skills-at-the-repo-root).
- **`ignore`**: glob patterns, relative to each
  item's own path, excluded from both the store copy and the content hash. Needed
  when an item's path holds more than the item, such as a top-level `SKILL.md`
  declared with `path = "."`: without it the store gets the repo's `.git/` and the
  item reads as drifted after every commit. A `[[items]].ignore` replaces this
  list for that item. Version-control directories (`.git`, `.hg`, `.svn`, `.bzr`)
  are excluded with or without a declaration; build output such as `target/` or
  `node_modules/` is not, and must be listed.

  A pattern is matched item-relative, with `/` as the separator: `*` stops at a
  `/`, `**` crosses it, and a pattern with no `/` at all anchors at the ITEM
  ROOT. So `ignore = ["target/"]` excludes only a top-level `target/`, not
  `sub/target/`. To exclude build output at any depth, write `**/target/` and
  `**/node_modules/`. Note that `foo/` removes the directory itself, while
  `foo/**` removes only its contents and leaves an empty `foo/` in the store
  copy. There is no gitignore-style negation: an entry starting with `!` is an
  error. `ignore` is a no-op on an agent, rule, command, or workflow item: the
  item's path is a single file, so there is no path inside it for a pattern to
  match. See
  [spec/ignore.md](https://github.com/jaemk/mind/blob/main/spec/ignore.md).
- **`history`**: `"shallow"` (the default) or `"full"`. `mind` clones every
  source at depth 1, so a large repo melds without downloading its history.
  Set `"full"` when a hook or tool needs the history (e.g. it runs `git log`):
  the next `meld` or `sync` deepens the clone, and it stays complete. An older
  `mind` rejects the key, so set `min-mind-version` alongside. A consumer can
  ask for the same on any source with `mind meld --full-history`.
- **`prune`**: `true` makes `mind upgrade` remove each installed item of the
  source that the commit it upgrades to no longer offers, under the upgrade's
  confirmation. Read from the commit the source is on. Default `false`: a
  dropped item stays installed until the consumer runs `mind prune`. `mind`
  sees only the items it recorded; remove anything else in an update hook. An
  older `mind` rejects the key, so set `min-mind-version` alongside. See
  [Remove the items you drop](releasing.md#remove-the-items-you-drop).
- **`mind-home`**: the mind home to meld the source into, e.g.
  `"~/dev/project/.mind"`. When the consumer lists homes in `MIND_HOMES` or the
  `mind-homes` config key, it must be `~/.mind` or one of them, and any other
  value refuses the meld; with none listed, any directory that is missing,
  empty, or already a mind home is taken and recorded.
  The consumer's `mind meld --home` outranks it. An older `mind` rejects the
  key, so set `min-mind-version` alongside. See
  [Mind homes](configuration.md#mind-homes).
- **`lobe`**: a lobe its items link into in place of the default lobe
  (`~/.claude`), e.g. `"claude"` for `<home>/claude`; a relative path is taken
  against the source's mind home. Other lobes, project lobes included, still
  get links. It may not be a mind home or lie under one's `store`, `sources`,
  or `.tmp`, and when the consumer has extra mind homes set it must lie under
  one of them; any other value refuses the meld. The consumer's `meld --lobe`
  outranks it. Read from the commit the source is on, so `upgrade` moves the
  links when it changes. An older `mind` rejects the key, so set
  `min-mind-version` alongside. See [Source lobes](configuration.md#source-lobes).

## `[[hooks]]` - lifecycle hooks

Zero or more named hooks the maintainer declares. Each runs on the host (gated by
a disclosure prompt) at the bound lifecycle event.

```toml
[[hooks]]
run = "make build"          # the shell command (required)
name = "build tooling"      # label shown in the disclosure (else the command)
optional = false            # required (run/skip/abort) vs optional (run/skip)
event = "install"           # "install" (on meld, default), "update" (on upgrade),
                            # "uninstall" (on unmeld), or "items"

[[hooks]]
run = "make upgrade"        # runs at upgrade INSTEAD of re-running the install hooks
event = "update"

[[hooks]]
run = "make clean"
event = "uninstall"
optional = true

[[hooks]]
run = "make registry"       # runs once per command that changes the installed items
event = "items"
```

An `items` hook is valid only here, never on an item's own hooks. See
[Items hooks](install-hooks.md#items-hooks).

An install hook re-runs whenever the source advances, so write it to be
idempotent; declare an `event = "update"` hook for a step that cannot be. See
[Run setup with hooks](install-hooks.md#update-hooks).

## `[[items]]` - explicit inventory (authoritative)

List items explicitly when convention does not fit (a non-standard layout, export
control, custom link targets). Declaring any `[[items]]` turns off convention
scanning for the source.

```toml
[[items]]
kind = "rule"                    # skill | agent | rule | command | workflow | tool | resource (required)
name = "style"                   # the bare name (required)
path = "guidelines/style.md"     # path relative to the repo root; a dir for skills/tools (required)
link = "rules/house-style.md"    # optional: link target relative to the agent home
description = "House style"       # optional: overrides frontmatter

[[items]]
kind = "tool"
name = "detect"
path = "tools/detect"
bin = "detect.sh"                # tool only: what {{tools:detect}} resolves to
build = "make"                   # tool only: per-item build, run in staging at install
install = "./setup.sh"           # any kind: host side effect run after install
update = "./migrate.sh"          # any kind: replaces `install` on a re-install
uninstall = "./teardown.sh"      # any kind: host cleanup run before removal
ignore = ["scratch/"]            # replaces [source].ignore for this item

# ...or the array form, for multiple, named, or optional item hooks:
[[items.hooks]]
run = "./setup.sh"
name = "Set up"
event = "install"
```

- **`bin`** and **`build`** are valid only on a `tool`; on any other kind they are
  a schema error.
- A **`resource`** entry's `path` names a file or a directory. It takes no
  `link`, `bin`, or `build`, and its `description` comes only from this entry,
  since nothing is read from a resource's content. A declared resource is
  offered whether or not an item references it. See
  [Share data files](resources.md).
- **`install`** / **`update`** / **`uninstall`** are per-item lifecycle hooks
  (valid on any kind), distinct from `build` (which produces the item's content)
  and from the source-level `[[hooks]]`. An item that declares none here can
  declare its own, next to the item: a scoped `mind.toml` in a skill or tool
  directory (`[[hooks]]` only), or the `install:` / `update:` / `uninstall:`
  frontmatter keys in the item's own file. See
  [Run setup with hooks](install-hooks.md#where-an-item-declares-its-hooks). A hook
  runs in the item's store directory for a skill or a tool, and in the shared
  `~/.mind/store/<kind>/` directory for a single-file kind (agent, rule,
  command, workflow), so a relative `./script` only works for a
  directory-backed item. A workflow's hooks can come only from a root
  `[[items]]` entry: a `.js` has no frontmatter, and a single-file kind has no
  directory for a scoped `mind.toml`.
- **`ignore`** on an item REPLACES `[source].ignore` for that item rather than
  adding to it; the built-in VCS-directory set (`.git`, `.hg`, `.svn`, `.bzr`)
  still applies either way. `ignore = []` is the only way to opt one item out of
  a source-wide `[source].ignore` list.

## `[discover]` - glob-based discovery

For odd or monorepo layouts where the items exist but not at the convention paths.
Declaring any kind globs makes the file authoritative.

```toml
[discover]
skills = { include = ["packages/*/skill/SKILL.md"], exclude = ["packages/internal/**"] }
agents = { include = ["agents/**/*.md"] }
rules  = { include = ["rules/*.md"] }
commands = { include = ["commands/**/*.md"] }   # name is the file STEM: a nested match flattens
workflows = { include = ["workflows/**/*.js"] }   # name is the file STEM, as for commands
tools  = { include = ["packages/*/tool"] }   # globs match the tool DIRECTORY
resources = { include = ["assets/*"] }   # each match (file or directory) is one resource
```

Within a kind, `include` globs are matched first, then anything also matched by an
`exclude` glob is dropped. A skill glob ends at `SKILL.md`, and the skill is the
directory that holds it; a glob that names the directory matches nothing. Tool
globs match the tool directory (its `TOOL.md`, if present, supplies metadata), not
an anchor file. A resource glob match keeps its full file name as the resource name
(`assets/logo.svg` is `resource:logo.svg`). `mind review` reports a glob that
matches nothing.

A `[discover].commands` glob names each command by its file stem, so
`commands/frontend/component.md` installs as `component` and is offered as
`/component`, not the `/frontend:component` the harness gives it in the
source repo; two files with the same stem fail the meld (`duplicate-item`). To keep a grouped name or a nested layout, declare the item
with an `[[items]]` entry (`kind`/`name`/`path`, plus a `link` when the
subdirectory itself must be preserved); see [Source layout](source-layout.md).

## `[profiles]` - install profiles

A profile is a named set of a source's items that a consumer can enable at
`meld` or `learn`, like cargo features. Each key is a profile name and each value
is an array of members.

```toml
[profiles]
default = ["basic"]
basic   = ["skill:review", "skill:test", "rule:style"]
full    = ["basic", "agent:*", "skill:deploy"]
all     = ["*"]
```

- **Names** match `[a-z0-9][a-z0-9_-]*` and are at most 64 bytes. Anything else,
  including a name with `:`, is an error.
- **Members** are one of: an item pattern `kind:name` where `name` is a bare name
  or a glob (`agent:*`, `skill:pdf-*`); `"*"` for every item the source offers;
  or the name of another profile, which includes its members. A member splits at
  its first `:`, so `command:frontend:build` is the `command` named
  `frontend:build`. Write bare names; a namespace in effect is applied at install.
- **No cycles.** A profile that includes itself, directly or through others, is
  an error naming the cycle.
- **Misses.** An exact `kind:name` that the source does not offer is an error
  when the profile is expanded. A glob that matches nothing is not, so a source
  can list `agent:*` before it ships an agent.
- **`default`** names the profile enabled when the consumer names none and does
  not opt out. A plain `meld` then offers the `default` expansion instead of
  every item, without asking which profiles to enable. If `[profiles]` has no
  `default`, the profiles are opt-in: an interactive `meld` asks which to
  enable, and an empty answer offers to install everything, as `--yes` does.
- **Root file only.** Profiles are read from the repo's root `mind.toml`. A
  scoped item `mind.toml` that declares `[profiles]` is an error.
- **Not authoritative.** `[profiles]` is metadata like `[source]`: it does not
  turn off convention scanning, and a profile can only select items the source
  already offers.

Consumers pick profiles with `meld --profile`, `learn --profile`, and
`forget --profile` (see [Install profiles](choosing-items.md#install-profiles)).

## `[discover].sources` - curated super-source

A repo can list other repos to meld, acting as a curated registry. Melding it
recursively melds each listed source (skipping any already registered; cycles
terminate). Each nested source is registered independently and tracks its own
upstream commit. `mind dump` generates exactly this shape of `mind.toml` from
your installed state, so you can author a super-source automatically rather than
by hand (see [dump](dump.md)).

```toml
[discover]
sources = [
  { source = "owner/repo" },                        # melded, items left available
  { source = "github:foo/bar", namespace = "fb" },   # imposed namespace (like meld --namespace)
  { source = "owner/recommended", install = true }, # offered for install on meld
]
```

The equivalent table-array form is also valid. A file uses one form or the
other; TOML does not allow both:

```toml
[[discover.sources]]
source = "owner/recommended"
install = true
```

- **`source`**: any repo spec `meld` accepts (`owner/repo`, a host-qualified
  spec, or a local path). A relative path (`../sibling`) is taken from the
  directory of this `mind.toml`, and `~/repo` from the home directory of whoever
  melds it.
- **`namespace`**: impose a namespace on that nested source.
- **`install`** (default `false`): when `true`, melding the super-source offers
  that nested source's items for install (the same preview-and-prompt as the
  top-level source), instead of leaving them registered but not installed.
- **`install-items`**: a list of `kind:name` refs, in bare names, selecting only a
  subset of the nested source's items to offer for install, e.g.
  `install-items = ["skill:review", "agent:dev"]`. `install = true` and a
  non-empty `install-items` are mutually exclusive (declaring both is an error).
  The empty-list form (`install-items = []`) is never used in practice; that case
  is `install = false`.
  A name without a kind selects the items of every kind with that name. Globs are
  not expanded here (`install-items = ["skill:*"]` fails at meld), unlike the
  consumer-side `meld --learn <NAME|GLOB>`, which does accept globs and matches
  an item's bare or effective name (see [Choose what to install](choosing-items.md#install-items-by-name-or-pattern)).
- **`profiles`** and **`default-profile`**: install directive for the nested
  source's [profiles](#profiles---install-profiles). `profiles = ["full"]`
  enables those profiles, and `default-profile = false` leaves `default` out, as
  `meld --profile` and `--no-default-profile` do. `profiles` with `install = true`
  is an error; with `install-items` it installs the union. An `install = true`
  entry whose nested source declares `default` offers the `default` expansion. A
  profile name the nested source does not declare is an error at meld.
- **`kind`**: `"agent"`, `"rule"`, or `"command"` -- declares what an [item
  link](item-links.md)'s linked file is, the
  curator-side form of `meld --kind`. Only valid when `source` is itself an
  item link (a deep `tree`/`blob` URL); on an ordinary `source` it is an
  error (`link-kind-mismatch`). Without it, the kind comes from the file's
  containing directory (`agents/`, `rules/`, `commands/`), then from the
  file's own frontmatter `kind:`. `workflow` is not a valid item-link kind,
  since a file link takes `.md` files only.
- **`mind-home`**: the [mind home](configuration.md#mind-homes) to meld that
  source into, as `meld --home` does. It must be one the consumer allows.
- **`on-auth-failure`**: what to do when cloning that source fails
  authentication, for a private repo not every consumer can read:

  ```toml
  [[discover.sources]]
  source = "owner/private-repo"
  on-auth-failure = { action = "skip", message = "Ask #platform for access" }
  ```

  `action = "skip"` warns, prints the optional `message`, and melds the rest.
  `action = "error"` stops with the `message`. Without the key, the failure
  stops the meld with git's own error. It covers that source alone, not the
  sources it lists in turn.

By default a melded super-source registers the whole chain but installs only its
own items plus the `install = true` (or `install-items`) entries.
`meld --recursive` (`-r`) offers every nested source for install.

### Adopting un-onboarded sources

A `[[discover.sources]]` entry may supply configuration a nested source does not
declare itself:

- **`follow-branch`** / **`pin-tag`** / **`pin-ref`** / **`pin-version`**: curator-supplied pin
  directive for the nested source. Declare at most one; two is an error. `sync`
  uses whichever is set, the same as if the source had declared it in its own
  `[source]` table. A consumer's explicit `meld --pin` still overrides
  this.
- **`roots`**: convention scan roots for the nested source, for a monorepo or
  subtree layout.
- **`add-roots`**: extra convention scan roots that compose with the nested
  source's own discovery, the curator-side form of `meld --add-root`.
- **`flat-skills`**: `true` when the nested source's skill directories sit at
  its root with no `skills/` container.
- **`[[discover.sources.hooks]]`**: one or more hooks to run for the nested
  source. Each entry has the same shape as a source's own `[[hooks]]` entry: a
  required `run` field, and optional `name`, `optional`, and `event` fields
  (including `event = "items"`). They run under the same disclosure and safety
  prompt as the source's own hooks (including the non-TTY skip and
  `--accept-hooks`).

`roots`, `add-roots`, `flat-skills`, and the hooks apply ONLY while the nested
source's own `mind.toml`, if it has one, declares no discovery or hooks:
`[[items]]`, `[discover]` globs, `roots`, `flat-skills = true`, or `[[hooks]]`.
Declaring any one of those suppresses all four curator-supplied values (a
warning is emitted). A `mind.toml` with only `[source]` metadata or
`[profiles]` leaves them in effect. `add-roots`
is gated even though the consumer-side `meld --add-root` is not, so a curator
cannot reach past a nested source's authoritative export control on the
consumer's behalf.

The pin directive is NOT gated: it is authoritative whether or not the nested
source ships a `mind.toml`, overriding that source's own `[source]` pin.
`namespace` and `install` are likewise unaffected; they always apply.

```toml
# Adopt a source that has no mind.toml: supply config it lacks. roots and
# [[discover.sources.hooks]] apply only while the source declares no
# discovery or hooks of its own.
[[discover.sources]]
source = "owner/unonboarded"
follow-branch = "main"           # track this branch
roots = ["packages/agents"]      # scan under this subdir, not the repo root

[[discover.sources.hooks]]       # build hook, same shape as [[hooks]]
run = "make build"
name = "build tooling"
event = "install"
```

## Removed keys

`mind` no longer reads these keys. A `mind.toml` that sets one is refused with an
error naming the replacement.

| old key | write instead |
|---------|---------------|
| `[source] prefix` | `[source] namespace` |
| `[source] install` | a `[[hooks]]` entry with `run` |
| `[[discover.sources]] as` | `namespace` in the same entry |

Every `mind` since 0.13.0 reads the replacements.

When a melded source still sets one, `recall`, `upgrade`, and the other commands
that scan the melded sources warn, name it, and go on with the rest. Its
installed items stay installed. Run `mind sync <source>` once its author has
changed the file, or `mind unmeld <source>` to drop it.

## Scenarios

### A regular source

A repo that ships its own skills, agents, rules, commands, workflows, and tools. The simplest form is
no `mind.toml` at all (pure convention). Add a `mind.toml` to attach metadata or a
namespace:

```toml
[source]
description = "James's agent library"
namespace = "jk"
```

Convention scanning still finds `skills/<name>/SKILL.md`, `agents/<name>.md`,
etc., and each installs as `jk:<name>`. Use `[[items]]` or `[discover]` instead
only when the layout is non-standard (those turn convention off).

### A super-source

A curated registry that ships no items of its own, only a list of other repos:

```toml
[source]
description = "Curated agent registry"

[discover]
sources = [
  { source = "acme/agents" },
  { source = "acme/skills", namespace = "acme", install = true },
]
```

Melding it registers `acme/agents` and `acme/skills` (the latter namespaced
`acme:` and offered for install). It has no items of its own, so without
`install = true` (or `meld --recursive`) nothing installs; `mind probe` browses
what the chain offers.

### Regular plus super-source

A repo that both ships its own items and curates others. Because a bare
`[discover].sources` is **not** authoritative, convention scanning still runs for
this repo's own items:

```toml
[source]
description = "James's library and registry"
namespace = "jk"

# This repo's own items are still found by convention (skills/, agents/, ...)
# because only [discover].sources is declared, not [[items]] or kind globs.

[discover]
sources = [
  { source = "acme/skills", namespace = "acme", install = true },
]
```

Melding installs this repo's own `jk:<name>` items (per the default install
prompt) and registers `acme/skills` (offered for install via its `install = true`
flag). If you instead need to declare this repo's items explicitly while also
curating, add `[[items]]` or `[discover]` kind globs alongside `sources`; that
turns convention off, so list every item the repo offers.
