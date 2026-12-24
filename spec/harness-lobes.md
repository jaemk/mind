# Cross-harness lobes

Linking installed items into agent homes other than Claude's (`~/.claude`), so a
melded skill or agent is discovered by Codex CLI, Gemini CLI, and Antigravity as
well.

## Motivation

The `SKILL.md` "Agent Skills" format and the markdown-with-frontmatter subagent
format became cross-tool conventions (maintained at agentskills.io; the
instruction-file side, `AGENTS.md`, moved to the Linux Foundation's AAIF). Several
harnesses now discover skills and agents from the same on-disk shapes mind
already produces. So mind can link into those homes with no layout transform; the
only new machinery is choosing which homes get which kinds.

## Layout compatibility

mind links a skill as `<lobe>/skills/<name>` and an agent as
`<lobe>/agents/<name>.md`, where the lobe is the parent of `skills/` / `agents/`
(see storage.md STO-2). Those are exactly the cross-tool conventions:

| Harness | Skills dir | Agents dir | mind lobe (parent) |
|---------|------------|------------|--------------------|
| Claude Code | `~/.claude/skills/<n>/SKILL.md` | `~/.claude/agents/<n>.md` | `~/.claude` |
| Gemini CLI / Antigravity | `~/.gemini/config/skills/` | - | `~/.gemini/config` |
| Codex CLI | `~/.agents/skills/` (native user path; `$CODEX_HOME` toggles, not discovery) | (subagents) | `~/.agents` |
| Devin Desktop (formerly Windsurf) and Devin CLI, global | `~/.config/devin/skills/` (also `~/.agents/skills/`) | - | `~/.config/devin` |
| Devin Desktop, one project | `<project>/.devin/skills/` (falls back to `<project>/.windsurf/skills/`) | - | `<project>/.devin` |

`~/.agents/` is the emerging vendor-neutral alias: Codex reads it as its user
skills path and the standard installer targets it.

Windsurf was renamed Devin Desktop on 2026-06-02. Devin Desktop and the Devin
CLI both read global skills from `~/.config/devin/skills/` for every
workspace, which the global `devin-cli` preset targets and detection offers
(HARN-25). A project's own skills go in `.devin/skills/` (Devin still reads
`.windsurf/skills/` as a fallback): the opt-in `devin` preset, the
`link-project` default, with the `windsurf` preset kept for the legacy
directory (HARN-24). The Windsurf-era `~/.codeium/windsurf` is only a
detection marker; mind does not link there. Devin's `.devin/rules/` and
`.devin/workflows/` use Devin's own frontmatter and formats, not Claude rules or
mind's `.js` workflows, so both presets are skill-only.

`rules` (`rules/<name>.md`) have no cross-tool directory equivalent: the analog is
a single concatenated context file (`AGENTS.md` / `GEMINI.md`), not a directory of
per-rule files. Rules stay Claude-only here; an `AGENTS.md`-writer is out of scope.

## Requirements

- `HARN-1` A lobe may carry a `kinds` filter (a subset of `skill`, `agent`,
  `rule`, `tool`). Only items of a listed kind are linked into that lobe; an absent
  filter means all kinds (the current behavior, so existing config is unchanged).
  Linking an item into a lobe whose `kinds` excludes its kind is a no-op for that
  lobe, not an error.
- `HARN-2` An item's manifest `links` (STO-21) records only the lobes that
  actually received a link, i.e. lobes whose `kinds` admit the item's kind.
  `forget`, `upgrade`, and `introspect` operate on the recorded links, so a
  `kinds`-filtered lobe is never expected to hold a link it was never given.
- `HARN-3` Skills and agents are linked into a non-Claude lobe with no content
  transform: the layouts (`skills/<n>/SKILL.md`, `agents/<n>.md`) already match the
  cross-tool conventions. Rules are Claude-only and are never linked into a lobe
  added via a non-Claude preset.
