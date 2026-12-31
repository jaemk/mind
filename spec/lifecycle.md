# Lifecycle

Install, upgrade, uninstall, and drift detection. Installs are transactional and
preserve the previous version until the new one is proven.

## Install

`install` materializes one catalog item into the store and links it into the
agent homes (a store-only tool is not linked; tooling.md TOOL-3).

- `LIFE-1` The new copy is built in a staging directory, and its `{{ns:}}`
  references are expanded there, before the live install is touched.
- `LIFE-2` A failure during staging or expansion (e.g. `BadReference`) aborts the
  install and leaves any previously installed version untouched.
- `LIFE-3` After staging succeeds, an existing store copy is moved aside into
  the transaction's trash (`<home>/.tmp/tx/<id>/<n>`), staging is moved into the
  store, and the symlink is ensured.
- `LIFE-4` A failure during the swap restores the previous version from the
  trash. On success the trash is emptied when the transaction commits
  (LIFE-59).
- `LIFE-5` Install records the item in the manifest: effective name, bare name,
  source, current commit, hash of the source content, store path, link path(s),
  and description.
- `LIFE-6` Re-installing an item replaces its store copy and link cleanly: the
  swap is idempotent for the same effective name, whose existing link is mind's
  own symlink into the store.
- `LIFE-40` The store copy is linked into every configured agent home (see
  STO-14). If any link cannot be created, the links already made and the store
  swap are rolled back. Uninstall removes the recorded link in every home.
