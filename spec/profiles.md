# Install profiles

An install profile is a named set of a source's items, declared by the source
maintainer in `mind.toml` and selected by the consumer at `meld` or `learn`. The
model is cargo's feature flags: profiles compose by including one another, a
`default` profile applies unless the consumer opts out, and naming a profile adds
to `default` rather than replacing it.

```toml
[profiles]
default = ["basic"]
basic   = ["skill:review", "skill:test", "rule:style"]
full    = ["basic", "agent:*", "skill:deploy"]
all     = ["*"]
```

```sh
mind meld owner/repo                        # installs basic (via default)
mind meld owner/repo --profile full         # default + full
mind meld owner/repo --no-default-profile --profile full
mind learn owner/repo --profile full        # enable full on an already-melded source
mind learn owner/repo --profile             # list the source's profiles
mind recall --profiles owner/repo           # same, with each profile's install state
mind forget owner/repo --profile full       # disable it again
```

## Declaration

- `PROF-1` A source declares profiles in a `[profiles]` table in its root
  `mind.toml`. Each key is a profile name; each value is an array of members.
  `[profiles]` is metadata, like `[source]`: it does not make the `mind.toml`
  authoritative, and it composes with whatever discovery is in effect
  (convention, `[[items]]`, `[discover]`, `--add-root`, a plugin manifest's own
  items, MKT-15). A member can only reach an item the source offers, so a
  profile never widens the source's export control.
- `PROF-2` A profile name matches `[a-z0-9][a-z0-9_-]*` and is at most 64 bytes.
  Any other name, including one carrying `:`, is a `MindToml` error. The syntax
  rule is what makes a profile name safe to print unsanitized and lets PROF-3
  tell a profile member from an item member.
- `PROF-3` A member is one of:
  - an item pattern `kind:name`, where `kind` is an item kind word and `name` is
    a bare name or a glob over bare names (`agent:*`, `skill:pdf-*`),
  - `"*"`, every item the source offers,
  - a profile name (no `:`), which includes that profile's members.

  An item pattern splits at its first `:`, so `command:frontend:build` is the
  `command` named `frontend:build`. Item patterns are in source truth: a namespace in effect for the source is
  applied at install (as DSC-63 does for `install-items`), never written in the
  profile. A member with an unknown kind word, or a profile-name member that is
  not a key of the table, is a `MindToml` error.
- `PROF-4` Profile inclusion is acyclic. A cycle, including a profile that lists
  itself, is a `MindToml` error whose message names the cycle (`full -> basic ->
  full`).
- `PROF-42` The table's inclusion closures are bounded: when the profiles
  reachable from each profile, summed over every profile, exceed 1,000,000,
  the table is a `MindToml` error naming the bound. Expanding every profile
  (`--all-profiles`) and `review`'s profile lint therefore stay bounded on a
  source-controlled table. The cycle check (PROF-4) runs first.
- `PROF-5` A profile's expansion is the union of its item patterns' matches and
  the expansions of the profiles it includes. An exact item pattern (no glob
  metacharacters) naming an item the source does not offer is `BadReference`
  when the profile is expanded, at `meld` or `learn`; it cannot be caught at
  parse time, since it needs the catalog. `upgrade` (PROF-43) and `curate`
  (PROF-27) skip the source's profiles instead. A glob pattern
  that matches nothing is not an error, so a source can keep `agent:*` before it
  ships an agent; `review` reports it (PROF-30).
- `PROF-6` Installing a profile installs each item of its expansion through the
  ordinary `learn` path, so the dependency closure (DEP-30/31) and the collision
  checks (CLI-33) apply unchanged. A closure item is not a profile member; it is
  installed on behalf of the member that pulled it in and carries that member's
  install reason (PROF-20).
- `PROF-7` The `default` key names the profile that is enabled when the consumer
  names none and does not opt out (PROF-10). Its value follows PROF-3. A source
  whose `[profiles]` has no `default` keeps the CLI-23 install-all offer, and its
  profiles are opt-in only (a flag, or the PROF-13 picker).
- `PROF-8` Profiles are read from the root `mind.toml` only. A scoped item
  `mind.toml` (HOOK-131) declaring `[profiles]` is a `MindToml` error, and a
  plugin or marketplace manifest declares none. An item-link instance
  (spec/item-link.md) is a single item, so `--profile`, `--no-default-profile`,
  and `--all-profiles` on an item link are a usage error.

## Selection at meld and learn

