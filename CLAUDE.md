# mind

A manager for agent tooling (skills, agents, rules, commands, workflows, tools, resources) that melds with
arbitrary git repos and links installed items into one or more agent homes
(default `~/.claude`; see `Paths::agent_homes`). A tool or resource is
store-only: it is referenced by other items, not linked into an agent home.

The behavioral spec lives in [spec/](spec/) and is the reference to verify
against. Each statement there has a stable ID (e.g. `LIFE-4`); tests cite the IDs
they cover in `// spec: ID` comments. Keep the spec and the implementation in
step: when behavior changes, update the spec doc and the citing tests in the same
change.

`tests/spec_coverage.rs` is a coverage gate run by `cargo test` (and CI): it
fails when a defined spec ID is neither cited by a test nor listed in its
ALLOWLIST, and when a test cites an ID that the spec does not define. So a new
spec ID forces a coverage decision - add a citing test or an allowlist entry with
a reason - and a test cannot cite an undocumented behavior. Only citations in
test code count: everything under `tests/`, plus the `#[cfg(test)]` regions of
`src/`. A test module in its own file (`#[cfg(test)] mod tests;`, e.g.
`src/tui/app/tests.rs`) must open with `#![cfg(test)]`, or the gate does not
see its citations. A `// spec:` comment on production code documents the implementation
site and is fine to write, but it asserts nothing, so it does not satisfy the
gate. CI is
`.github/workflows/ci.yml` (runs `make ci`: fmt-check + clippy + test). Locally,
use `make ci-local` (alias: `make check`): it runs the same clippy + test gate
but formats in place (`cargo fmt`) instead of `fmt-check`, so one command both
fixes formatting and runs the full gate. Prefer `make ci-local` over chaining
`cargo fmt` and `make ci`.

The toolchain is pinned in `rust-toolchain.toml`, so `make ci-local` and `make
ci` lint with the same clippy. Do not bump it casually: a newer clippy adds
lints, `-D warnings` makes each one a hard error, and the new errors usually
land on code the bump does not touch. To bump, change `channel` there, update
the matching `toolchain:` inputs in `.github/workflows/{ci,release,canary}.yml`,
and run `make ci-local`. The jobs that build against a different toolchain on
purpose (the MSRV check, the release build, the crates.io publish) set
`RUSTUP_TOOLCHAIN`, which outranks the file; leave that in place or those gates
quietly start testing the wrong compiler.

## Spec is mandatory for features

Every feature addition MUST be documented in [spec/](spec/) in the same change:

- Add normative requirement(s) with new stable IDs to the relevant spec doc.
- Add or update the row in the "Feature status" table in spec/README.md, and set
  its status (`done` only when implemented and covered by tests; otherwise
  `planned` or `partial`).
- Cite the new IDs from the tests that verify them (or allowlist with a reason).

A feature is not complete until its spec is updated and its status reflects
reality. The coverage gate enforces the test/spec linkage; the status column is
maintained by hand.

## Verb model

