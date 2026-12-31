# Within-source dependency resolution

Status: done. Installing a selected subset of a source's items pulls in the
other items in that source those items reference, so a partial `learn` installs a
working set rather than a dangling one.

## Overview

An item can reference a sibling in the same source: most commonly a skill names a
specific agent profile it expects to exist. The Claude harness resolves that name
at runtime, so the referenced sibling must also be installed or the reference
dangles. References are already declared with `{{ns:name}}` tokens (see
namespacing.md), so they are the dependency edges.

When `learn` installs every item of a source, the references are satisfied for
free and nothing extra is needed. The work here is for a *partial* selection:
`learn skill:review` should also bring in the agent that `review` references, and
that agent's references in turn, to the full closure. Resolution is computed by
analyzing references, stored as a graph, and used two ways: to show the user a
dependency tree before installing (from `learn` and from the interactive TUI),
and to install the closure in a dependency-first order.

The rest of this document states these rules normatively. A dependency target is
identified by stable identity `(source, kind, bare_name)` (see namespacing.md).

## What a dependency is

- `DEP-1` An item's dependencies are its intra-source references: each sibling
  named by a `{{ns:name}}` token (NS-10) appearing in a file where the token
  expands is a dependency. A token expands in a file when the file has a
  markdown extension, or the item is of the `workflow` kind, or the file is on
  the item's NS-57 `expand:` list (NS-53). A skill that references an agent
  profile is the common case; a workflow referencing a sibling via its own
  `.js` file is another (WF-25). A `{{ns:}}` token in a file the gate does not
  admit -- an ordinary non-markdown bundled file, a shell script, a data file --
  forms no dependency edge, matching install, which never expands a token there
  either (NS-53).
- `DEP-2` Dependencies are intra-source only. A `{{ns:}}` token never crosses
  sources, so resolution stays within the one source and never pulls an item from
  another source. Of the plugins of a marketplace, which share a source, a
  reference names an item of its own first (MKT-24).
- `DEP-3` A `{{ns:name}}` token resolves to the sibling(s) whose bare name is
  `name`; each such sibling is a dependency (normally exactly one). Resolving by
  bare name mirrors token expansion (NS-11), so installing the dependency makes
  the runtime reference resolve.
- `DEP-4` An item may declare explicit dependencies with an optional `requires`
  key in its frontmatter (the `SKILL.md` for a skill, the `.md` for an agent or
  rule): a whitespace-separated list of intra-source refs, e.g.
  `requires: skill:x agent:y`. It is a top-level scalar, read by the same
  scalar-only frontmatter reader as `description` (DSC-21); the list form is a
  single string split on whitespace, not a YAML sequence. An item's dependency set
  is the union of its `requires` entries and its `{{ns:}}`-derived siblings (DEP-1),
  deduped by stable identity, so the existing closure, tree, order, and prompt
  (DEP-10..41) apply unchanged over the combined edges. Absent `requires` means no
  explicit dependencies. Unlike a `{{ns:}}` token, `requires` is pure metadata: it
  is not rewritten into the item body, it only adds a dependency edge.
- `DEP-5` A `requires` entry is an intra-source ref (DEP-2), `kind:name` or a bare
  `name`, resolved against siblings the same way an item ref resolves (a bare name
  matches across kinds with the standard ambiguity rules, a `kind:` prefix narrows,
  CLI-1/CLI-2). It names the sibling by bare name, mirroring `{{ns:}}` resolution
  (DEP-3), so a prefix in effect applies at install. A source-qualified ref
  (`owner/repo#name`) is rejected: `requires` never crosses sources.
- `DEP-6` A `requires` entry that resolves to no sibling (a typo, an unknown item,
  an ambiguous bare name, or a source-qualified ref) is an error (`BadReference`)
  at install, the same validation a `{{ns:}}` token receives. `review` (CLI-131)
  reports an unresolved `requires` entry as a hard error. One exception, at
  install time only: in a single-skill item-link instance (item-link.md LNK-7) a
  `NoMatch` entry cannot resolve however the repo is laid out, so there it is
  dropped with a warning and a durable record rather than failing the install
  (LNK-18, LNK-19). `review` is unaffected, and correctly so: it scans the whole
  repo (CLI-131), so its catalog holds the siblings a link instance's does not.
- `DEP-7` The install-time `BadReference` for a bad `requires` entry names its
  specific cause, not the blanket "does not match any item": a malformed ref
  reports it "is not a valid item ref", a source-qualified ref "crosses sources;
  a requires entry is intra-source only" (DEP-5), a bare name matching several
  kinds without a qualifier "is ambiguous across kinds; add a kind qualifier",
  one only several other plugins of a marketplace have names that cause
  (MKT-24), and only a genuine miss keeps "does not match any item". This
  mirrors the causes `review` already distinguishes (CLI-131), so the install
  error and the review finding agree instead of the install path collapsing them
  into one wording. It is the `requires` counterpart of the `{{tools:name}}`
  cause split (tooling.md TOOL-17).