- `PROF-9` `meld <repo> --profile <NAME>` enables the named profile in addition
  to `default`. The flag is repeatable and accepts a comma-separated list. The
  CLI-23 install offer then covers the expansion of the enabled set instead of
  the whole source, with the CLI-23 gate unchanged: one preview and one prompt on
  a TTY, `--yes` installs without prompting, a non-TTY run without `--yes`
  is refused (CLI-306).
- `PROF-10` `--no-default-profile` removes `default` from the enabled set. With
  no `--profile`, nothing is offered for install: the source is registered with
  no profile enabled, and `meld` names `mind learn <source> --profile <name>` as
  the way to install later.
- `PROF-11` `--all-profiles` enables every declared profile. An item in no
  profile is still not installed by it; `learn --all` (CLI-36) remains the
  whole-source form. `--profile` alongside `--all-profiles` is accepted and
  redundant, and `--all-profiles` enables `default` even alongside
  `--no-default-profile`.
- `PROF-12` When the source declares `default`, a plain `meld` (no profile flag)
  offers the `default` expansion instead of every item. The preview names the
  enabled profiles, lists the other declared profiles, and names `--profile` /
  `--all-profiles`, so the consumer sees what is not being installed.
- `PROF-13` An interactive first `meld` with no profile flag, no `--learn`, and
  no `--yes`, of a source that declares profiles but no `default`, asks which
  profiles to enable before the install preview. Typed names are the enabled
  set, the same as `--profile <names>`, and the install offer covers their
  expansion (PROF-9). An empty answer keeps the CLI-23 install-all offer
  (PROF-7). An undeclared name is `ProfileNotFound`, not a re-prompt. A source
  that declares `default` is never asked: its plain `meld` goes straight to the
  PROF-12 preview.
- `PROF-14` `--profile` values are checked against PROF-2's syntax before the
  clone, so a malformed name (`InvalidProfileName`) does not leave a registered
  source behind. A well-formed name the source does not declare is
  `ProfileNotFound`, raised after the clone, whose message lists the declared
  profiles or says the source declares none. As with an unmatched `--learn`
  pattern (CLI-236), the source stays melded and nothing from it is installed.
- `PROF-15` `--profile` and `--all-profiles` compose with `meld --learn`
  (CLI-236): the install batch is the union of the profile expansion and the
  `--learn` matches, under one preview and one prompt. Both conflict with
  `--register-only`.
- `PROF-16` A re-meld (CLI-12) with no profile flag re-applies a
  profile-tracked source's recorded set (names still declared); `default` is
  not re-added unless it is recorded, so an earlier `--no-default-profile`
  holds. A re-meld with profile flags of a source that is not profile-tracked
  applies them as a first meld does. On a profile-tracked source the flags
  replace the recorded set (PROF-40).
- `PROF-17` `learn <source> --profile <NAME>` installs the named profile's
  expansion for an already-melded source and adds it to the recorded set.
  `<source>` is a source selector as in CLI-36. `learn <source> --all-profiles`
  does the same for every declared profile. `learn` enables only what it names:
  it never adds `default`, and `--no-default-profile` on `learn` changes nothing
  (it prints a note). `--all` conflicts with `--profile` and `--all-profiles`.
  The gate is `learn`'s, including the dependency-closure confirmation and
  `--dry-run`.
- `PROF-18` Under `--json`, the `meld` and `learn` result objects carry a
  `profiles` array of the enabled profile names, for `learn` including those
  enabled earlier (PROF-17).

## Recording

- `PROF-19` A source installed through a profile is *profile-tracked*: the
  registry entry records the enabled profile names (`default` by name, so a
  later change to its members is tracked like any other) and a snapshot of the
  bare `kind:name` keys the enabled set expanded to when last applied. A source
  with neither field, including every source registered before this feature and
  one installed by the CLI-23 install-all offer, is not profile-tracked and none
  of PROF-21..24 applies to it. Both fields are optional additions to
  `sources.json` and need no schema bump (STO-50).

  The enabled set is recorded only when the batch is applied (`--yes`, a
  confirmed prompt, or nothing left to install, in which case it is recorded
  without a prompt). A declined or refused `meld` records nothing and leaves the
  source untracked. Only keys that actually installed enter the snapshot, so a
  member that failed, that managed policy skipped, or whose name an item of
  another source has (CLI-275) is offered again later. A member installed under
  an older name (CLI-321) is one that installed.