| command | does |
|---------|------|
| `meld <repo>` | clone a source repo and register it; `--learn <glob>` installs only the matching items instead of offering the whole set (CLI-236); `--add-root <dir>` composes extra convention scan roots with the source's own discovery (a plugin manifest or authoritative mind.toml keeps its items, DSC-84); `<repo>` may be a deep tree/blob skill URL (an item link, spec/item-link.md); `--profile <name>` / `--no-default-profile` / `--all-profiles` select a source's `[profiles]` (spec/profiles.md) |
| `unmeld <name>` | drop a source |
| `learn <item>` | copy item to the store, symlink into each agent home (lobe); `learn <url>` with a deep tree/blob skill URL registers the repo as a single-item source instance (`host/owner/repo#path`) and installs that skill in one step; `learn <source> --profile <name>` enables a profile on a melded source |
| `forget <item>` | remove symlink + store copy; `forget <source> --profile <name>` disables a profile and forgets the items only it wanted |
| `prune [source]` | forget every installed item no longer part of a melded source (its source dropped it, or was unmelded with `--keep-items`), optionally only from sources matching a filter; a source's `[source] prune = true` makes `upgrade` do this for the items a new commit dropped |
| `sync [source] [--upgrade]` | fetch every source (or only those matching `[source]`), refresh recorded commit (`--upgrade` then runs an upgrade pass, taking `--skip-new` / `--ignore-new`) |
| `upgrade [item\|source]` | report each installed item's hash/commit delta, prompt, then re-link the changed ones (syncs involved sources first; `--no-sync` opts out; `--source <filter>`, or a positional that matches no installed item but a melded source, syncs and upgrades only the matched sources); also installs items new to a source installed whole (`--skip-new` defers them, `--ignore-new` records them as seen) |
| `hooks run <target>` / `hooks list <target>` | run a source's or an item's hooks on demand (outside meld/learn/forget/upgrade), or list the hooks in effect; reuses the meld/learn consent machinery |
| `curate [--check] [--yes] [--prune] [--adopt <identity>]` | apply what melded curators declare now: register + install newly listed entries, re-pin, upgrade curated sources, report entries a curator dropped (`--prune` applies those); `--adopt` brings a pre-existing source under a curator's ownership |
| `evolve [--check] [--to V]` | update the `mind` binary itself to the latest release (or a pinned version) |
| `recall [--sources] [item]` | what's installed / source list / item details (marks out-of-date items) |
| `probe [query]` | search melded catalogs (interactive TUI by default; `--no-tui` for plain output) |
| `review <repo>` | author/consumer-side source validation: report a source's declared hooks and risky references before melding (`--fix` rewrites; `--policy` checks against managed policy) |
| `introspect [--fix]` | report drift, broken symlinks, unsynced sources (`--fix` recreates missing links) |
| `init-source [dir]` | maintainer scaffolder: generate a `mind.toml`, report the intra-source reference graph, add `{{ns:}}` templating |
| `absorb <item> [--to PATH]` | claim an unmanaged lobe item into a managed source, then install it |
| `dump [--whole-sources]` | write a super-source `mind.toml` reproducing the melded + installed state |
| `config show` / `config lobes ...` | view config / manage agent homes (lobes); a lobe may carry a `kinds` filter limiting which item kinds link there; `--preset <name>` adds a non-Claude harness lobe (gemini/codex/universal/devin/devin-cli, legacy windsurf); `detect` auto-detects installed harnesses and prompts |
| `link-project [--preset <name>] [--subdir <dir>]` | register a project-scoped agent home (lobe) rooted at or under the cwd; `--snapshot`/`remove --snapshot` freeze/thaw it |
| `completions <shell>` / `man` | shell completion script / roff man page |

## Layout

Grouped by concern. Each verb starts in `src/commands/` and fans out to the modules below.

CLI surface and output:
- `src/cli/` - clap command/flag definitions. `mod.rs` holds the `Command` enum, `meld_args.rs` the
  `meld` arguments, `subcommands.rs` the nested subcommand enums, `removed.rs` the flags `mind` no
  longer accepts. Doc comments here are the `--help` text.
- `src/commands/` - the per-verb implementations, one submodule per verb (`recall.rs`, `forget.rs`
  with `prune`, ...; the larger ones are directories: `meld/`, `learn/`, `upgrade/`, `sync/`,
  `profiles/`, `curate/`, `hooks_run/`, `pin/`) plus shared helpers (`homes.rs`, `hooks.rs`,
  `tracking.rs`, `warnings.rs`, `source_meta.rs`, `collisions.rs`, `shared.rs`). `meld/` is the
  driver in `mod.rs` plus one file per phase of a direct meld: `acquire.rs` (parse, clone, pin),
  `scan.rs` (discovery overrides, scan, summary), `install.rs` (install hooks), `nested.rs`
  (register, then meld what the source curates, listed by `curated.rs`); `remeld.rs` handles a
  source that is already melded. `pin/` splits into `request`, `version`, `release`, `sync`,
  `repin`. `mod.rs` re-exports the submodules for `main` and
  the TUI; inside `commands`, a submodule imports each helper from the sibling that defines it
  (`use super::pin::PinRequest`). Unit tests
  live in each submodule; fixtures shared between them are in `test_support.rs`. Four verbs are
  self-contained and reached by path instead (`commands::curate::run`, ...):
  - `curate/` - `curate`: reconcile the melded state with what the registered curators declare.
  - `dump.rs` - `dump`: emit a pinned super-source `mind.toml` from the installed set.
  - `evolve.rs` - `evolve`: in-place upgrade of the `mind` binary; checks the archive's signature against `release.pub` and `release-backup.pub` (STO-88).
  - `hooks_run/` - `hooks run`/`hooks list`/`hooks history`: on-demand hook execution and inspection, outside meld/learn/forget/upgrade.