- `DEP-8` A path token (tooling.md TOOL-10..12, resources.md RES-10) appearing
  in a file where it expands (the DEP-1 gate) is also a dependency edge, so a
  partial `learn` installs the tools and resources an item's tokens point at
  rather than leaving the expanded path naming an empty store location.
  `{{tools:name}}` depends on the sibling tool `name`, `{{resources:name}}` on
  the sibling resource `name`, and `{{path:kind:name}}` on the sibling of that
  kind. A bare `{{path:name}}` depends on the one sibling named `name`; when
  several kinds match it forms no edge, since install rejects it as ambiguous
  (TOOL-18). `{{self}}` names the item itself and forms no edge. Like every
  other edge, these stay within the one source (DEP-2).

## When resolution applies

- `DEP-10` Resolution applies when `learn` selects a proper subset of a source's
  items. When the selection already covers all of that source's items (e.g. `'*'`
  or `'owner/repo#*'`, CLI-31), resolution is a no-op for that source: every
  referent is installed regardless.
- `DEP-11` Resolution is transitive: the dependencies of a dependency are included
  as well, to the full closure. The closure is computed per source over that
  source's selected items.
- `DEP-12` An item with no `{{ns:}}` tokens, path tokens (DEP-8), or
  `requires` entries has no dependencies. A selection whose
  items reference nothing installs exactly the selected set, unchanged from a
  source with no references.

## The dependency graph

- `DEP-20` Resolution produces a dependency graph: nodes are items keyed by stable
  identity `(source, kind, bare_name)`, and an edge points from an item to each
  item it depends on (DEP-1). The explicitly selected items are the graph roots.
- `DEP-21` The graph is stored so it yields both forms without re-analysis: (a) a
  tree rooted at each selected item with its transitive dependencies as
  descendants, for display; and (b) a topological order, dependencies before
  dependents, for the install.
- `DEP-22` References may form a cycle. Resolution visits each item once and
  terminates. In the display tree, a reference back to an item already on the
  current path is shown as a marked back-edge rather than expanded again; in the
  install order, the members of a cycle are placed in a stable order (their
  discovery order).
- `DEP-23` An item of the closure that is already installed is shown in the tree
  marked as already installed and is not re-installed; only not-yet-installed
  items in the closure are installed. It counts as installed when the manifest
  has it under whatever name (CLI-321), or has an item of another source under
  its name (CLI-275).

## `learn`

- `DEP-30` When `learn` pulls in dependencies (DEP-10), it installs the whole
  closure as one operation, dependencies before dependents (DEP-21). The collision
  check (CLI-33) runs over the full closure, not just the explicit selection.
- `DEP-31` When the closure adds items beyond the explicit selection, `learn`
  prints the dependency tree (DEP-21), distinguishing explicitly selected items,
  pulled-in dependencies, and already-installed nodes, and prompts before
  installing; `--yes` (or a `[y/N]` yes) confirms. When the closure adds nothing,
  `learn` installs directly with no prompt (CLI-30 behavior is unchanged). Under
  `--json` the prompt cannot be shown, so this consent is non-interactive
  (LIFE-45): `learn --json` of an item that pulls in dependencies without `--yes`
  refuses with `ConfirmationRequired` rather than installing the closure
  unprompted. A non-TTY text run without `--yes` refuses the same way (CLI-259).
  On a TTY the prompt is the unified plan (HOOK-180), which also lists the
  closure's item hooks.
- `DEP-32` `--dry-run` (CLI-32) renders the same dependency tree and lists the full
  closure that would be installed, and installs nothing.

## Interactive TUI (`probe`)

- `DEP-40` Choosing to install an Available item (TUI-20) shows its dependency tree
  (DEP-21) in the confirm step before applying, with the same selected /
  dependency / already-installed distinction as DEP-31.
- `DEP-41` Confirming installs the whole closure in dependency-first order (DEP-30);
  declining installs nothing.

## forget warns about dependents