- `HARN-4` `config lobes add --preset <name>` adds a lobe with the preset's parent
  path and `kinds`. Presets: `gemini` (`~/.gemini/config`, skill -- detected by the
  presence of `~/.gemini`), `codex` (`~/.agents`, skill), `universal` (`~/.agents`,
  skill), `devin` (`<project>/.devin`, skill, project-scoped, HARN-24),
  `devin-cli` (`~/.config/devin`, skill, HARN-25), `windsurf`
  (`<project>/.windsurf`, skill, project-scoped, legacy, HARN-24). Global presets
  (`gemini`, `codex`, `universal`, `devin-cli`) resolve the lobe path under `~`;
  project presets (`devin`, `windsurf`) resolve
  under the current working directory when no explicit base is given. A preset
  honors the `CLAUDE_HOME`-style overrides where applicable and resolves
  `~`/relative paths to absolute (STO-16). `--preset` may be combined with a
  positional base directory: the lobe path is then `base/preset.rel_path` instead
  of the default root.
- `HARN-5` Adding non-Claude lobes is opt-in by auto-detect-and-prompt: a setup
  path detects which known harness dirs exist on the machine and offers to add the
  matching presets. Only global presets (`gemini`, `codex`, `universal`,
  `devin-cli`) are detected, and the detected lobe is added after confirmation
  (or immediately with `--yes`). A project preset (`devin`, `windsurf`) has no
  detection marker, since the project directory is not known at detect time, so
  detection neither offers nor mentions it. The default lobe set is unchanged
  (`~/.claude` only, STO-14/STO-15).
- `HARN-6` mind links the skill/agent files verbatim. Frontmatter portability
  across harnesses (e.g. Gemini's `mcp_*` tool-permission wildcards vs Claude's
  `tools:` schema) is the author's responsibility; mind does not rewrite
  frontmatter to fit a target harness. This is an explicit non-goal.

- `HARN-7` After `config lobes add` (including `--preset`) or `config lobes
  detect` successfully adds one or more lobes, mind backfills already-installed
  items into the new lobe(s). For a lobe registered in fan-out mode (today's only
  mode; HARN-19 records a planned selective mode), this backfill is
  unconditional in every invocation mode -- see HARN-17 for the exact guarantee
  and its foreign-target safety. The backfill is the same per-item link
  operation as `learn`, subject to the same `kinds` filter (HARN-1) and manifest
  update (HARN-2). A lobe that was already present before the command runs is
  not backfilled (only newly-added lobes receive the offer); items that fail to
  link into a new lobe are reported individually and do not abort the rest of
  the backfill. The link path in the new lobe mirrors the item's recorded link
  relative to an existing lobe only when that relative path is made of plain
  components; a recorded link spelled with `..` falls back to the kind's
  default link path, so the backfill never writes outside the new lobe.

- `HARN-8` `introspect --fix` (CLI-91) also repairs missing lobe coverage: for
  each installed item and each configured lobe whose `kinds` admits the item's
  kind, if the expected link is absent (not present in the manifest `links` or
  not on disk), the link is created and the manifest entry updated to record it.
  This makes `introspect --fix` the single repair command for both broken
  existing links (its original role) and newly-added lobes whose items were
  installed before the lobe was configured. An item that cannot be linked into a
  lobe (e.g. clobber conflict) is reported as a finding; the fix continues with
  remaining items and lobes. `introspect` (without `--fix`) reports missing lobe
  links as drift findings alongside the existing broken-symlink findings. A
  recorded link that is gone from disk is one `missing-link` finding, not also a
  `missing-lobe-link` one. It names `introspect --fix`, unless the item's store
  copy is gone too (CLI-271).

- `HARN-9` When `config lobes add` (including `--preset`) or `config lobes
  detect` adds the first explicit lobe to an empty lobes config (i.e. the user
  was relying on the implicit `claude_home` default, STO-14), `claude_home` is
  automatically prepended to the saved `lobes` list before the new lobe(s) are
  appended. This preserves the implicit default as an explicit entry so that
  `agent_homes()` continues to return `claude_home` alongside the new lobes, and
  new installs continue to reach `~/.claude`. The auto-preserved entry is silent
  (no separate confirmation or output line). It is excluded from the HARN-7
  backfill offer because it was already the effective home before the command ran;
  only the newly-configured lobes receive the backfill.

- `HARN-10` `config lobes add` accepts an optional positional base directory
  alongside `--preset`; when given, the lobe path is `base/preset.rel_path`
  regardless of the preset's default scope root. `--subdir <REL>` (conflicts with
  `--preset`) resolves the lobe path as `base/<REL>` with a `[Skill]` kinds filter;
  `base` defaults to cwd when omitted. Both forms route through the unified
  `resolve_lobe` call. A missing explicit base returns `LobeBaseMissing`; no base
  and no preset and no subdir returns `LobeTargetRequired`.