- `src/main.rs` - entrypoint: parse, acquire the lock, dispatch (`match cli.command`) to `commands`, map errors to exit codes.
- `src/verb.rs` - per-verb classification `main` reads before dispatch: lock mode, `--json` stdout reservation, dry run, hook verb name, items hooks settle scope. Classify a new verb here.
- `src/json_stdout.rs` - the `--json` stdout reservation: one recorded result document, or the error envelope instead (CLI-217).
- `src/output.rs` - the crate's `print!`/`println!`/`eprint!`/`eprintln!`, which drop what a closed pipe does not take (CLI-287).
- `src/render.rs` - output context: color, Unicode glyphs, and the `--json` emitter.
- `src/prompt.rs` - fixed-choice terminal prompts (CLI-257..259); `src/progress.rs` - the transient progress line on stderr.
- `src/sanitize.rs` - ANSI/control/bidi stripping for source-derived strings (shared by CLI and TUI), and `shell_quote` for pasteable remedies.
- `src/tui/` - the interactive `probe` TUI (`app`, `event`, `render`, `tree`, `preview`, ...).
- `src/review/` - `review`: author/consumer-side source validation. `mod.rs` resolves the target and runs the release-tag checks; `checks/` holds one function per check, run in order by `run_checks` (`manifest`, `content`, `namespace`, `untracked`; `fix.rs` the `--fix` rewrite and shared helpers).

Sources and discovery:
- `src/source/` - `parse.rs` repo-spec parsing, `registry.rs` the melded-source registry (`sources.json`).
- `src/discovery/` - what a source offers:
  - `catalog/` - convention scan for `skills/<n>/SKILL.md`, `agents/<n>.md`,
    `rules/<n>.md`, `commands/<n>.md`, `workflows/<n>.js`, `tools/<n>/`,
    `resources/<entry>` (spec/resources.md). `mod.rs` holds `CatalogItem`, the scan entry
    points, and ignore resolution; `layers.rs` the `mind.toml` layers (`[[items]]`,
    `[discover]`, `--add-root`); `convention.rs` the convention and glob scans; `build.rs`
    the single `CatalogItem` constructor; `item_link.rs` item links; `plugin.rs` plugin and
    marketplace scanning; `skipped.rs` what a plugin declares that is not installed;
    `safety.rs` name and link-path checks; `fs.rs` confined globs,
    no-follow reads, and `item_files`, which lists an item's files.
  - `frontmatter.rs` - minimal reader for an item's leading `--- ... ---` block (descriptions).
  - `mindfile/` - the optional `mind.toml` a source repo may ship to declare inventory:
    `mod.rs` the schema and parse, `sourcemeta.rs` the `[source]` table, `items.rs` declared
    `[[items]]` and per-item `mind.toml`, `nested.rs` glob discovery and nested sources,
    `versions.rs` version and release-tag validation.
  - `plugin_manifest.rs` - Claude plugin manifests (`.claude-plugin/marketplace.json`) read as a source;
    `plugin_manifest/components.rs` the component paths they declare (MKT-26).
- `src/workflow/` - `meta.rs` reads a workflow's `export const meta` object (description, `whenToUse`, harness name); `check.rs` holds the unloadable / name-divergence / name-collision messages shared by `learn`, `upgrade`, `recall`, and `review`.
- `src/resolve.rs` - item-ref parsing (`name`, `skill:name`, `owner/repo#name`) + resolution.
- `src/namespace/` - source prefixing and `{{ns:}}` reference expansion (`mod.rs`), which item a reference names (`siblings.rs`), path tokens and the hardcoded install-path scan (`paths.rs`), and the markdown structure map that decides what is prose (`structure.rs`).
- `src/deps/` - dependencies: `graph.rs` edges and reachability, `resolve.rs` resolving and rendering a dependency tree, `installed.rs` the installed-item graph.
- `src/profile.rs` - install profiles: named sets of a source's items (spec/profiles.md).
- `src/ignore.rs` - ignored files: which paths under an item `mind` leaves out (spec/ignore.md).
- `src/version.rs` - release versions: the `release-tags` template, semver tags, version ranges.