- `DEP-60` `forget` of a single installed item computes its installed *dependents*:
  the items whose dependency set (DEP-4) includes the item being removed, over the
  graph of installed items (the manifest plus each item's catalog edges). When any
  exist, `forget` lists them and warns that removing this item breaks them (their
  `{{ns:}}` or `requires` reference to it will not resolve), then prompts `[y/N]`
  before removing anything. `--force` (or a global `--yes`) proceeds without the
  prompt; a non-TTY run without `--force`/`--yes` refuses (`ConfirmationRequired`)
  and removes nothing. The item is still removed when confirmed: `forget` does not
  cascade to dependents (it warns, it does not remove them) and does not remove the
  item's own dependencies (DEP-50). The check is for a single-item `forget`; a glob
  `forget` keeps its existing multi-item confirmation (CLI-42).
- `DEP-65` An installed item that depends on a sibling that is not installed is
  named, with the sibling and the `mind learn` command that installs it:
  - `forget` and `prune` warn on stderr about each item they leave depending on
    one they removed, whatever selected it. A single-item removal confirmed at
    the DEP-60 prompt has already listed them.
  - `upgrade` warns on stderr about each item it upgraded whose new version
    depends on one, after installing what the pass adds.
  - `introspect` reports it as a `missing-dependency` issue on the dependent, with
    or without `--fix`, which installs nothing. An item that is not at the version
    its source offers is skipped, since the catalog has the references of another
    version than the installed one.

  A dependency another source's installed item provides under the same
  `kind:name` counts as installed.

## recall --tree

- `DEP-61` `recall --tree` renders installed items as a dependency forest: each
  root is an installed item that no other installed item depends on, with its
  transitive dependencies nested beneath it (the DEP-21 tree form), and a cycle is
  broken with a marked back-edge rather than expanded again (DEP-22). An optional
  `recall <item> --tree` scopes the forest to one item's subtree. Items reachable
  only as a dependency appear nested under their dependents, not as their own root.
  Installed membership is matched by stable identity (source, kind, and bare
  name), so when two melded sources both offer the same unprefixed name and one
  copy is installed, the uninstalled twin is not a node: the item appears once,
  with edges from the installed source. An item whose rename `upgrade` has not
  applied yet (its source's prefix changed) is a node with its edges, shown
  under the name it is installed under. The graph of DEP-60 and of the profile
  leftovers (PROF-37) is the same one.
  A source whose catalog cannot be scanned produces a warning on stderr.
  The forest keeps edges from readable catalogs and includes manifest items
  absent from the graph as individual roots with no recorded dependencies.

## Non-interactive probe shows the tree

- `DEP-62` Non-interactive `probe` (`--no-tui`, a non-TTY stdout, or
  `--json`) always renders the dependency relationships, cycle-safe (DEP-22). The
  human listing nests each item's transitive dependencies beneath it (DEP-21)
  rather than a flat list (CLI-80). `probe --json` (CLI-84) adds a `dependencies`
  field to each row, the list of that item's direct dependency keys (effective
  `kind:name`), so a consumer can reconstruct the graph and detect cycles itself;
  the JSON stays flat adjacency rather than a nested tree.

## recall --tree --json

- `DEP-63` `recall --tree --json` emits the installed dependency forest (DEP-61)
  as structured JSON instead of the human rendering. The output is the CLI-167
  envelope, `{"schema": 1, "items": [...]}`, whose `items` are the root nodes
  (the DEP-61 roots: installed items no other installed item depends
  on, including the promoted representative of any all-cycle component, so every
  installed item appears). Each node is an object
  `{"key": "<kind:installed_name>", "dependencies": [<node>, ...]}` whose
  `dependencies` are its child nodes, nested to full depth. A reference back to an
  item already on the current path (a cycle, DEP-22) is emitted as a leaf
  `{"key": "...", "cycle": true}` and not expanded again. `recall <item> --tree
  --json` emits the single subtree node for that item, its fields beside
  `"schema": 1` (CLI-270).
  Manifest-only roots use the same object shape with an empty `dependencies`
  array. Catalog scan warnings stay on stderr.
  This is the nested-tree counterpart of the human `recall --tree` (DEP-61); the
  flat-adjacency form stays `probe --json` (DEP-62).

## Bounded rendering

- `DEP-64` Every dependency tree/forest renderer -- `Resolution::render_tree`
  (DEP-21), `InstalledGraph::render_forest` / `render_subtree` (DEP-61), and
  `InstalledGraph::forest_nodes` / `subtree_node` (DEP-63) -- renders a given
  node's full subtree at most once per call. The first time a node is reached,
  it expands normally. Any later time the *same* node is reached in that same
  call -- via a different branch of the same tree, a different root in a
  forest, or the structured JSON equivalent -- it is rendered as a leaf marked
  `(seen)` (text) or `{"seen": true}` (JSON) instead of being expanded again.
  This is distinct from the `(cycle)` / `{"cycle": true}` back-edge marker
  (DEP-22): a cycle is a reference back to an item still on the current
  ancestor path; `seen` is a node whose rendering already finished elsewhere.
  Without this bound, a source-controlled diamond-shaped reference graph (an
  item reachable by more than one path) renders exponentially many lines --
  the whole shared subtree is re-printed once per path that reaches it -- which
  is a denial-of-service reachable before any install consent is given
  (`learn --dry-run`, and the tree shown ahead of the `learn` confirmation
  prompt, DEP-31). DEP-64 bounds total rendered output to the underlying
  graph's edge count instead. Independently, since a plain (non-diamond) chain
  visits each node exactly once and so `(seen)` cannot bound it, every
  renderer additionally caps recursion at a fixed depth: past the cap,
  expansion stops with an explicit truncation notice (text: a synthetic
  `(truncated: max depth reached)` bullet; JSON: a synthetic child node
  carrying that same text as its key) rather than continuing to recurse to a
  depth proportional to node count, which would otherwise risk a stack
  overflow on a sufficiently long chain.

## Non-goals

- `DEP-50` `forget` does not automatically remove an item's dependencies: a
  dependency may be shared by another installed item, so uninstall stays a
  per-item operation (CLI-40). It warns about dependents (DEP-60) but never cascades
  a removal.