- `PROF-20` A manifest entry installed by a profile (as a member or as a closure
  item, PROF-6) records the profile names it was installed for. A `learn` of the
  item by an exact (non-glob, non-`--all`) ref marks it explicit, keeping the
  profile names, and so does enabling a profile over an item that was already
  installed by hand. The reasons survive a content upgrade and a rename. PROF-25
  reads these reasons to decide what disabling a profile removes.

## Tracking

PROF-21..24 run in a source-scoped upgrade pass: plain `upgrade`, `upgrade
--source <filter>` (CLI-244), `sync [source] --upgrade`, and `curate`'s upgrade
change (CUR-6). They do not run for `upgrade <item>` (with or without
`--source`) or the TUI's confirmed-key apply, since an addition is never an item
the user named.

- `PROF-21` `upgrade` re-expands each profile-tracked source's enabled set
  against the current catalog. An item in the new expansion and not in the
  snapshot is pending: the upgrade report lists it as an addition naming its
  profile, and applying the upgrade installs it under `upgrade`'s gate. An
  addition the consumer declines stays out of the snapshot and is offered again
  next time. `--skip-new` and `--ignore-new` apply to additions (LIFE-55).
- `PROF-22` An item in the snapshot that is no longer in the expansion is
  reported once as having left its profile and removed from the snapshot. The
  departure is persisted even when the upgrade itself is declined. The item is
  then a profile leftover (PROF-37) when it qualifies: the pass prunes it when
  its source declares `prune` (PROF-39), and the report says `to prune`;
  otherwise it stays installed and the report names `mind forget <key>`
  (shell-quoted, CLI-225) when the item was installed only for profiles.
- `PROF-23` An item the consumer `forget`s stays in the snapshot, so `upgrade`
  does not offer it again while it remains a member. Only a member the
  maintainer adds after the snapshot was taken is offered. This differs on
  purpose from a curator's `install` (CUR-4), which re-proposes any declared
  item that is not installed.
- `PROF-24` An enabled profile the source no longer declares is removed from the
  recorded set with a warning naming it, and its former members are reported
  per PROF-22.
- `PROF-43` A source whose enabled set does not expand (PROF-5) does not fail an
  upgrade pass. The pass warns, naming the member, and skips PROF-21..24 and
  PROF-39 for that source without recording anything, so the pass after the
  maintainer's fix tracks every change since. The source's installed items, and
  every other source, upgrade as usual. A pass with nothing else pending reports
  the source as not checked, as CLI-211 does, instead of up to date (`--json`
  outcome `incomplete`), and `--dry-run` lists it under `Could not check` and in
  `unscannable`. `introspect` reports it as a `profiles-not-expanded` issue.

## Disabling

- `PROF-25` `forget <source> --profile <NAME>` removes NAME from the recorded set
  and forgets each installed item whose recorded reasons (PROF-20) are only
  profiles that are no longer enabled and that is not marked explicit. An item
  another installed item depends on is kept and named (DEP-60), and keeps its
  disabled reason so it is not later mistaken for a hand-installed item. An
  explicit item that loses all its profile reasons stays installed as explicit.
  The preview and confirmation are `forget`'s glob gate (CLI-42), which prompts
  only when more than one item would be removed. The snapshot is recomputed from
  the remaining enabled set; if that expansion fails (a maintainer's broken
  table), `forget` warns, keeps the old snapshot, and still disables the
  profile. Disabling the last enabled profile clears both recorded fields.
  Disabling a profile that is not enabled changes nothing. Disabling `default`
  is `--profile default`.

## Pruning to the enabled set

A consumer's enabled set can get leaner without `forget --profile`: the
maintainer shrinks a profile or `default` (PROF-22, PROF-24), a re-meld names a
smaller set (PROF-40), or a curator entry lists fewer profiles (PROF-41). The
items only the old set wanted are then leftovers, which `prune` removes.

- `PROF-37` A *profile leftover* of a melded source is an installed item of
  that source that records profile reasons (PROF-20), is not marked explicit,
  is still offered by the source, and is not in the expansion of the source's
  enabled set: its recorded names the source still declares, or none for a
  source that is not profile-tracked. A candidate another installed item
  depends on is not a leftover (DEP-60), so a closure item of a member that
  stays enabled is kept. Neither is a candidate a member of that expansion
  requires (DEP-1, DEP-4), even a member not installed yet (a PROF-21
  addition), since installing that member would bring it back. A member the
  consumer forgot (PROF-23) requires nothing here, and neither does an addition
  that the pass records with `--ignore-new` (LIFE-55). An addition whose name an
  item of another source has is not recorded (PROF-19), so what it requires
  stays. An item the source no
  longer offers is a dropped item (CLI-245), not a leftover. A source whose root
  `mind.toml` no longer declares any profile has no leftovers, since dropping the
  table says nothing about which items a consumer wants. When the enabled set
  does not expand (an exact member naming no item, PROF-5), the source has no
  leftovers either.
