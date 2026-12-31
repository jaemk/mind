# Absorb

Status: done. An agent home often holds skills, agents, and rules that `mind`
did not install: files a user wrote by hand, or items another installer dropped
in (unmanaged.md UNM-1). `forget --unmanaged` (UNM-7) deletes them; `absorb` is
the constructive inverse. It claims one unmanaged item into a version-controlled
source the user owns and installs it through the normal managed path, so a
hand-written item becomes a first-class `mind` item that syncs, upgrades, and
forgets like any other. `absorb` never copies an item into the store as a
sourceless orphan: the file is moved into a real source so the user properly
manages their personal items, and the lobe path is reoccupied by a managed link.

"item", "source", "store", "link", and "lobe" are as in [README.md](README.md).
Unmanaged items, their detection, and single-ref resolution are defined in
[unmanaged.md](unmanaged.md). The user config file (`config.toml`) is defined in
[storage.md](storage.md).

## What absorb does

- `ABS-1` `mind absorb <ref>` resolves `<ref>` to a single unmanaged item by the
  UNM-4 rules (an exact `kind:name`, a kind prefix disambiguates, a glob is
  rejected, a source-qualified ref never matches). It moves that item's lobe
  entry into the destination source at the convention path for its kind
  (`skills/<name>/`, `agents/<name>.md`, `rules/<name>.md`,
  `commands/<name>.md`, `workflows/<name>.js` (WF-50), relative to the source
  root or its first scan root, DSC-50), commits it (ABS-5), melds the source
  if it is not yet registered, and `learn`s the item. The lobe path is then
  occupied by a managed link, not the user's own file. Every linked kind can
  be absorbed (skills, agents, rules, commands, and workflows, CMD-8); tools
  are never linked into a lobe (TOOL-3) and so are never unmanaged. A glob ref
  is an error (`InvalidItemRef`); bulk absorb is not offered. So is a ref to an
  item `mind` installed (`AbsorbManaged`), which names the item's source.
- `ABS-8` After absorb the item is an ordinary managed item: it is recorded in the
  manifest keyed `kind:effective-name` with the destination source as its source
  and its file registry (storage.md), and it participates in `sync`, `upgrade`,
  and `forget` like any installed item. Its effective name follows the
  destination source's prefix (namespacing.md) when one
  is in effect.

## Choosing the destination

- `ABS-2` The destination source is resolved from, in precedence order, the
  `--to <path>` flag, the `MIND_ABSORB_TO` environment variable, then the
  `absorb-to` key in `config.toml` (CLI-171). The first one set wins; a later
  source is not consulted.
- `ABS-3` When none of the three (ABS-2) is set and the run is interactive,
  `absorb` prompts for a destination and offers the built-in `~/.mind/personal`,
  creating that directory and initializing a git repository in it if it does not
  exist; with `--yes` it takes that one without asking. A non-interactive run
  (non-TTY, or `--json`) with no destination configured is an error
  (`NoAbsorbDestination`) naming the three ways to set one, with `--yes` or
  without, and changes nothing, since there is no safe default to assume
  silently.
- `ABS-4` When the destination was resolved interactively (ABS-3), and only then,
  `absorb` offers to save the chosen path as `absorb-to` in `config.toml`. On yes
  it writes the key (creating the config if absent, STO-15); on no it leaves the
  config unchanged. A destination supplied by `--to`, `MIND_ABSORB_TO`, or an
  existing `absorb-to` is used as-is and prompts no save.
- `ABS-15` A destination from any of ABS-2 and ABS-3 is made absolute before it is
  used or saved: a leading `~` is the home directory, and a relative path
  (including a bare `lib`) is taken from the working directory.
- `ABS-9` `absorb`'s help text and documentation state the three ways to set the
  destination and their precedence (`--to` over `MIND_ABSORB_TO` over the
  `config.toml` `absorb-to` key).

## The move

