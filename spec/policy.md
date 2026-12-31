# Managed policy (enterprise)

Status: done. A managed policy file, controlled by an organization and not
editable by regular users, restricts a `mind` client to a trusted set of sources
and locks related settings. Modeled on Claude Code's managed settings: a file at
a fixed system path takes precedence over user configuration and the user cannot
override it.

## Overview

An organization distributes a policy file out of band (MDM, configuration
management) to a fixed system path, owned by an administrator and world-readable
but not user-writable. `mind` reads it on every invocation and enforces it. The
controls are a trusted-source allowlist, a require-pinned rule, an auto-meld set
of org-provisioned sources, a lobe lock, and rules for which hooks run.

This is a compliance guardrail, not a security sandbox. `mind` runs with the
user's own privileges, so a user can still place agent files under an agent home
directly without invoking `mind`; the policy cannot prevent that, exactly as
Claude Code's managed settings are bypassable with local administrator rights.
What it provides is: a policy the user cannot edit (enforced by file
permissions), refusal of disallowed operations through `mind`, and auditability.

The TOML shape (scalar `[sources]` keys precede the `[[sources.auto-meld]]`
tables, per TOML ordering):

```toml
[sources]
allow  = ["github.com/acme/*", "github.example.com/platform/agents"]
lock   = true
pinned = true

[[sources.auto-meld]]
repo = "acme/agent-baseline"
tag  = "v1.4.0"

[[sources.auto-meld]]
repo = "acme/security-rules"
ref  = "9f3a1c2e"

[lobes]
lock    = true
targets = ["~/.claude"]

[hooks]
accept             = ["github.com/acme/*"]
lock               = true
allow-accept-hooks = false
```

A worked example is at [../examples/policy/](../examples/policy/). The rest of
this document states the rules normatively. Source identity is
`host/owner/repo` (see storage.md).

## The policy file

- `POL-1` `mind` reads a managed policy file on every invocation from a fixed
  per-OS system path: `/etc/mind/policy.toml` (Linux, WSL included) or
  `/Library/Application Support/mind/policy.toml` (macOS).
- `POL-2` The policy path is not relocatable by `MIND_HOME` or other user
  environment. `$MIND_POLICY_FILE`, if set, is honored only when no file exists
  at the system path (for tests and non-managed use); when the system file
  exists it is authoritative and `$MIND_POLICY_FILE` is ignored. The env path is
  honored only when the file it names exists; a set-but-missing `$MIND_POLICY_FILE`
  is treated as no policy (POL-4 inert), not a hard error, mirroring the
  system-path existence check.
- `POL-3` When a policy is in effect it is authoritative over user configuration
  (`~/.mind/config.toml`) and the user's registry: a user cannot widen what the
  policy restricts.
- `POL-4` With no policy file present, `mind` is unmanaged and none of this
  document applies. Every control below is opt-in and absent unless the policy
  sets it, so the feature is inert by default.
- `POL-5` A policy file that does not parse, has unknown keys, or violates an
  internal rule (e.g. POL-21) is a hard error on every command (fail closed),
  naming the problem; `mind` does not silently fall back to unmanaged. Validate a
  policy with `mind review --policy` (POL-50) before deploying it. `recall` is
  the exception (POL-73).
- `POL-73` `recall`, in every form, works while the policy cannot be read or
  parsed. The status view warns on stderr, with the policy's error, that it does
  not list unmanaged items (UNM-2), since the policy decides which lobes there
  are.

- `POL-75` A policy file counts as absent (POL-4) only when there is nothing at
  its path. One that cannot be looked at (a directory above it is not
  searchable) and a symlink that leads nowhere fail closed like one that does
  not parse (POL-5).

## Trusted-source allowlist

- `POL-10` `[sources].allow` is a list of patterns matched against a source's
  `host/owner/repo` identity, where `*` matches within a path segment (e.g.
  `github.com/acme/*` matches every repo under `acme`). The owner and repo are
  compared with letter case, the host without it (STO-104).
- `POL-11` With `[sources].lock = true`, `meld` refuses any repo whose identity
  does not match `allow` (`SourceNotAllowed`); nothing is cloned or registered.
  The check fires before any git network call: the source identity is derived
  from the parsed repo spec alone, so no clone is needed and no egress occurs
  for a refused source (POL-36).