- `HARN-11` `link-project [dir] [--preset <name>] [--subdir <rel>] [--snapshot]
  [--force]` is a shorthand for `config lobes add` targeting a project directory.
  `dir` defaults to cwd; `--preset` defaults to `devin` (HARN-24). For a managed
  (non-snapshot) add the same HARN-7 backfill contract applies: `--yes` backfills
  immediately, non-TTY without `--yes` prints the `introspect --fix` note. Gitignore
  guidance is printed for a newly added project lobe (the skills dir contains
  symlinks into `~/.mind/store` and should be gitignored).

- `HARN-12` `--snapshot` on `config lobes add` (or `link-project`) writes frozen
  real-file copies of installed items whose kind the resolved lobe admits, instead of
  registering a managed lobe. For each admitted item, the store directory is copied
  recursively to `<lobe>/<link_rel>` (real files, not symlinks). A colliding target
  that was not placed by mind blocks the copy unless `--force` is given. No config
  entry is written. On completion, "wrote N frozen item(s) to <path>" is printed;
  if the target directory does not appear to be inside a git repo, an advisory note
  is printed recommending the copies be committed. Nothing-installed is a no-op note,
  not an error. `config lobes remove <path> --snapshot` detaches a managed lobe by
  converting its symlinks to frozen copies: for each manifest item link confined
  under the lobe path, the symlink is replaced with a recursive real-file copy of
  the store content, the link is stripped from the manifest, and the config entry is
  removed. A recorded path that holds anything but a symlink into a store is the
  user's and is left in place; a recorded link spelled with `..` is not under the
  lobe. A link in another configured lobe inside this one is left alone (as in
  HARN-30).

- `HARN-14` Under `--json`, a snapshot emits a machine-readable [`MutationResult`]
  (CLI-153, schema 1) instead of the prose lines. `config lobes add --snapshot`
  (and `link-project --snapshot`) emits `action = "lobe-add"`, `target` = the lobe
  path, `outcome = "snapshot"` when at least one item was frozen (else `"no-op"`),
  `count` = the number of items frozen, and `installed` = their `kind:name` keys
  (sorted). `config lobes remove <path> --snapshot` emits `action = "lobe-remove"`,
  `outcome = "detached"`, and `count` = the number of links frozen (a plain remove
  keeps `outcome = "removed"` with no `count`). The advisory git/gitignore notes are
  suppressed under `--json`.

- `HARN-13` `introspect` reports a configured lobe whose parent directory does not
  exist (`!lobe.reachable()`) as a `vanished-lobe` finding. `introspect --fix`
  additionally prunes the entry from `config.lobes` and strips its links from every
  manifest item's `links` list. Without `--fix` those links are not findings of
  their own. Vanished lobes are checked before the missing-link
  and missing-lobe-link loops so that a removed project directory does not produce
  spurious repair errors for the links that lived inside it.
- `HARN-27` A lobe path is compared by the directory it names, not by its text: a
  leading `~` is expanded, a relative path is resolved against the current
  directory, and `.` components and a trailing slash are ignored (`..` and
  symlinks are not resolved). This holds for the entry `config lobes remove`
  drops, with or without `--snapshot`, the duplicate check of `config lobes add`,
  `link-project`, and `config lobes detect`, and the HARN-13 check. An added lobe
  is recorded without `.` components. A relative entry, which only a hand-written
  `config.toml` holds, names a different directory from each working directory, so
  `introspect` never reports or prunes it as vanished.

- `HARN-22` When a directory cannot be created because a component of its path
  is a symlink whose target does not exist, the failure is reported as a
  `broken-symlink-path` error naming the broken link and the target it points
  at, not as the OS's bare `File exists` (which refers to the link itself and so
  points at neither cause). This is reachable through a configured agent home
  whose path is a dangling symlink: linking an item into it would otherwise fail
  with an `os error 17` that reads as a spurious collision. The remedy points at
  `mind config lobes list` to see configured lobes.