- `ABS-5` The destination must be a git repository so the moved item sits at a
  resolvable commit for meld, pin, and learn. The built-in `~/.mind/personal` is
  created and initialized on demand (ABS-3); a `--to` / `MIND_ABSORB_TO` /
  `absorb-to` path that is not a git repository is an error. After moving the item
  in, `absorb` stages and commits it in the destination repo with a default
  message (`absorb <kind>:<name>`) so the source has a clean recorded commit before
  it is melded or synced. When the destination has the same content committed
  already, there is nothing to commit, and `absorb` goes on.
- `ABS-16` When the destination is already a source linked to that directory, its
  recorded commit becomes the one `absorb` made, so the item is recorded at the
  commit that holds it.
- `ABS-13` The commit (ABS-5) records only the absorbed item's path. Other
  changes in the destination repo, staged or not, are neither staged nor
  committed by `absorb`.
- `ABS-14` A lobe entry that is itself a symlink (UNM-1) is absorbed by its
  target's content. A symlink anywhere inside the item's tree is refused (the
  same rule `learn` applies, LIFE-42) before anything is written to the
  destination, so `absorb` never copies a link's target into the destination
  repo or commits it.
- `ABS-6` When the destination source already contains an item at the same
  convention path (`kind:name` collision), `absorb` errors and changes nothing,
  unless `--force` (`-f`) is given, which overwrites the destination path. A bare
  absorb never silently clobbers existing source content.
- `ABS-7` An unmanaged item may occupy more than one lobe (UNM-1). `absorb` takes
  the content from one occupied path; because `learn` relinks the item into every
  configured lobe (STO-14), `absorb` removes the item's other unmanaged copies so
  the managed link can take their place. Because this deletes the user's own files,
  `absorb` lists what it will move and which stray copies it will delete and
  prompts `[y/N]` once before acting. `--yes` (`-y`) skips the prompt; a non-TTY
  run without `--yes` refuses with `ConfirmationRequired` and changes nothing. On
  decline nothing is moved or deleted.
- `ABS-17` What would keep the `learn` step from installing the item is refused
  before anything is changed: a destination the locked managed policy does not
  allow (`SourceNotAllowed`, POL-11, POL-12), and an item whose name from the
  destination is installed already, from whatever source, or that the destination
  has installed under an older name (`AbsorbNameTaken`, naming the installed item,
  its source, and the `mind forget` that clears the way), since `learn` leaves an
  installed item alone (CLI-275, CLI-321).
- `ABS-18` The first scan root (ABS-1) has to be one a scan accepts (DSC-52): an
  absolute root, and one that leads out of the destination by `..` or through a
  symlink, is `InvalidRoot`, and nothing is changed. A root that does not exist
  yet is created. The destination itself may be spelled through a symlink.
- `ABS-10` `absorb` is transactional in spirit: a failure before the `learn`
  completes (a bad destination, a collision without `--force`, a declined prompt,
  a commit or meld error) leaves the original lobe entry in place and the manifest
  unchanged, so a failed absorb never loses the user's file. When the copy or
  the commit fails, the destination is put back too: what `--force` was to
  overwrite is as it was, uncommitted edits included, and nothing stays staged.
  A file that cannot be put back stays under the mind home, in a place a warning
  names.
  A destination `mind.toml` that cannot be read or parsed is reported before
  any item files are changed or any commit is made.
- `ABS-11` Under `--json`, `absorb --yes` emits exactly one structured result
  object (CLI-153) with `action: "absorb"`, `target` set to the resolved item
  ref, `outcome: "absorbed"`, and a `key` field set to the effective `kind:name`
  the item is now managed under. Without `--yes`, `absorb --json` refuses with
  `ConfirmationRequired` (json mode is non-interactive, ABS-7) and writes
  nothing to stdout.
- `ABS-12` When the meld or the `learn` step fails, `absorb` restores the original
  lobe entry from its backup (ABS-10), exactly as it was (a symlink entry is
  restored as the same symlink, not a copy of its target), and additionally unwinds what it can of
  the earlier steps: a destination source that was melded by this absorb call
  (rather than already registered) is unregistered again, best-effort. The
  destination commit (ABS-5) is never reverted, because the destination repo
  belongs to the user; instead the commit is named in a warning so the residue
  is visible rather than silent. The error of the step that failed is what
  propagates.