- `POL-36` The allow/lock refusal (POL-11) is enforced before any git network
  contact or directory creation. Only the pinned check (POL-20) remains
  post-clone because it requires reading the source's `mind.toml`. A refused
  source leaves no clone or intermediate staging directory on disk.
- `POL-12` When `lock` is true (POL-13), `learn`, `sync`, and `upgrade` operate
  only on sources whose identity matches `allow`. A source already in the registry
  that is no longer allowed is reported and skipped, not updated or installed from.
  With `lock` off, `allow` is advisory and these verbs are not restricted.
- `POL-76` The skip of POL-12 covers the whole of what the verb does. The fetch
  before `upgrade` (CLI-169) leaves a source that is not allowed at its recorded
  commit, and no breaking release of it is offered. `learn` leaves the source's
  items out before it resolves dependencies, so nothing is previewed, counted,
  or prompted for on their account. Under `--json` the report goes to stderr, and
  the result (and the document of `learn --dry-run` and `upgrade --dry-run`)
  lists each such source once in `skipped`, as `{"source": "<identity>",
  "reason": "source-not-allowed"}`; the field is absent when it is empty, except
  in the `upgrade --dry-run` document.
- `POL-72` When `lock` is true, `hooks run` on a target that includes a source
  whose identity does not match `allow` is refused (`SourceNotAllowed`, with the
  POL-37 hint) before any hook runs: such a source runs no hook on demand
  either. `--event uninstall` is not refused, since `forget` and `unmeld` run a
  removed item's or source's uninstall hooks whatever `allow` says. Only
  `[hooks]` rules on those (POL-78).
- `POL-13` With `lock` absent or false, `allow` is advisory: a non-matching
  `meld` is warned about but not refused. `lock` is the enforcement switch.
- `POL-37` When `meld` returns `SourceNotAllowed` (POL-11), the effective policy
  file path is printed to stderr as a hint so a developer behind a locked policy
  can locate the file that refused them.
- `POL-56` When `[sources].allow-local = false`, a local-path meld (identity
  prefixed `local/`, derived from an absolute path or `./`/`../` relative path)
  and a `file://` remote meld are refused under a locked policy (`lock = true`)
  regardless of `allow` patterns. The refusal names `allow-local = false` as the
  reason (distinct from the `SourceNotAllowed` pattern-miss message) and prints
  the policy file path as a hint (same POL-37 hint mechanism). With `lock`
  absent or false, `allow-local` has no effect regardless of its value.
- `POL-57` `[sources].allow-local = true` is the default and preserves the
  existing behavior: local-path and `file://` melds still require an `allow`
  pattern match when `lock = true` (POL-11 applies). Absent `allow-local` is
  equivalent to `allow-local = true`.
- `POL-70` `[sources].allow-insecure-transport = false` forbids the cleartext
  transports `http://` and `git://` for every source, whether or not `lock` is
  set. `meld` refuses such a spec before any clone (`InsecureTransportForbidden`,
  naming the scheme and printing the POL-37 policy path hint). Every git command
  `mind` runs (clone, fetch, ls-remote, and the submodule fetches and http
  redirects they make) is limited to https, ssh, and local paths through
  `GIT_ALLOW_PROTOCOL`, intersected with any value already in the environment,
  so a cleartext source registered before the policy fails to sync or upgrade
  rather than fetching. A policy that cannot be loaded is treated as forbidding
  cleartext for this restriction (POL-5). A git remote rewritten
  (`url.<base>.insteadOf`) to any other transport is refused too.
- `POL-71` `allow-insecure-transport = true` is the default: absent, `http://`
  and `git://` sources behave as they do with no policy.
- `POL-67` `allow`/`lock` matching (POL-10..13) is always performed on the base
  `host/owner/repo` identity, never on an extended instance identity carrying an
  item-link `#path` and/or consumer `@alias` suffix (composed as
  `host/owner/repo#path@alias`, see `Source::compute_name`, storage.md). This
  holds for every verb that consults the allowlist -- `meld` (POL-11), `learn`,
  `sync` (including auto-meld provisioning, POL-30..35), `upgrade`'s disposition
  check, and install-hook gating -- so a locked policy's decision to admit a
  repo carries forward to every item-link and/or aliased instance of that repo
  at every later lifecycle step, not just at the initial `meld`. Generalizes
  LNK-11, previously stated only for the `meld` call site, to the whole
  lifecycle. The `allow` patterns themselves are never altered: only the
  identity being matched against them is chosen.