- `LIFE-41` Before anything is staged or swapped, every planned link target is
  checked. A target that already exists and is not mind's own symlink (a regular
  file, a directory, or a symlink pointing outside the store) is the user's, so
  the install fails with `LinkOccupied` and touches nothing. A target that is
  absent, or is a symlink into the store (mind's own, e.g. a reinstall), is
  free to write. This keeps `learn` from silently deleting a user's file at the
  link path. The guard is overridable per install with force (`learn --force`,
  CLI-35): when forced, the check is skipped and the conflicting target is
  replaced. The error suggests `--force` except from `upgrade` and `introspect
  --fix`, which do not take it.
- `LIFE-67` A link belongs to one item. Before `learn` (and the installs `meld`,
  `sync`, and `curate` make through it) or `upgrade` changes anything, each
  item's planned links are compared with the links the manifest records for
  every other item, and with those planned by the other items of the same batch.
  The LIFE-41 check does not cover this, since another item's link is also
  mind's own. A match refuses the whole batch: with `AgentCollision` when both
  items are agents (NS-41), else with `LinkCollision`, which takes a declared
  `link` (DSC-72) at a path another item uses. The error names both items, their
  sources, and the link, and gives `mind forget <holder>` when the holder is
  installed, else a `mind learn` of one of the two. In an `upgrade` this covers
  an upstream edit that moves an item onto another's link, and the check comes
  after the pending report, as in LIFE-46. `learn --dry-run` and `upgrade
  --dry-run` refuse too. An item with the same stable identity (LIFE-10) is a
  re-install, not a match. Of two agents from different plugins of one
  marketplace, the later one is left out instead (MKT-23).
- `LIFE-42` A melded source's item file tree must not contain symlinks. During
  staging, `copy_recursive` uses `symlink_metadata` (which does not follow
  symlinks) and rejects any entry that is a symlink with an `ItemSymlink` error
  naming it. This prevents a crafted source from exfiltrating
  files outside the item tree or causing unbounded recursion via a symlink to an
  ancestor directory.
- `LIFE-68` `learn` (and the installs `meld`, `sync`, and `curate` make through
  it) and `upgrade` look for symlinks in every item of the batch, ignored entries
  aside (IGN-10), before changing anything. One refuses the whole batch with
  LIFE-42's error, so no item is installed ahead of the one that would fail.
  `learn --dry-run` and `upgrade --dry-run` refuse too.
- `LIFE-75` A file of the item that its owner may not write to installs, and
  keeps its mode, when tokens in it are expanded.
- `LIFE-52` The recursive item-tree walks (`copy_recursive` and
  `collect_files` in `install/`, and the `hash_path` walk in `hash.rs`,
  LIFE-34) are depth-capped at 128 nested directories, far above any real
  item layout. A deeper tree (a pathological or crafted source) fails with a
  structured `Io` error naming the offending path instead of overflowing the
  stack. LIFE-42's symlink rejection already prevents cycle-driven recursion;
  the cap covers plain deep nesting.
- `LIFE-65` An item-tree entry that is neither a regular file, a directory, nor
  a symlink (a FIFO, socket, or device node) fails the install copy
  (`copy_recursive`) and the content hash (`hash_path`) with an `Io` error
  naming the entry. The check is made from the file type before the entry is
  opened: opening a FIFO for reading blocks until a writer appears, so reading
  one would hang the command while it holds the lock. An entry the item's
  ignore set excludes (IGN-10) is skipped before the check, like any ignored
  entry.
- `LIFE-43` A forced install (`learn --force`, CLI-35) that replaces a
  pre-existing foreign target at one link path and then fails on a later link
  leaves every clobbered foreign target restored to its original content. Before
  a foreign target is replaced under force, it is moved into the transaction's
  trash in the item's mind home. On any failure during the link loop, each
  stashed target is renamed back to its original link path as part of the
  rollback (alongside removing the partial symlinks and restoring the store
  copy). On success, the trash is emptied when the transaction commits. The
  non-force path is unchanged: `ensure_unoccupied` prevents any foreign target
  from being touched, so no stashing is needed there.

- `LIFE-50` mind supports only unix-like platforms, where installed items are
  linked with real symlinks and the clobber guard (LIFE-41) recognizes its own
  links by them. A build for any other target stops with a compile error that
  names WSL, and `src/` holds no code for one.

## Upgrade

- `LIFE-10` upgrade matches each installed item to a catalog item by stable
  identity `(source, kind, bare_name)`, with the plugin for an item of a
  marketplace (MKT-23), not by effective name.
- `LIFE-11` An item is pending when its source-content hash changed, or its
  effective name changed (a namespace change), or its store copy is gone
  (CLI-271).
- `LIFE-12` An installed item with no catalog match is left alone by upgrade and is
  reported by introspect.
- `LIFE-13` Applying a content-only upgrade reinstalls under the same effective
  name (transactional swap).
- `LIFE-14` Applying a rename installs the new effective name first, then removes
  the old item via its file registry and re-keys the manifest entry. The old
  version is not removed until the new install succeeds.
- `LIFE-77` An upgrade whose install or update hook fails (HOOK-81, HOOK-125)
  leaves the version it was replacing as it was: the store copy, the links, and
  the manifest entry. This holds for a rename (LIFE-14) too, where the new
  version may have taken over the old one's link (an agent, NS-40). A foreign
  target replaced under force is put back as well (LIFE-43). What the hook
  itself put in place of a link is left there, unless such a target goes back
  to that path.
- `LIFE-15` The hash recorded and compared is of the source content, not the
  expanded store copy, so detection compares source with source.
- `LIFE-46` Before applying a rename (LIFE-14), `upgrade` looks up the rename's
  new effective key in the manifest. If an item is already installed under that
  key with a DIFFERENT stable identity `(source, kind, bare_name)` than the item
  being renamed, `upgrade` refuses with `UpgradeRenameCollision` -- naming the
  colliding key, the existing occupant's source, and the incoming (pre-rename)
  item and its source, plus both real remedies in its own message: `mind forget
  <item>` to remove the occupant, named by the key it is installed under now, or
  `mind unmeld <source>` of the incoming source and a new meld with `--namespace
  <prefix>` -- instead of evicting the occupant. `upgrade` ALSO refuses when two items in the SAME batch resolve to
  one target key with different identities (e.g. two sources each dropping
  their namespace prefix in one upgrade so both land on the bare key): the
  pre-existing-manifest check alone would pass both, since neither key is
  occupied yet, and the first install would then become the second's evicted
  "previous version". Both checks run after the pending report is printed
  (LIFE-51: a human run always sees the full pending list before an abort, not
  just the collision) but before any item in the batch is applied, so a
  detected collision leaves nothing changed. There is no single-item workaround
  that resolves the SAME-BATCH collision by scoping to one identity at a time:
  once the first `upgrade <item>` lands on the shared target key, the
  pre-existing-manifest check then refuses the second identity permanently --
  only the two remedies named in the error (`mind forget`, or re-namespacing
  with `mind meld -N`) actually clear it. This mirrors `learn`'s own collision
  guard (DEP-23): a third-party source's `mind.toml` edit must not let an
  upgrade silently delete a different, unrelated source's installed item -- no
  hook, no prompt.
- `LIFE-47` When applying a rename (LIFE-14) whose new install's links overlap
  the old item's links (e.g. an agent, which links under its bare harness name
  regardless of the item's effective name, NS-40), the old item's link removal
  excludes any link the new install already owns. This mirrors the in-place
  upgrade's own link cleanup (LIFE-13): without it, removing the old item's
  full link set would delete the link the new install just created, leaving no
  link on disk for a key the manifest claims is installed.
- `LIFE-48` A failure partway through applying a batch of upgrades (the
  `install_item`/`uninstall_item` calls for one item out of several pending)
  saves the manifest with every upgrade already applied in this pass before
  the error propagates, mirroring `learn`/`forget`'s own failure-path save.
  Without this, an earlier item in the same batch is correct on disk but
  unrecorded: a retry re-runs its install hook, and a completed rename's old
  entry is left pointing at removed paths. The same persist-before-propagate
  rule applies to a source's re-run install hooks (a source-level pass
  separate from the per-item loop) and to a re-meld's hook re-run: an earlier
  hook's recorded run must not be lost when a later hook in the same pass
  fails, or its side effect is silently re-offered next time (mirroring
  HOOK-53's item-level guarantee at the source level). When the save ITSELF
  also fails (the double-failure outcome, including `forget`'s own
  failure-path save), the root cause still propagates unchanged; the save
  failure is reported as a separate sanitized warning
  (not a second line starting `error: `, which would read as a second
  candidate for "the" error alongside the one `main.rs` prints for the
  propagated root cause) naming `mind introspect --fix` as the remedy for the
  resulting drift between disk and `manifest.json`.
- `LIFE-49` `sync --upgrade` forwards the same `--yes` the CLI already threads
  into `mind upgrade`/`mind forget` to the `--upgrade` pass, instead of forcing
  it off. `sync --upgrade --yes` therefore applies pending upgrades without
  prompting, exactly like `mind upgrade --yes` would after a `sync`; without
  this, `--yes` is silently dropped and a non-interactive `sync --upgrade` run
  either prompts (a TTY) or refuses (LIFE-45, `--json` or non-TTY) regardless
  of the flag.
- `LIFE-51` `upgrade`'s two `UpgradeRenameCollision` checks (LIFE-46) run AFTER
  the pending-upgrade report is printed, not before: a batch that hits either
  collision still shows the full pending list first, so a human run always
  sees what else was pending before the abort, rather than aborting on the
  collision line alone with no visibility into the rest of the batch. Both
  checks still run before any item in the batch is applied (LIFE-46), so a
  detected collision leaves nothing changed either way.

### Sources installed whole

- `LIFE-53` A source that is not profile-tracked (PROF-19), at least one of
  whose items is installed, is *whole-tracked* once every item in its catalog
  is installed: its registry entry records the bare `kind:name` keys of that
  catalog (`whole_snapshot`), `kind:plugin:name` for an item of a marketplace's
  plugin. An agent left out next to another plugin's (MKT-23) counts as
  installed here. This is checked after each `learn` or `meld`
  install (so the CLI-23 install-all offer, `learn '<source>#*'`, `learn '*'`,
  and `learn <source> --all` all record it) and at the start of `sync` and
  `upgrade`, before either fetches, so a source installed whole before this
  existed is tracked by its next `sync` or `upgrade`. A source that is
  profile-tracked is tracked by its profiles (PROF-21) instead.
- `LIFE-54` `upgrade` compares each whole-tracked source's catalog with its
  snapshot in the same passes that track profiles (PROF-21: plain `upgrade`,
  `upgrade --source`, `sync --upgrade`, `curate`; not `upgrade <item>` or the
  TUI's confirmed-key apply). A catalog item missing from the snapshot is new:
  the report lists it under `new items in sources installed whole`, and
  applying the upgrade installs it under `upgrade`'s gate through the `learn`
  path, dependency closure included. An installed new item joins the snapshot;
  one that is declined or fails stays out and is offered again. A new item that
  is already installed joins the snapshot without being offered, and so does an
  agent that is left out next to another plugin's (MKT-23), which the pass names
  once. A snapshot key no longer in the catalog is dropped; one without a plugin
  stands for the first item of its kind and name. An item the consumer `forget`s stays
  in the snapshot, so it is not offered again. A whole-tracked source with none
  of its items installed (every one forgotten) is no longer whole-tracked: the
  pass drops its snapshot and offers it nothing.
- `LIFE-55` `upgrade --skip-new` leaves every new item (LIFE-54) and every
  profile addition (PROF-21) out of the pass; the next `upgrade` offers them
  again. `upgrade --ignore-new` records them in their snapshot without
  installing them, so later passes do not offer them; `learn` still installs
  one. Each prints a note: the count skipped, or each ignored key with the
  source-qualified `mind learn '<source>#<key>'` that installs it. The two
  flags conflict. `sync --upgrade`
  takes both with the same meaning; on `sync` each requires `--upgrade`.
- `LIFE-56` Under `--json`, the `upgrade` result carries `new_items` (the new
  items it proposed) and `ignored_new_items` (those `--ignore-new` recorded),
  each entry an object with `key` and `source`; both are omitted when empty.

### Items a source dropped

- `LIFE-57` A source whose `mind.toml`, at the commit the source is on,
  declares `[source] prune = true` has its dropped items removed by the
  upgrade pass: every installed item of the source with no catalog item of
  the same stable identity (source, kind, bare name). This applies in every
  upgrade pass (`upgrade`, `upgrade --source`, `sync --upgrade`, `curate`,
  `auto-update`), narrowed by the pass's item filter, source scope, and key
  scope like the rest of it. A source that could not be scanned (CLI-211) or
  has no clone prunes nothing, nor does an item the managed policy keeps the
  pass from (POL-12). The report lists the items under `removed upstream, to
  prune`, the pass's confirmation covers them (`--yes` answers it), and they
  are removed after the pending upgrades are applied and before any profile
  or new-item additions (PROF-21, LIFE-54) are installed, each printing
  `pruned <key>`. No item uninstall hook runs: an item's hooks are read from
  its source's catalog (HOOK-82), which no longer lists it, as with `forget
  --dropped` (CLI-245). `prune` absent or `false` leaves dropped items
  installed, as before. Only items in the manifest are seen; files `mind` never recorded are
  the source's own to remove, for example in an update hook. The same
  declaration prunes the source's profile leftovers (profiles.md PROF-39).
- `LIFE-58` An item the pass prunes is not reported by VER-65 as a drop, and
  does not earn CLI-245's `mind prune` hint. Under `--json` the pruned keys
  are in the result's `removed` (in `sync --upgrade`'s result too), and an
  `upgrade` that pruned without installing anything has outcome `pruned`. A
  `--json` run without `--yes` that would prune refuses with
  `ConfirmationRequired` (LIFE-45), removing nothing.

## Non-interactive confirmation (`--json`)

- `LIFE-45` `--json` is always treated as a non-interactive session for a
  destructive confirmation, the same rule DEP-60 already establishes for
  `forget`'s dependent-item warning: a run with `--json` and no `--yes` refuses
  with `ConfirmationRequired` rather than falling through to a prompt (which
  `--json` cannot answer) or, worse, proceeding unprompted. This applies to
  `unmeld`'s multi-source and multi-item confirmations (CLI-28, CLI-21),
  `forget --unmanaged`'s single-item and bulk confirmations (UNM-5, UNM-8) --
  the worst case, since an unmanaged item is the user's own file or directory,
  not a mind-owned symlink -- `upgrade`'s apply confirmation (LIFE-14),
  `learn`'s dependency-closure confirmation (DEP-31: a `learn` whose closure
  pulls in dependencies beyond the explicit selection), and `evolve`'s
  binary-swap confirmation. The message names `--yes` and no terminal, which
  would not help. A text-mode run without a TTY refuses the same way
  (CLI-259), so neither `upgrade`'s nor `learn`'s confirmation is answered by
  EOF from a pipe.

## Uninstall

- `LIFE-20` Uninstall removes exactly the paths in the item's file registry (its
  links, then its store copy), then deletes the manifest entry.
- `LIFE-21` Removing a path that is already absent is not an error.
- `LIFE-44` Before removing any path from the file registry, `uninstall`
  verifies that each store path is lexically under the mind store root
  (`<mind_home>/store`) and that each link path is lexically under one of the
  configured agent home (lobe) roots or another lobe recovery trusts (LIFE-61).
  A lobe read only from an extra home's `manifest.json`, `sources.json`, or
  clones is not one. A path that does not satisfy this check is
  skipped with a stderr warning naming the path; it is not removed. `..`
  components in a recorded path are treated as a violation regardless of the
  apparent `starts_with` result. This prevents a doctored manifest from causing
  `forget` to delete files outside mind's ownership. One exception: an absolute
  link path outside every lobe (its lobe was removed from config after install)
  is still removed when it is a symlink into a store; a file, directory, or
  other symlink there is skipped with the same warning. An in-place `upgrade`
  removing the old links the new copy no longer owns applies the same check
  (HARN-28 names the ones it keeps).
- `LIFE-69` Uninstall leaves a recorded link path alone, with a stderr warning
  naming it, when something else took the link's place: a file, a directory, or a
  symlink to something outside every store. It is the user's. The rest of the item
  is removed. This holds for each verb that uninstalls (`forget`, `prune`,
  `unmeld`, a renaming `upgrade`). A symlink to the item's own copy
  (`.../store/<kind>/<name>`) in a mind home that is gone is `mind`'s, made before
  the home moved, and is removed. So is one that reaches a store through another
  spelling of its home. Any other symlink whose target is gone is the user's: the
  target may be on a volume that is not mounted.

## Drift (introspect)

- `LIFE-30` A recorded link that is missing on disk is reported.
- `LIFE-70` A recorded link path that holds something else (LIFE-69) is reported
  as a `replaced-link` issue, with or without `--fix`, which does not touch it. A
  symlink there to the item's copy in a mind home that is gone counts as a missing
  link: it is a `missing-link` issue, and `--fix` makes it again. That repairs the
  links after the mind home is moved to another directory.
- `LIFE-31` An installed item whose stable identity no longer matches any catalog
  item is reported as no longer present upstream.
- `LIFE-32` An installed item whose catalog match now has a different effective
  name is reported as a namespace change, directing the user to upgrade.
- `LIFE-33` An installed item whose source-content hash differs from the recorded
  hash is reported as drifted, directing the user to upgrade.
- `LIFE-71` A symlink in a lobe's kind directory that no installed item records and
  that points at a store copy which is gone is reported as a `leftover-link` issue.
  `forget` leaves one in a lobe it cannot write (LOBE-6). `--fix` removes it, or
  leaves it reported where it still cannot be written. A link into the store of a
  mind home that has no `manifest.json` now (a volume that is not mounted) is not
  one.
- `LIFE-34` The source-content hash walk (`hash_path` / `collect_files` in
  `hash.rs`) uses `symlink_metadata` (which does not follow symlinks) at every
  step. A symlink entry is included in the hash by its relative path and its
  link-target string, so a retargeting is detected and a symlink cycle cannot
  cause unbounded recursion or a stack overflow.
- `LIFE-35` Each entry in the directory hash uses length-prefixed fields (8-byte
  LE u64 for path length, then path bytes, then 8-byte LE u64 for content
  length, then content bytes) and a 1-byte type tag (`F` for a regular file,
  `S` for a symlink). Together these ensure that distinct `(type, path, content)`
  triples always produce distinct byte streams: a file named `"symlink:foo"` and
  a symlink named `"foo"` with the same target cannot collide, and two entries
  `("ab", "c")` and `("a", "bc")` cannot collide. Single-file and single-symlink
  hashes also carry a type-tag prefix so a symlink hash is always distinct from a
  regular-file hash with matching bytes. Note: this framing change alters every
  stored hash; after upgrading `mind`, all previously-installed items will report
  drift on the next `recall` or `upgrade` run until they are re-installed or
  upgraded (a one-time event).

  File contents are streamed into the hash, not held in memory, so hashing an
  item costs a fixed read buffer rather than the item's total size. A file's
  content length is taken from its metadata before the read and checked
  against the bytes read. On a mismatch (the file changed during the read) the
  file is read once more, and a second mismatch fails with an `Io` error
  naming the file rather than hashing a torn read. The read stops one byte past
  the stated length, so a file that keeps growing cannot keep the hash reading.
  Entries are hashed in `(type tag, path)` order. On unix, a path and a
  symlink target contribute their raw bytes, so a rename or retarget between
  two names differing only in invalid UTF-8 bytes changes the hash, and the
  order never depends on directory-listing order. Off unix they contribute
  their lossy UTF-8 form. For valid UTF-8 names the raw bytes are the UTF-8
  bytes, so those hashes are unchanged; an installed item containing a
  non-UTF-8 name or target reports drift once after upgrading `mind`. The
  stat fingerprint (TUI-72) reads paths and targets the same way.
- `LIFE-66` A regular file with any execute bit set is hashed under the type
  tag `X` instead of `F`, in both the directory and the single-file hash. The
  install copy preserves permission bits (tooling.md), so an upstream
  `chmod +x` (or `-x`) with unchanged content is a content-hash change that
  `upgrade` offers and `introspect` reports. A non-executable file keeps the
  `F` tag, so its hash is unchanged; an installed item holding an executable
  file reports drift once after upgrading `mind`, until it is upgraded. Off
  unix, where there is no execute bit, every regular file is tagged `F`.

## Recovery after interruption

- `LIFE-59` Each mutating command (and each TUI action) runs one transaction,
  opened under the exclusive state lock. Before each store swap, link creation,
  link removal, or forced foreign-target stash, the transaction appends an
  intent to a durable journal (`.tx-journal.json`) and syncs it. The journal is
  a log: a `{"version": 2}` line, then one JSON line per recorded intent,
  undone intent, or commit decision, so recording a step costs one sync however
  many came before. A last line with no line end is an append the interruption
  cut short, before the step it announces began, and is ignored. The
  directories the steps changed are synced once each, before the commit
  decision; until then the journal undoes a step whether or not it reached the
  disk. The journal lives in the mind home of the transaction's first change,
  so work confined to an extra home writes nothing in the default home
  (HOME-1). A replaced path is moved into a
  transaction-unique trash (`<home>/.tmp/tx/<id>/<n>`) rather than deleted, so
  every intent can be undone, and undone again after an interrupted undo.
  Each item install or uninstall is a savepoint: its failure undoes only its
  own intents (LIFE-4, LIFE-43). An upgrade's removal of links the new copy no
  longer owns, and of a store copy left in the home its source moved from
  (HOME-8), is recorded the same way. A failed command rolls back everything
  since the last manifest save.
- `LIFE-72` Before the commit decision, the contents of every store copy the
  transaction put in place are synced too: each regular file, then the
  directories that name them, so a power cut after a command reported an item
  as installed does not leave it with empty or missing files. What a build or
  install hook wrote in the store copy is included. A symlink is not followed,
  and a file or directory the user cannot read is passed over. A sync that fails stops the
  command before its commit decision, and the next command rolls the changes
  back (LIFE-61).
- `LIFE-73` A read-only directory in a store copy or a clone, e.g. one a build
  hook made (Go's module cache is read-only), does not stop `mind` from replacing
  or removing it: the owner's access is restored where the system refuses. A
  store copy that is moved keeps the mode of its top directory. A symlink is not
  followed.
- `LIFE-74` What a command replaced and cannot delete after its commit decision,
  e.g. because a hook made files as another user, is left in the trash with a
  warning that names it. The command succeeds, and the journal is removed.
- `LIFE-76` Undoing an install deletes its staged copy, so a failed one, e.g. for
  an install hook that fails, leaves nothing under `.tmp/staging`. A mutating
  command first deletes what an interrupted one left there, in every configured
  home.
- `LIFE-60` A manifest save inside a transaction is its commit point: every
  changed home's manifest is recorded in the journal, then the commit decision,
  then each manifest is published and the trash is emptied. Before the
  decision, recovery undoes the recorded intents in reverse order; after it,
  recovery finishes publishing every recorded manifest and empties the trash,
  so a save spanning multiple homes is all or nothing. An interrupted recovery
  can be retried without losing a pre-existing foreign target or a committed
  item.
- `LIFE-61` Before reading or changing state, CLI commands, the TUI, and
  `auto-update run` detect an unfinished journal in any configured home and
  recover it while holding the exclusive state lock; a dry run refuses with
  `recovery-pending` instead. Recovery validates every recorded path before
  touching any: it must lie inside a configured home's store or `.tmp` tree,
  or a known lobe, with no symlinked ancestor escaping that root. A move ends
  in a store or `.tmp` tree, and one out of a lobe only into the trash; a link
  target lies in a store; a manifest destination is a configured home's
  `manifest.json`. A known lobe is one of: a configured lobe; the lobe of a
  default-home source as resolved now (LOBE-3); the lobe recorded on an item in
  the default home's `manifest.json`; or a lobe listed under the `known-lobes`
  config key. Before an install journals a link into the lobe of an
  extra-home source, it records that lobe under `known-lobes`, and `config
  show` lists the key. Recovery does not read lobes from an extra home's
  `manifest.json` or `sources.json`, or from its clones' `[source] lobe`.
  Whoever can write the home can write those files, the same as the journal.
  A journal of schema version 1, one JSON document rewritten for each step, is
  recovered the same way. A journal that is invalid, unreadable, oversized, or
  names a path outside those roots fails closed with `transaction-journal`, is
  retained for diagnosis, and the error says how to discard it.
- `LIFE-62` Hooks run inside the transaction are recorded when they start and
  finish. Their external side effects are not undone or replayed: when
  recovery rolls back a transaction with a hook that had started and not
  finished, it names the hook (HOOK-205) so the user can inspect its effects.
- `LIFE-63` Recovery is verified by killing the real binary at each journaled
  step (`MIND_TEST_CRASH_AT`, debug builds only): upgrades, a forced `learn`
  over a foreign target, and an upgrade spanning two homes. After each crash,
  recovery is itself killed at each of its steps and retried, and the tests
  assert the manifest entries, store copies, links, and foreign targets are
  consistent and no journal or trash is left.
- `LIFE-64` A mind that predates journals ignores them, so after an
  interruption it can change state before a journal is recovered. Recovery
  acts only on the state the transaction left. Each recorded manifest notes
  the file it replaces (absent, or its length and hash), and every manifest
  is published only if each destination still holds that or already holds
  the recorded bytes. Each recorded move notes the identity of what it moved
  (device and inode, on unix), and a rollback first replays every undo step
  against the current files; a step that would act on an entry the
  transaction did not put there stops it before anything changes. Either
  check failing leaves the journal in place and reports `transaction-journal`
  (`manifest-journal` for a per-home manifest journal).
- `LIFE-78` What a hook changed is not another mind's change (LIFE-64). When a
  hook ends, the transaction takes a file the hook put in place of a store copy
  (`sed -i`) for that copy, and forgets the steps at a link the hook put
  something else in place of, so a rollback, or a recovery after a later
  interruption, undoes the rest and leaves what the hook put there. Where the
  link had itself replaced a foreign target (LIFE-43), a rollback deletes what
  the hook put there and puts the target back. The journal does not record those
  paths, since a crafted one could then have a lobe entry deleted (LIFE-61): a
  recovery stops at such a path, as at any it cannot account for (LIFE-64).