- `PROF-38` `prune [<source>]` removes each matched source's profile leftovers
  alongside its dropped items (CLI-261), under the same confirmation. A
  leftover is still offered, so its uninstall hooks run under `prune`'s hook
  consent (`--accept-hooks`, CLI-250). A source whose enabled set does not
  expand is warned about and keeps its items.
- `PROF-39` An upgrade pass that tracks profiles (unscoped or source-scoped,
  as PROF-21..24) prunes the profile leftovers of each source that declares
  `[source] prune = true` (LIFE-57), with the same scope, policy, and clone
  conditions. The report lists them under `no longer in the enabled profiles,
  to prune`; the pass's confirmation covers them, their uninstall hooks join
  its hook plan, and each prints `pruned <key>`. A leftover is not upgraded
  first. Under `--json` the pruned keys are in `removed`. A source without
  `prune` keeps its leftovers until `mind prune`.
- `PROF-40` A re-meld with profile flags of a profile-tracked source replaces
  its recorded set with the flags' set, computed as a first meld computes it
  (PROF-9..11): `default` unless `--no-default-profile`, plus each
  `--profile`, or every profile under `--all-profiles`. `learn <source>
  --profile` remains the form that adds to the set (PROF-17). Applying the
  install records the new set exactly; the snapshot keeps the keys still in
  the new expansion plus those just installed. Each installed member of the
  new expansion is tagged with the profiles it is in now (PROF-20), as is each
  installed closure item with the profiles of the members reaching it (PROF-6), and an
  item's reasons then lose the names no longer enabled when another remains,
  so a later `forget --profile` (PROF-25) reads current reasons. A set left empty clears
  both recorded fields, as PROF-25 does. Nothing is uninstalled by the
  re-meld: it prints how many leftovers (PROF-37) the source now has and
  names `mind prune <source>` (shell-quoted, CLI-225), and also `mind
  upgrade` when the source declares `prune` (PROF-39). Under `--json` the
  result lists them in `profile_leftovers` instead. A declined re-meld
  records nothing (PROF-19).
- `PROF-41` On a curator-owned source (STO-82), the profile-routed entry's
  enabled set is the source's whole recorded set: applying its `curate`
  change (PROF-27) records the entry's set exactly, as PROF-40 records a
  re-meld's, disabling a recorded profile the entry no longer lists, whether
  the curator dropped it or the consumer enabled it with `learn --profile`.
  For a source that declares `prune`, applying a change that disables a
  profile also runs the source through the same run's upgrade pass (CUR-6),
  which prunes the leftovers this leaves (PROF-39); otherwise they stay until
  `mind prune`. `curate` prints PROF-40's leftovers note after its upgrade
  pass, so it names only the leftovers that pass kept; under `--json` the
  result document lists them in `profile_leftovers`.

## Curators and dump

- `PROF-26` A `[discover].sources` entry may set `profiles = ["<name>", ...]` and
  `default-profile = false` as the install directive for the nested source,
  applied by the install flow exactly as PROF-9 and PROF-10 apply the flags.
  `profiles` with `install = true` is a `MindToml` error (as DSC-64 is for
  `install-items`); `profiles` with `install-items` installs the union. An
  `install = true` entry whose nested source declares `default` offers the
  `default` expansion, the same as a plain `meld` of it (PROF-12). An entry with
  `install-items` and no `profiles` keeps the DSC-62 path even when the nested
  source declares `default`. A profile name the nested source does not declare
  is `BadReference` at meld.
- `PROF-27` `curate`'s `install` change (CUR-4) covers an entry's profiles: it
  proposes the members missing from the source's snapshot (PROF-21, PROF-23),
  together with any of the entry's `install-items` that are not installed, as
  one change, and applying it records the entry's profiles on the source
  (PROF-41). An entry whose members are all installed but whose enabled set
  differs from the recorded one proposes a change that only records it. A
  change that disables a recorded profile says `disables <names>`. A newly
  listed entry routed to
  profiles installs through them at registration (CUR-3). An entry whose
  profile selection is invalid (an undeclared name, or an exact member naming
  no item) is skipped with reason `profile-selection-invalid` (CUR-15) rather
  than failing the run.