Install, lifecycle, and state:
- `src/install/` - transactional copy into the store (`tree.rs`) + symlink into each lobe (`links.rs`); `{{ns:}}` expansion; `hooks.rs` runs install-time hooks.
- `src/manifest.rs` - installed-item manifest (`manifest.json`), keyed `kind:name`, with the file registry.
- `src/hook/` - source/item lifecycle hooks (install, update, uninstall) plus tool build hooks (the safety-prompted shell commands): `mod.rs` the types, `env.rs` the hook environment and acceptance, `prompt.rs` the prompt and disclosure text, `decide.rs` whether a hook runs, `gate.rs` what the managed policy's `[hooks]` table says about it, `run.rs` execution; `consent.rs` (the unified install plan's answer), `items.rs` (items hooks), `log.rs` (hook result records).
- `src/unmanaged.rs` - lobe items `mind` did not install (surfaced in `recall`/`probe`, removable via `forget`).
- `src/hash.rs` - content hashing (drift detection).
- `src/git/` - the git CLI wrapper: `exec.rs` runs git, `env.rs` the non-interactive and SSH environment, `classify.rs` ref validation and failure classification, `clone.rs`, `sync.rs`, `query.rs` remote queries and local repo helpers.
- `src/transaction/` - the install journal: `journal.rs` the record, `ops.rs` the recorded operations and hook markers, `fsops.rs` undo, publish, and path confinement, `active.rs` the active transaction, `guard.rs` its guards and scopes, `recover.rs` manifest commits and journal recovery.
- `xtask/` - release tasks (`cargo xtask gen-key`, `cargo xtask sign`): the signing key pair and archive signing the release workflow runs.
- `src/scaffold.rs` - pure helpers for `init-source` scaffolding.

Foundations and cross-cutting:
- `src/error/` - structured errors (`thiserror`). No `anyhow`; every fallible path returns `MindError`. `mod.rs` holds the `MindError` enum (it cannot be split across files), `accessors.rs` its constructors and classification, `badref.rs` ref-refusal reasons and conflict formatting, `messages.rs` the multi-line message builders.
- `src/kind.rs` - `ItemKind`, the item kinds `mind` installs.
- `src/limits.rs` - size caps on reading source files: the configurable metadata cap (DSC-103) and the fixed content cap (DSC-125), with the bounded readers.
- `src/settings.rs` - every settings read: `Env` (one method per environment variable, plus the home dir) and `Settings` (`paths.settings()`: `config()`, `save_config()`, `policy()`, `policy_path()`). Reads are live, not cached. `tests/settings_reads.rs` fails on a direct `std::env::var*`, `dirs::home_dir`, or config/policy load elsewhere in production code; add a method here instead.
- `src/paths/` - `layout.rs` the `~/.mind` and `~/.claude` roots (overridable via `MIND_HOME` / `CLAUDE_HOME`, used for test isolation), `homes.rs` the `mind` homes a source can live in and how a declared lobe resolves, `agent_homes.rs` the agent homes (lobes), `trees.rs` removing and renaming directory trees.
- `src/config.rs` - the `config.toml` schema (`lobes`, `ssh`, `absorb-to`, `max-metadata-size`, ...); read and written through `Settings`. `config/edit.rs` rewrites only the keys that changed.
- `src/state_version.rs` - the schema-version gate for the state files (STO-50).
- `src/lock.rs` - advisory file-lock + atomic registry writes guarding all persisted state.
- `src/policy.rs` - enterprise managed policy (trusted sources, pins, lobe lock, hooks, self-update control).
- `src/auto_update.rs` - per-source auto-update: the level a source updates at unattended, the run's state and report.

## Inventory & discovery

How a source repo declares what it offers. Design rule: melding *arbitrary*
repos is the headline feature, so **convention discovery is always the zero-config
default** and a manifest is only ever optional enrichment, never a gate.

Three layers, in precedence order:

1. **Convention** (default, no file). The scanner finds `skills/<n>/SKILL.md`,
   `agents/<n>.md`, `rules/<n>.md`, `commands/<n>.md` (a harness slash command,
   spec/commands.md), `workflows/<n>.js` (a harness workflow, spec/workflows.md),
   `tools/<n>/` (a tool dir needs no anchor file), and `resources/<entry>` (a
   file or directory, offered only when a sibling references it with
   `{{resources:name}}`, spec/resources.md). Works
   on any repo, including `~/dev/agents`.
2. **Frontmatter** (always read). Each item's description comes from the YAML
   frontmatter it already carries (`description:` in `SKILL.md` / the agent or
   rule `.md`). Metadata lives next to the thing it describes; nothing duplicated.
   The same file may declare the item's own lifecycle hooks with the scalar
   `install:` / `update:` / `uninstall:` keys (HOOK-130); a skill or tool
   directory may instead ship a scoped `mind.toml` of its own, whose only table
   is `[[hooks]]` (HOOK-131). A root `[[items]]` entry that declares hooks wins
   over both; the three sites never merge (HOOK-132).