- `HARN-23` The `broken-symlink-path` diagnosis (HARN-22) is substituted for the
  underlying `create_dir_all` failure only when BOTH: the `create_dir_all` error
  kind is `AlreadyExists` (the exact signature a dangling-symlink component
  produces), AND a path component that actually exists as a symlink resolves
  (via `std::fs::metadata`) to an error whose kind is `NotFound`. Any other
  combination -- an unrelated permission or read-only-filesystem failure deeper
  in the path that happens to occur after an earlier dangling symlink, or a
  symlink component whose target is unreadable for a reason other than
  not-existing (e.g. a permission error or a symlink loop, `ELOOP`) -- leaves the
  original I/O error (with its real `path` and `source`) to propagate instead of
  being misreported as a broken link. When the broken-symlink diagnosis IS
  substituted but the link's target itself cannot be read back (`read_link`
  fails), that read failure propagates as the reported error rather than
  rendering an empty target. A relative link target is resolved against the
  link's own parent directory before being shown, so the displayed target is
  interpretable on its own rather than printed as a bare (and possibly
  relative-looking) string with nothing to resolve it against.

- `HARN-15` `config lobes add` (and `link-project`, which shares its
  implementation) creates the resolved lobe path on disk (`mkdir -p`) immediately
  after resolving it and before the config entry is written, in the managed
  (non-snapshot) path. This applies even when the lobe's parent does not exist yet
  (e.g. `--preset gemini` before Gemini CLI is installed): the whole point of
  registering a lobe ahead of its harness is that it becomes reachable (STO-56) the
  moment it is registered, so the HARN-17 backfill lands, the HARN-11 gitignore
  note names a real directory, and `introspect --fix` does not treat it as
  vanished (HARN-13) and prune it on the next run. This does not relax
  `resolve_lobe`'s existing `LobeBaseMissing` check on an EXPLICIT base directory
  (HARN-10): a base the user mistyped is still refused before this point is
  reached; only the resolved lobe path itself (the base joined with the
  preset/subdir) is created.