- `PROF-28` `dump` emits each profile-tracked source's enabled profiles as
  `profiles = [...]`, with `default-profile = false` when `default` is not
  enabled, plus `install-items` (DSC-62) for the source's installed items
  outside the recorded snapshot that are marked explicit or were installed only
  for profiles not enabled now (PROF-24), which no emitted profile would bring
  back. `default` is left out of the list when another profile is in it (PROF-9
  adds it), and named when it is the only one: an entry with an empty list keeps
  the DSC-58/62 path (PROF-26) and would not enable it. `dump` reads the
  recorded state only and never re-expands against the catalog.
  `--whole-sources` (DUMP-3) is unchanged and emits no profile keys.

## Display and review

- `PROF-29` `probe --no-tui` and `recall --sources` list each source's declared
  profiles and mark the enabled ones; a source with no profiles adds nothing.
  `--json` carries `profiles` as an object of profile name to its declared
  members, plus an `enabled_profiles` array: on each source object for `recall
  --sources` (where `profiles` therefore means the declared table, not the
  recorded enabled list), and on each item row for `probe`, whose rows of a
  source without profiles carry neither key. `recall <item>` names the profiles
  an installed item was installed for. The `probe` TUI shows the same and
  toggles profiles from the source details dialog (TUI-78).
- `PROF-30` `review` reports PROF-2..4 violations (`invalid-profile`) and an
  exact member naming an item the source does not offer (`bad-profile-member`,
  PROF-5) as hard findings, and a glob or `*` member matching nothing
  (`empty-profile-member`) or a profile whose expansion is empty
  (`empty-profile`) as advisories.

## Discovering profiles after meld

- `PROF-31` `recall --profiles [<source>]` lists the declared profiles of each
  melded source that declares any, or of the one source named by a CLI-36
  selector. Each profile shows its name, marked `(enabled)` when it is in the
  recorded set, its members as declared, and `<n>/<m> installed`, where `<m>`
  is the size of its expansion against the current catalog and `<n>` how many
  of those items are installed from this source. A profile whose expansion
  fails (PROF-5) shows the error in place of the count. Each profile that is not
  enabled also shows its `mind learn <source> --profile <name>` command (the
  source shell-quoted, CLI-225). With no selector and no source declaring
  profiles, it says so; a selected source that declares none is reported the
  same way. An unknown or ambiguous selector fails as for `learn <source>
  --profile` (PROF-17). `--profiles` conflicts with `--sources`, `--tree`, an
  item argument, `--kind`, and `--source`.
- `PROF-32` Under `--json`, `recall --profiles` emits the CLI-167 envelope
  around an array with one object per listed source: `source`, and `profiles`,
  an array of objects carrying `name`, `enabled`, `members` (sanitized), and
  either `items` (the expansion's effective keys), `installed`, and `total`, or
  `error` when the expansion fails.
- `PROF-33` `learn <source> --profile` with no value, and no named profile and
  no `--all-profiles`, prints the PROF-31 listing for that source and installs
  nothing; under `--json` it emits PROF-32's document. An empty `--profile`
  value given alongside named profiles is ignored.
- `PROF-34` The profile header that `meld`, a re-meld, and `learn <source>
  --profile` print before installing (PROF-12) names the profiles enabled once
  the install is applied, including those recorded earlier unless it replaces
  them (PROF-40), and the declared profiles that are not enabled together with `mind recall --profiles <source>` and `mind
  learn <source> --profile <name>`, so the line is still actionable after the
  meld finishes, including when nothing was installed (PROF-10).
- `PROF-35` A profile install says what it is doing before it resolves: outside
  `--json`, `meld`, a re-meld, `learn <source> --profile`, and `curate` print
  `resolving profile(s) <names> of <source> ...` first, naming the enabled set
  the install resolves. Resolution scans the catalog once
  for all members, and the members install in one `learn` pass over their
  combined closure, so the time grows with the number of members rather than
  with its square.
- `PROF-36` The PROF-31 listing prints one block per profile: a heading line
  with the name and the installed count, the counts aligned across the
  source's headings, then indented `members:`, `error:`, and `enable:` lines.
  The members and the error wrap at the output width under a hanging indent,
  breaking only between members or words; the `enable:` command stays on one
  line so it copies whole. The width is `COLUMNS` when set, else the terminal's
  width when stdout is one, else 80, and never below 40.

## Out of scope

- Per-profile hooks or profile-conditional item content. A profile selects
  items; it does not change them. A hook can read the enabled profiles from its
  environment and branch on them itself (HOOK-140).