3. **`mind.toml`** at the repo root (optional). `[source]` metadata is read
   regardless. If it declares `[[items]]` or `[discover]` it becomes
   *authoritative*: convention scanning is turned off and only what it lists is
   offered. Use it for export control, non-standard / monorepo layouts, custom
   link targets, and repo-level metadata.

Two consumer-side escapes reach items the authoritative layer does not list:
`meld --add-root <dir>` composes extra convention scan roots with the layer
(DSC-84..86, MKT-17), and an item link (a deep tree/blob skill URL given to
`learn`/`meld`) installs one skill as its own single-item source instance,
bypassing the inventory entirely (spec/item-link.md).

```toml
[source]
description = "James's agent library"
namespace = "jk"            # every item installs as jk:<name> (see below)
min-mind-version = "0.2"    # version gate: meld refuses a source the binary is too old for (DSC-40)

# Explicit inventory (authoritative). Omit [[items]] and [discover] to keep
# convention scanning while still supplying [source] metadata.
[[items]]
kind = "rule"                       # skill | agent | rule | command | workflow | tool | resource
name = "style"
path = "guidelines/style.md"        # relative to repo root; a dir for skills
link = "rules/style.md"             # optional: link target relative to ~/.claude
description = "House style"         # optional: overrides frontmatter

# ...or glob-based discovery for odd layouts:
[discover]
skills = { include = ["packages/*/SKILL.md"] }
agents = { include = ["agents/*.md"], exclude = ["agents/draft-*.md"] }
```

The frontmatter reader (`frontmatter.rs`) is intentionally minimal: top-level
scalar keys only (plain, quoted, and folded/literal block scalars, DSC-22), no
nested maps or sequences. If items grow richer metadata needs, swap in a real
YAML parser rather than extending the hand-rolled scanner.

## Namespacing (`namespace/`)

Two melded sources can both ship a `review`; they would collide at
`~/.claude/skills/review`. A *prefix* namespaces a source so every item from it
installs under `<prefix>:<name>` (identity, store path, symlink, and ref). The
effective prefix is, in order: the consumer's `meld --namespace <prefix>`
(`-N`; persisted as `Source.alias`), else
the repo's `[source].namespace`, else none.

The catalog is source truth: `CatalogItem.name` is the *bare* name, and the
prefix is an install-time transform (`CatalogItem::effective_name()`), not baked
in during the scan. So an item's stable identity is `(source, kind, bare_name)`,
which `upgrade`/`introspect` match on. That is what lets a prefix change be seen
as a *rename* of the same item rather than an orphan plus a new item. The in-repo
plugins of a marketplace share one source, so their items' identity includes the
plugin (`CatalogItem.plugin`, MKT-23). Match installed and catalog items with
`InstalledItem::is_install_of` or the lookups built on it (`in_catalog`,
`Manifest::install_of`, `CatalogIndex`, `InstalledIndex`), not field by field.
A reference between items resolves through `namespace::Scope`, own plugin first
(MKT-24).

Prefixing changes an item's identity, and the Claude harness resolves agents and
skills at runtime by that identity (the name in the text). So a source whose
items reference each other (e.g. `dev` -> `test`) breaks under a prefix unless
those references are rewritten. We do NOT guess in prose (sibling names like
`do`, `test`, `review` are common words). Instead:

- **Reference token.** Authors write intra-source references as `{{ns:name}}`.
  On install, `install.rs` expands each token to the effective name (`name` when
  unprefixed, `prefix:name` when prefixed) and validates the referent is a real
  sibling (errors via `MindError::BadReference` on a typo). Unprefixed sources
  with tokens still work: the token expands to the bare name. Existing repos with
  no tokens are unaffected (expansion is a no-op when no `{{ns:` is present).
- **Unguarded-reference warning.** When melding a source that has a prefix in
  effect, `meld` scans each item for sibling names appearing in bare prose
  (outside a token) and warns. Advisory and heuristic, but it surfaces refs that
  will break at runtime instead of letting them fail silently.

Drift note: the manifest records the hash of the *source* content, not the
expanded store copy, so `upgrade`/`introspect` compare source-vs-source.

## Install, upgrade, and uninstall (`install.rs`)

Installs are transactional and preserve the previous version until the new one
is proven:

1. Build the new copy in a staging dir (`~/.mind/.tmp/staging/...`) and expand
   its `{{ns:}}` references there. The likeliest failure (a bad reference) occurs
   now, while the live install is untouched.
2. Move any existing store copy aside into the transaction's trash
   (`<home>/.tmp/tx/...`), move staging into place, and create the symlink.
   Each step is journaled first in `src/transaction/`.
3. On failure during the swap, undo the item's journaled steps; on commit (the
   manifest save), empty the trash. A crash leaves `.tx-journal.json`, which
   the next command recovers under the exclusive lock (spec LIFE-59..63).

A failed upgrade therefore never leaves you worse off than before it started.

Each installed item records a **file registry** in the manifest (`store` plus
`links`, relative to `~/.mind` / `~/.claude`). `uninstall` removes exactly those
recorded paths rather than recomputing them from kind+name, so it stays correct
even if link conventions change.

`upgrade` matches installed items to the catalog by stable identity. When the
effective name changed (a prefix change), it builds the new name first, then
removes the old item via its registry and re-keys the manifest entry, reporting
`rename old -> new`. When only content changed, it swaps in place under the same
name.

## Conventions

- Errors are structured (`thiserror`), never stringly-typed. Add a `MindError`
  variant rather than formatting a message into a generic error.
- Tag I/O failures with the path via `MindError::io(path, e)`.

## Testing (important)

Encode manual checks as formal tests; do not leave them as one-off shell probes.
Any behavior you would verify by hand on the CLI MUST be added as a unit or
integration test unless it is genuinely impossible to automate (e.g. it requires
real network or interactive auth that cannot be faked). If you must skip
automation, say so explicitly and explain why.

- Pure logic (spec/ref parsing, hashing, URL building) -> unit tests in the
  module's `#[cfg(test)]` block.
- CLI behavior -> integration tests in `tests/`, which drive the real binary
  (`env!("CARGO_BIN_EXE_mind")`) against a hermetic fixture: a local git repo
  melded by filesystem path, with `MIND_HOME`/`CLAUDE_HOME` pointed at a temp
  dir. No network. `tests/cli/` is one test crate: `main.rs` holds the shared
  `Sandbox` fixture and each sibling module covers one spec topic (`meld.rs`,
  `upgrade.rs`, `review_hooks.rs`, `learn.rs`, ...); some modules carry a
  fixture of their own, and the large suites are directories (`meld/`, `output/`,
  `versions/`, `dump_suite/`, `absorb_suite/`, `workflows_suite/`, `hooks_run/`,
  `discovery/`, `lobes/`, `curate_suite/`, ...) with one
  file per topic and shared helpers in `mod.rs`. Add a new assertion to the
  matching topical module, or to `tests/cli/output/` if none fits. Name temp
  dirs from the crate-wide `COUNTER` so two modules' fixtures never collide.
  The only other test crates are the repo-level checks (`spec_coverage.rs`,
  `doc_claims.rs`, `changelog.rs`, `settings_reads.rs`, `install_sh.rs`).
  `tests/common/` holds helpers shared across crates (`fixture_dir`, `write`,
  `git`); `tests/cli` includes it once as `crate::common`.
  `Sandbox::from_example(<name>)` drives a shipped `examples/<name>` the same way.

Run everything with `cargo test`.

## No network without asking

Work in this repo is hermetic by default, and that applies to the whole task,
not just to the tests. Do not make a network call - cloning a real remote,
hitting an API, `gh` anything - without asking first, and say so in your report
if you do. This holds for a subagent too: a brief that is silent about the
network means no network, and a brief that bans it "in tests" bans it
everywhere. Investigating real-world behavior is a legitimate reason to want a
live call, so ask; the answer is often yes, and the disclosure is what matters.

Everything routine already has a hermetic path: `cargo test` builds local git
repos in temp dirs, `scripts/probe.sh` drives a shipped `examples/<name>` in a
throwaway home, and an external command is faked by putting a stub earlier on
`PATH` (see the fake `curl`/`gh` tests in `tests/install_sh.rs`).

To capture real CLI output for docs without a permission prompt, this repo ships
a gitignored `scripts/probe.sh` (recreated from the `hermetic-verify` skill) that
melds a shipped example in a throwaway isolated home, e.g.
`bash scripts/probe.sh drift -- recall -- upgrade --yes`. Probing is for
capture/exploration only; promote anything worth keeping into a `from_example`
test. The verify-by-test-first discipline and the global runner permission live
in the merged `~/.claude/CLAUDE.md`.