- `POL-68` The base identity used for POL-67 matching is derived *structurally*,
  from the source's own `host`, `owner`, and `repo` fields
  (`Source::base_identity`), and never by scanning an identity string for the
  first `#`/`@` marker. `#` and `@` are suffix markers only by convention:
  `owner` and `repo` may legitimately contain them (a local path such as
  `/src/proj@v2/agents`), so a string scan both admits a source it must not (a
  directory named `blessed@evil` truncating to an allowed `blessed`) and refuses
  one it must (`local/proj@v2/agents` against a verbatim `allow` entry). A call
  site holding only a recorded source *name* (an installed item's `source`, an
  install target's `source`) resolves it through the registry to recover the
  structural base identity, and fails closed -- matching the recorded name
  verbatim, which no base pattern admits -- when no registered source has that
  name. `Policy::allow_matches` itself is a verbatim matcher that performs no
  truncation or normalization of its argument.
- `POL-69` `upgrade`'s disposition check (POL-67/POL-68) reports a locked-policy
  refusal for an installed item whose recorded source name matches NO
  registered source as its own outcome, distinct from a registered-but-refused
  source: the skip line says the source is not registered (not currently
  melded) and points at `mind introspect`, rather than the
  `SourceNotAllowed`-style "not permitted by the managed policy's allowlist"
  wording, which would misattribute the cause. The item is still not upgraded
  either way (POL-68's fail-closed behavior is unchanged): only the reported
  reason differs, so the operator is not sent looking at the allowlist for a
  source that was simply unmelded.

## Require pinned

- `POL-20` With `[sources].pinned = true`, every `meld` must resolve to a tag or
  ref pin (`--pin tag=<name>` / `--pin <commit>`, or a `[source]` pin directive that resolves
  to a tag or ref, see DSC-41); a floating branch (`--pin branch=<name>` or the
  default branch) is refused (`UnpinnedSourceForbidden`). A version pin counts
  as pinned under VER-100.
- `POL-21` With `pinned = true`, every `[sources].auto-meld` entry must declare a
  `tag` or `ref`, or a `version` accepted under VER-101. A policy whose
  `auto-meld` contains an entry with no pin or with `follow-branch` is invalid
  (POL-5) and is reported by `mind review --policy`.

## Auto-meld (org provisioning)

- `POL-30` `[sources].auto-meld` is a list of tables, each with `repo` (a repo
  spec as `meld` accepts: `owner/repo`, a URL, `git@...`, or a path) and an
  optional pin: `tag`, `ref`, `follow-branch`, or `version` (VER-101).
  `mind` provisions these by melding any that are not already melded. It is a base
  set, not an exclusive one: when `[sources].lock` is off the user may meld
  additional sources beyond it (POL-13); when locked, only `allow`-matching
  sources are permitted (POL-11).
- `POL-81` `auto-meld` and an entry's `follow-branch` are also accepted as
  `auto_meld` and `follow_branch`, the spellings before 1.0. Giving one key both
  ways in the same table is an invalid policy (POL-5).
- `POL-31` Every `auto-meld` entry must satisfy `allow` when `lock` is true,
  matched on the `host/owner/repo` identity derived from its `repo` spec (the
  same form POL-11 enforces at meld time, so a shorthand spec validates against a
  host-qualified pattern). An entry whose identity is outside the allowlist, or
  whose `repo` does not parse, is an invalid policy (POL-5).
- `POL-32` Auto-meld provisioning runs during `sync`, using each entry's declared
  pin. It is idempotent: an entry already melded at the declared pin is left
  unchanged. `auto-meld` may point at a curated super-source, which then discovers
  its nested sources (DSC-38). (Superseded for failure mode by POL-34.)
- `POL-33` The `tag`, `ref`, and `follow-branch` values in each
  `[[sources.auto-meld]]` entry are validated by the same `validate_ref_value`
  rule as `[source]` pin values declared in `mind.toml` (DSC-66). A value that
  begins with `-`, contains ASCII whitespace or control characters, or uses `..`
  is rejected as an invalid policy (POL-5). This prevents a hostile value such as
  `--upload-pack=...` from reaching the git subprocess.
- `POL-34` Auto-meld provisioning failures during `sync` are soft: a failure to
  provision an entry (e.g. the host is unreachable) is warned about on stderr
  naming the entry and the error, recorded, and the provisioning loop continues to
  the next entry. An entry whose repo is melded in another letter case (STO-105),
  under a name that `allow` does not match while `lock` is set, fails this way
  too, with its pin left alone: nothing would be fetched or installed for it.
  Sources already melded before the provisioning pass still sync normally. If any
  provisioning entry failed, `sync` exits non-zero after all sources have been
  synced, reporting the combined count of provisioning and per-source sync
  failures.
- `POL-35` When an auto-meld provisioning entry fails after `meld_recursive` has
  already pushed sources into the in-memory registry, the registry is rolled back
  to its pre-entry state before the soft-fail handler records the error. This
  prevents a subsequent `registry.save` from persisting a partial or failed entry
  alongside successfully provisioned ones.
- `POL-55` When an already-registered source's recorded pin differs from the
  `auto-meld` entry's declared pin, `sync` treats the discrepancy as pin drift
  and updates the recorded pin to the declared value; the subsequent per-source
  sync fetch for that source lands the new ref. The re-pin is reported in the
  sync output as `re-pinned <name> <old> -> <new>`. The declared pin was already
  validated by `validate_ref_value` at policy parse time (POL-33), so no
  re-validation is performed here. A failure during reconciliation is handled as
  a provisioning error per POL-34 (soft-fail: warn, record, continue, non-zero
  exit). An entry whose recorded pin already equals the declared pin is left
  unchanged. This supersedes the unconditional idempotency of POL-32: that rule's
  "already melded at the declared pin is left unchanged" wording now applies only
  when the recorded and declared pins match.
- `POL-58` An `[[sources.auto-meld]]` entry may declare `install = true` (boolean,
  default `false`). When `true`, after the source ends the sync registered -- by
  fresh provisioning, same-pin idempotent confirmation (POL-32), or pin-drift
  reconciliation (POL-55) -- `sync` installs every item the source offers headlessly
  (equivalent to `mind learn '<source>#*' --yes`). Repeat syncs are idempotent:
  already-installed items are skipped so no reinstall occurs. When `false` or absent,
  `sync` registers the source only and installs nothing; this is the default and
  preserves the existing behavior.
- `POL-59` Build hooks for items installed via the POL-58 pass are skipped by
  default, following the standard non-TTY skip path (HOOK-72). Setting
  `run-build-hooks = true` on the auto-meld entry enables them, equivalent to
  `--accept-hooks=build`. Install hooks follow the same non-TTY
  path: they are not prompted and are skipped in a non-interactive context.
  `[hooks]` settles both first: an entry whose source `accept` matches runs
  every hook with or without the key (POL-77), and the key on an entry whose
  hooks are forbidden makes the policy invalid (POL-78).
- `POL-60` Per-item install failures during the POL-58 pass are soft-failed in the
  same manner as provisioning failures (POL-34): each failed item is warned about on
  stderr (naming the entry and the item key), recorded, and installation continues
  for the remaining items and sources. Any item install failure causes `sync` to
  exit non-zero, combined with provisioning failures in the total reported.

## Schema evolution and min-mind-version

- `POL-61` The policy file may declare an optional top-level key
  `min-mind-version = "X.Y"` (or `"X.Y.Z"`) naming the minimum `mind` version the
  policy requires. When present it is checked BEFORE the strict `deny_unknown_fields`
  parse (POL-5): a permissive intermediate deserialization reads `min-mind-version`
  and ignores all other keys, the version comparison runs, and only on success does
  the strict parse proceed. The ordering ensures an old binary that does not yet know
  a new key still sees the version error rather than an opaque unknown-field error.
- `POL-62` If the declared `min-mind-version` exceeds the running binary version,
  `mind` returns `InvalidPolicy` naming the policy file path with the message:
  "managed policy requires mind >= <X.Y.Z>, running <current>; run `mind evolve`".
  This replaces the opaque unknown-field failure for schema-skew scenarios (see
  DSC-40 for the same gate on source `mind.toml` files; POL-5 for the fail-closed
  rule).
- `POL-63` A `min-mind-version` value that is not a valid dotted-numeric version
  string (e.g. `"not-a-version"`, `""`, `"1.x"`) is a hard policy-parse error
  (fail closed, consistent with POL-5). Format validation mirrors the source-side
  `min-mind-version` check (DSC-40).

## Policy file security

- `POL-64` When loading the SYSTEM policy file, `mind` checks the file
  and its parent directory for unsafe ownership or permissions. If either the policy
  file or its parent dir is group/world-writable (mode bits 0o022) or owned by a
  non-root uid (uid != 0), `mind` emits a warning to stderr naming the path and the
  problem (e.g. "warning: managed policy <path> is group/world-writable; a local
  user could alter enforced policy. chown root and chmod 644."). The warning is
  never a refusal: the policy loads and enforces regardless, so a misprovisioned
  fleet stays functional while the misconfiguration is visible. Each distinct
  warning prints once per process, however many times the command reads the
  policy. The `probe` TUI reads the policy before it takes the terminal, so a
  warning prints on the normal screen, and none print while it runs.
- `POL-65` The permission check (POL-64) is skipped when the policy was located
  via `$MIND_POLICY_FILE` (that path is user-trust by definition).

## Lobe lock

- `POL-40` With `[lobes].lock = true`, the effective agent homes are exactly
  `[lobes].targets`; `config lobes add` / `config lobes remove` are refused and
  the user's `lobes` (from `~/.mind/config.toml`) and `$MIND_AGENT_HOMES` are
  ignored. With `targets` absent under a lock, the lock pins `~/.claude`,
  whatever default lobe a variable names (CLI-170, CLI-307).
- `POL-41` With `[lobes].lock` absent or false, `[lobes].targets` is a base set
  the user extends: the effective agent homes are `targets` unioned with the
  user's configured `lobes` (the policy's targets are always present, and the user
  may add more). This mirrors `auto-meld` (POL-30): a policy-provided base that
  the user can add to when the corresponding lock is off.
- `POL-74` `config lobes list` and `config show` print the policy's lobes, each
  marked `(managed policy)`, before the configured ones (CLI-110, CLI-111). A
  lobe in both is printed once. Under a lock they print only the policy's, and a
  note says that `config.toml`'s and `$MIND_AGENT_HOMES` are not used, when
  the variable is set or the config names another lobe. With `--json` both add
  `policy_lobes` (objects like those of `lobes`, CLI-318) and `lobes_locked`;
  `lobes` stays what the config says.

## Hooks

A hook is a shell command a source supplies (install-hooks.md). By default the
user is asked before each one, and it is skipped with no terminal to ask on
(HOOK-20, HOOK-22). The `[hooks]` table settles that for the user. All three keys
are optional, and an absent one leaves the default as it is.

- `POL-77` `[hooks].accept` is a list of patterns in the `[sources].allow` form
  (POL-10), matched against the base identity (POL-67, POL-68) of the source that
  supplies the hook. A hook of a matching source runs without the prompt, with a
  terminal or without, as if `--accept-hooks` accepted its event (HOOK-150).
  This covers every event of the source and of its items: `install`, `update`,
  `uninstall`, `build`, and `items`. It holds wherever a hook would be asked
  about, `auto-meld` installs (POL-58), `hooks run`, and `auto-update run`
  (AUP-17) included. The plan (HOOK-180) lists the hook as `(accepted by the
  managed policy)`. A hook that a curator declares for a nested source (DSC-61)
  is accepted only when `accept` matches both the nested source and its
  curator, since the command is the curator's. A curator that is not melded any
  more matches nothing, and neither does a source that is not. The consumer's own
  `--install-hook` or `--uninstall-hook` command (HOOK-56, HOOK-59) follows the
  source it runs for.
- `POL-78` With `[hooks].lock = true`, only the hooks POL-77 accepts run. Any
  other is skipped, with a terminal or without, and `--accept-hooks` does not
  change that. A curated hook is skipped when either its source or its curator
  is not matched. With `accept` empty no hook runs at all. The skip is a note
  (`skipped <event> hook ... : the managed policy does not allow it`) and a hook
  record with the outcome `forbidden` (HOOK-160). It is not prompted for and not
  listed in a plan or a `--dry-run`. The command goes on without the hook, on
  every event: a tool installs unbuilt, and an item or source is removed without
  its uninstall hook. The hook stays pending, so it is offered once the policy
  allows it. `hooks run` on a source or item whose hooks are forbidden is refused
  before any hook runs (`HooksForbidden`, with the POL-37 hint), whatever the
  event, and so is a run in which only a forbidden curator's hooks are left. An
  `auto-meld` entry with `run-build-hooks = true` whose source `accept` does not
  match is an invalid policy.
- `POL-79` With `[hooks].allow-accept-hooks = false` (default `true`), a command
  given `--accept-hooks`, for any event and with `--dry-run` too, is refused
  before it does anything (`AcceptHooksForbidden`, with the POL-37 hint). The
  user can still accept a hook at the prompt. The commands `mind` prints for a
  skipped hook (HOOK-106, HOOK-200) then leave the flag out and say to run them
  from a terminal.
- `hooks list` shows what POL-77 and POL-78 settle for each hook (CLI-220).

## Binary self-update control

- `POL-51` The `[binary]` table in the managed policy controls the `mind evolve`
  command (and its `self-update` alias). A missing `[binary]` table, or a missing
  `self-update` key within it, leaves `evolve` unrestricted (default, unchanged
  behavior; POL-4 inert).
- `POL-52` `[binary].self-update = false` disables `evolve` entirely. Both
  `mind evolve` and `mind evolve --check` fail before any network call with a
  `SelfUpdatePolicy` error. Rationale: an organization that disables updates does
  not want version-nagging either.
- `POL-53` `[binary].self-update = "<version>"` pins the target to that version
  string, behaving exactly as if `--to <pin>` were passed (offline resolution;
  the GitHub API is not consulted for "latest"). The pinned version string is
  validated as a dotted numeric value (e.g. `"0.14.0"`) at policy-parse time
  (POL-5 fail closed); a leading `v` is stripped before validation. If the user
  also passes `--to V` where V differs from the pin, the command fails with
  `SelfUpdatePolicy` naming the conflict. `evolve --check` reports against the
  pinned version and respects the existing `PinnedBelowCurrent` no-downgrade logic.
- `POL-54` `[binary].self-update = true` is identical to the absent key: `evolve`
  is allowed to any version. It exists so a policy file can explicitly re-enable
  updates after a `false` entry in a layered deployment.
- `POL-66` The policy pin is an upper bound for `evolve`, not a fleet-version
  enforcement mechanism. When the running binary version is strictly above the
  policy pin (the `PinnedBelowCurrent` case: IT distributed a binary newer than
  the pin), `evolve` and `evolve --check` print a human-readable warning to stdout
  stating that the running version differs from the policy pin and that the pin
  does not downgrade (e.g. "warning: running <running> differs from the managed
  policy pin <pin>; the policy pin is an upper bound and does not downgrade").
  The warning is printed only in human mode; the `--json` path emits no warning
  text on stdout (the structured `outcome` field, e.g. `not-downgrading`, is the
  machine-readable detection hook for fleet skew monitoring). The exit code is
  unchanged (0) -- this is a visibility warning, not an error, and must not break
  an `evolve` invocation in a cron job.

## Validation (`mind review --policy`)

- `POL-50` `mind review --policy <path>` statically validates a managed policy
  file without cloning: it parses the TOML and rejects unknown keys (a parse
  failure is a hard error), then emits advisories for a policy that would block
  every meld (`lock = true` with an empty `allow`) or let org-provisioned sources
  float (`auto-meld` entries present with `pinned = false` and `lock = false`). It
  reports hard errors and advisories and exits 4 on a hard error, mirroring
  source review (CLI-130..133, CLI-308). The pinned-when-`pinned` (POL-21) and
  satisfies-`allow`-when-locked (POL-31) constraints are checked here too, against
  the policy's own declared `auto-meld` entries (a violation is a hard finding);
  the same constraints are also enforced live at meld time against whatever
  source is actually being melded.
- `POL-80` `mind review --policy` also reports the advisory
  `unpinned-accepted-hooks` when `[hooks].accept` is set and `[sources].pinned`
  is not: an accepted source on a branch runs whatever is pushed there, with
  nobody asked.
