# Unmanaged lobe items

Status: done. An agent home (lobe) often holds skills, agents, and rules that
`mind` did not install: files a user wrote by hand, or items installed by other
means. `mind` surfaces these *unmanaged* items in `recall` and `probe` so the
listing reflects everything the agent actually sees, and lets `forget` remove one
after a distinct confirmation that names it as not managed by `mind`.

"item", "source", "store", and "link" are as in [README.md](README.md). The
manifest and its per-item `links` are defined in [storage.md](storage.md).

## Detection

- `UNM-1` An *unmanaged item* is an entry in a configured agent home's kind
  directory (`skills/<name>/`, `agents/<name>.md`, `rules/<name>.md`,
  `commands/<name>.md`, `workflows/<name>.js`, WF-50) whose path is not a
  managed link, i.e. not recorded in any manifest item's `links` (storage.md
  STO-21). Its kind is the directory's kind and its name is the entry name
  (the basename, with a trailing `.md` stripped for an agent, rule, or
  command, or `.js` for a workflow). A skill entry must be a directory (or a
  link resolving to one). An agent, rule, command, or workflow entry must
  be a regular file or a link resolving to one. A dot-entry (`.git`,
  `.DS_Store`, `.draft.md`) is not an item, as in the catalog scan, so `forget
  --unmanaged` never removes one. A managed link occupies its path, so a
  given path is either managed or unmanaged, never both. Tools are never
  linked into an agent home (tooling.md TOOL-3), so unmanaged detection covers
  every linked kind: skills, agents, rules, commands, and workflows
  (commands.md CMD-8). `mind` scans every configured lobe (`Paths::agent_homes`,
  STO-14); an item present in more than one lobe is one logical item that
  records each occupied path.
- `UNM-9` An unmanaged lobe item whose name, once derived from its filename,
  fails the standard item-name safety check (empty, `.`, `..`, or otherwise
  unsafe) is skipped, not surfaced as an absorbable or listable item. This
  matters because a naive suffix strip has no such check built in: a lobe file
  literally named `...js` (or `...md`) strips to the unsafe name `..`, `..js`
  to `.`, and `.js` to the empty name. Each of those is a string a caller joins
  onto a directory to build the destination path (ABS-1), the store path
  (`store/<kind>/<name>`, storage.md) and the staging/backup paths, so the
  "item" names the directory that holds every OTHER item of its kind. The
  check is the same predicate the catalog scan applies to a source-declared
  name (discovery.md DSC-96), applied to every kind's derived name, so a skill
  directory whose name carries a blocked code point is skipped too.
  Detection reports and continues, the same per-entry severity DSC-96/DSC-102
  give a hostile catalog-scanned name: the scan prints one warning naming the
  kind and the sanitized derived name, then keeps going, so one hostile entry
  never takes the rest of the listing down with it. The skipped entry is
  simply absent from the scan's result, so a ref naming it -- `absorb <ref>`
  (absorb.md ABS-1), `forget <ref>`, or `forget --unmanaged` with no ref
  (UNM-4/UNM-7) -- resolves to nothing (`NotInstalled`), the same as any other
  name nothing matches, whether or not `--yes`/`--force` is given. A verb that
  scans is therefore unaffected in its own success (only the one entry is
  missing from its output), and a verb that does not scan unmanaged items at
  all keeps its stable schema untouched: `recall --json` lists sources only
  (UNM-2) and `introspect` reads the manifest, neither one emitting the
  warning. The interactive `probe` TUI treats a failed unmanaged scan as
  non-fatal like every other snapshot failure (UNM-6); with UNM-9 a per-entry
  skip rather than a whole-scan failure, that path is no longer even reached
  for this cause. Nothing removes the entry: `mind` cannot name it safely, so
  clearing it is a manual filesystem operation.

## recall

- `UNM-2` `recall` (the no-argument status view, CLI-70) lists unmanaged items
  after the melded sources, in a clearly labeled group ("unmanaged: not installed
  by mind"), one row per item showing its `kind:name` and the lobe path(s) it
  occupies. They are shown by default (no flag needed); `--kind` filters them as
  it filters managed items, and `--source` excludes them (they have no source).
  `recall --json` is unchanged: it lists sources only (CLI-73), so its schema
  stays stable; unmanaged items are exposed machine-readably by `probe --json`
  (UNM-3).

## probe

- `UNM-3` `probe` includes unmanaged items in its listing and its substring
  search (CLI-85 matches their name), in a synthetic group distinct from any
  source. The human listing marks each unmanaged row, and `--json` carries it with
  `unmanaged: true` and a null `source` and `hash`. `--kind` filters; `--source` excludes
  them. This is the non-interactive listing; the interactive TUI node is UNM-6.
- `UNM-6` The interactive TUI (tui.md) shows unmanaged items under an "unmanaged"
  group node that is browsable, searchable, and selectable like a source's items,
  with the same forget action (UNM-4/5) available from it.

## forget

- `UNM-4` `forget <ref>` whose ref resolves to an unmanaged item removes the lobe
  entry itself (the directory, file, or foreign link); there is no store copy or
  manifest entry to remove, and the manifest is left unchanged. Removal of a
  file-based item refuses a directory that replaced the file after discovery.
  An unmanaged item is matched only by an exact ref (its `kind:name`), never by a glob: a broad
  `forget '*'` removes managed items only and never deletes a user's own files.
  When a bare name matches both a managed and an unmanaged item, the managed
  `forget` ambiguity rules apply (CLI-40): a kind prefix disambiguates.
- `UNM-5` Removing an unmanaged item always prompts first, regardless of count,
  and the prompt states explicitly that the item is not managed by `mind` and that
  removal deletes the user's own file or directory (not just a symlink). `--yes`
  proceeds after that statement; a non-TTY run without `--yes` refuses with
  `ConfirmationRequired` and removes nothing. The clobber/`--force` flags
  (LIFE-41) do not apply, since nothing is being overwritten.
- `UNM-7` `forget --unmanaged [<ref>]` scopes the removal to unmanaged
  items only (UNM-1): the deliberate opt-in inverse of the default (UNM-4), where
  a glob matches managed items only. With a glob `<ref>` it removes every matching
  unmanaged item; with an exact `kind:name` it removes that one; with no `<ref>` it
  removes every unmanaged item across the configured lobes (STO-14). A kind prefix
  composes with the glob (`--unmanaged 'skill:*'`). Managed items are never matched
  in this mode, so it cannot delete a `mind`-installed link or store copy. A
  `<ref>` that matches no unmanaged item is `NotInstalled`. With no `<ref>` and no
  unmanaged item there is nothing to do, which is not an error: it says so and
  exits 0 (`no-op` under `--json`), as `forget --dropped` does (CLI-245).
- `UNM-8` A removal under `--unmanaged` keeps the UNM-5 safety contract
  for every matched item: it lists the matched items and confirms once before
  removing any, stating they are not managed by `mind` and that removal deletes the
  user's own files or directories (not symlinks). `--yes` (`-y`) skips the prompt; a
  non-TTY run without `--yes` refuses with `ConfirmationRequired` and removes
  nothing. The manifest is left unchanged (UNM-4) and the clobber/`--force` flags
  do not apply.