- `HARN-16` When the per-item install fan-out skips a configured lobe because it
  is unreachable (STO-56), it prints a one-time note naming both remedies: create
  the lobe's missing directory, or remove the lobe from config (`mind config
  lobes remove <path>`). The note is deduplicated once per process, not once per
  item, so a multi-item `learn` or `meld` with several affected items does not
  repeat it.

- `HARN-17` For a lobe registered in fan-out mode (today's only mode; HARN-19
  records a planned selective mode), the HARN-7 backfill of already-installed
  items runs unconditionally in every invocation mode: `--yes`, an interactive
  TTY, a non-interactive non-TTY context, and `--json`. It never prompts and
  never defers to `introspect --fix`. A pre-existing foreign file at a backfill
  target is never clobbered: the same `ensure_unoccupied` guard used at install
  time (LIFE-41) applies unless the caller passes `force`; a blocked target is
  reported as an ordinary failure (the `LinkOccupied` error, naming the `--force`
  remedy) in the same per-item failed list already printed as a warning, so a
  clobber-prone backfill does not silently overwrite user content.

- `HARN-18` `introspect --fix`'s exit summary counts only issues that remain
  after the fix pass: a `vanished-lobe` finding (HARN-13) that was pruned in the
  same run is dropped from the reported issues (and so from the exit summary and
  issue count), rather than being both reported as repaired ("pruned vanished
  lobe(s) from config") and counted as an outstanding issue.

- `HARN-19` A selective lobe mode, distinct from the fan-out mode (HARN-17), in
  which an install targets a single project lobe instead of fanning into every
  configured lobe. It is requested per invocation by `--local` on `learn`/`meld`
  (HARN-20) and is anchored on detecting the registered project lobe living
  under the current working directory (HARN-21). Motivation: project-scoped skills for
  harnesses like Devin, where fanning every installed item into every project
  is not always wanted. The fan-out default (HARN-7/HARN-17) is unchanged when
  `--local` is absent.

- `HARN-20` `--local` on `learn` and `meld` restricts that invocation's install
  fan-out to exactly one lobe: the registered project lobe living under the
  current working directory (HARN-21). Only that lobe receives links; the other
  configured agent homes (including the default `~/.claude`) are not written.
  The scoped lobe is a subset of the normally-resolved homes, so it is still
  subject to the lobe's own `kinds` filter (HARN-1) and to any managed-policy
  lobe filtering (POL-40/POL-41) that produced the effective set. Without
  `--local`, behavior is exactly the fan-out default (HARN-7/HARN-17). When a
  plain (no-`--local`) `learn`/`meld` runs inside a registered project lobe, an
  advisory note that `--local` is available is printed to stderr; it never
  prompts or blocks, so non-interactive behavior is unchanged. The note and the
  `--local` scoping messages are suppressed under `--json`.

- `HARN-21` The project lobe an invocation is "inside" is a configured lobe whose
  directory lives under the current working directory (e.g. a
  `<project>/.devin` devin lobe, or a `<project>/<subdir>` lobe registered
  by `config lobes add`/`link-project`). A global home lives under `~`, not under
  an arbitrary project cwd, so it does not qualify. In particular the resolved
  default home (the `MIND_DEFAULT_LOBE` / `CLAUDE_HOME` override, else `~/.claude`)
  is always the global fan-out target (HARN-20 keeps it unwritten under `--local`)
  and is therefore never detected as the project lobe, even when the cwd is its
  parent directory (e.g. running `--local` from `~` with only `~/.claude`
  configured): that is refused, not narrowed to the default home. Likewise a
  home-rooted global preset lobe (e.g. `~/.gemini/config`) does not qualify when
  the cwd is at or above `~`. When several configured lobes qualify, the most
  deeply nested (the one with the most path components, i.e. farthest below the
  cwd) is chosen; containment is tested on canonicalized paths so a symlinked
  cwd or lobe still matches. When `--local` is given and the cwd is not inside
  any registered project lobe, the install is
  refused with an actionable error (naming `mind link-project` / `mind config
  lobes add` as the fix, or dropping `--local`) rather than silently falling back
  to the global fan-out.

- `HARN-24` The `devin` preset is the opt-in project lobe for Devin Desktop
  (formerly Windsurf): `<project>/.devin`, skill-only, project-scoped, and the
  `link-project` default (HARN-11), for skills only that project should see.
  It has no detection marker (HARN-5): the global `devin-cli` lobe already
  reaches every Devin workspace. The `windsurf` preset keeps the legacy
  `<project>/.windsurf` lobe, which Devin still reads as a fallback, so an
  existing windsurf lobe keeps working and `--preset windsurf` still adds one;
  it has no detection marker either.
- `HARN-25` The `devin-cli` preset is Devin's global skills home, read by both
  Devin Desktop and the Devin CLI for every workspace: `~/.config/devin`,
  skill-only, global. It is detected (HARN-5) when any of `~/.config/devin`,
  `~/.devin`, or `~/.codeium/windsurf` exists, and so auto-added by `config
  lobes detect` like any other global preset.
- `HARN-26` `introspect` prints a note for each configured lobe whose directory
  is named `.windsurf`: Devin reads `.devin/skills` first, and the note gives the
  move (`mind config lobes remove <project>/.windsurf`, then `mind link-project
  <project>`, whose HARN-7 backfill relinks the installed skills). A note is not
  an issue: it does not count toward the issue summary, `--fix` leaves the lobe
  in place, and under `--json` it is listed in a `notes` array (`kind =
  "legacy-windsurf-lobe"`, `target` = the lobe path) that is omitted when empty.
- `HARN-28` An in-place `upgrade` leaves a recorded link in a directory that is
  not a lobe now (its lobe was removed from config, or `$MIND_AGENT_HOMES` leaves
  it out of this run) as it is, still recorded, as `config lobes remove` does: it
  points at the store copy, so it shows the new version, and `forget` removes it.
  A link the upgrade makes wrong is removed instead: the store copy moved (a
  rename, HOME-8), or the item now links under another file name. A note then
  names the directory it was removed from. A lobe in effect, the lobe a source's
  own `lobe` replaces or replaced (LOBE-5), and every directory under a policy lobe
  lock (POL-40) are not covered: `upgrade` removes the old links there. Two
  spellings of one directory entry (a lobe reached through a symlink) are one link,
  recorded as the config now spells it.
- `HARN-29` `introspect` prints one note for each directory that holds recorded
  links and is no lobe: not in the config, not in effect for the item's source, and
  not the lobe the item recorded. The note gives the number of items linked there,
  says that later installs are not, and names `mind config lobes add <dir>` and
  `mind config lobes remove <dir> --unlink` (HARN-30; both left out under a policy
  lobe lock). It is a note as in HARN-26, with `kind =
  "unconfigured-lobe"` and `target` = the directory.
- `HARN-30` `config lobes remove <path> --unlink` (conflicts with `--snapshot`)
  also removes each recorded link under the lobe, on disk and from the manifest,
  and prints how many. It removes only links `mind` made (LIFE-69): at a path that
  holds anything else, only the record goes. A link in another lobe inside this one
  (configured, or named by the managed policy) is left alone. When the policy names
  `<path>` itself (POL-41), a note says that items still link into it. `<path>` may also be a directory that is no longer
  configured and still holds recorded links, other than those of a lobe inside
  it (the default one and a source's own `lobe` included); with none, it is
  `UnknownLobe` (CLI-113). A link that cannot be removed stays recorded, with the LOBE-6 note.
  Under `--json`, `outcome = "unlinked"` and `count` = the links removed.
- `HARN-31` A recorded link that is gone from a directory that is no lobe (as in
  HARN-29) is not a `missing-link` issue: the user deleted it, and `introspect
  --fix` would not recreate it there (CLI-91). `--fix` drops its record instead.
- `HARN-32` A recorded link is compared by the directory entry it names: symlinks
  in its parent directory are resolved, the link itself is not. When a lobe is
  respelled in the config (reached through a symlink instead of directly, or the
  reverse), its links are still `mind`'s: `recall`, `probe`, and `forget
  --unmanaged` do not take them for unmanaged items (UNM-1), `introspect` does not
  report them missing from the lobe (HARN-8), and `config lobes remove` with
  `--unlink` or `--snapshot` finds them, and acts once on an entry recorded under
  two spellings. When two lobes reach one entry (their
  `skills` directories are one directory), removing one of them drops its record
  and leaves the entry to the other.
- `HARN-33` A snapshot (HARN-12) checks every target before it copies, and makes
  every copy beside its target before it replaces any. A collision, or a copy that
  fails (a missing store copy, a full disk), leaves each target, the manifest, and
  the config as they were.
- `HARN-34` `--snapshot` on `config lobes add` or `link-project` into a lobe that
  holds a link `mind` made for an installed item is a `lobe-already-linked` error
  naming `mind config lobes remove <path> --snapshot`, with or without `--force`,
  and changes nothing. That command also takes a directory that is no longer
  configured and still holds recorded links, as `--unlink` does (HARN-30).

## Documentation map

Places that explain lobes / agent homes and reference this feature.

- `spec/storage.md` (STO-2, STO-14): note the `kinds` filter on a lobe and that
  the skill/agent layouts double as the cross-tool conventions. `spec/cli.md`: the
  `config lobes add --preset` flag and the auto-detect-and-prompt behavior, under
  the existing `config lobes` section (CLI-110..113).
- `docs/src/configuration.md` "Agent homes (lobes)": the canonical user-facing
  explanation. Add the preset list with the per-harness path table, the `kinds`
  filter, and the auto-detect prompt. This is the primary doc; others point here.
- `docs/src/commands.md`: extend the `config lobes` row with `--preset` and the
  detected-home prompt.
- `docs/src/quickstart.md` and `README.md`: the "install one into each agent home"
  lines should mention that homes can be Gemini/Codex/Devin/Antigravity, not just Claude.
- `docs/src/introduction.md` (mental model) and `docs/src/troubleshooting.md`: a
  note on cross-harness homes and the rules-are-Claude-only / frontmatter-portability
  caveats (HARN-3, HARN-6).
- `docs/landing/index.html`: the landing page, if lobes/agent homes are described
  there.
- `examples/multi-lobe/`: extend (or add a sibling example) to show a non-Claude
  preset lobe with a `kinds` filter.
- Generated artifacts (regenerate, do not hand-edit): the man page and shell
  completions (CLI-120, CLI-121) from the clap surface in `src/cli.rs`; the mdBook
  under `docs/book/` from `docs/src/`. `CHANGELOG.md` gets an entry at release.
- Project meta: `CLAUDE.md` and the root doc comment in `src/paths.rs` describe
  `Paths::agent_homes` and the default `~/.claude`; update both to mention the
  `kinds` filter and presets.
