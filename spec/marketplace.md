# Claude plugin marketplaces

How `mind` consumes Claude Code's native plugin manifests - a
`.claude-plugin/marketplace.json` (a marketplace catalog) and a
`.claude-plugin/plugin.json` (a single plugin) - as a discovery input, so a repo
published for Claude's built-in plugin system can be melded without the author
re-packaging it for `mind`.

## Position: a marketplace is a source, not a sink

The native plugin system is itself an own-store, copy-based installer: an
installed plugin is copied into a versioned cache (`~/.claude/plugins/cache/...`)
and recorded in Claude's `settings.json` / `known_marketplaces.json`. It is a
parallel install model, not a canonical set of `~/.claude/skills` files that
`mind` could conform to. Conforming would buy neither a shared on-disk format nor
cleaner uninstall, while it would lose `mind`'s namespacing, `{{ns:}}` reference
expansion, broader item taxonomy (`rule`/`tool`), and source-hash drift model,
and couple installed state to one vendor's evolving format.

So `mind` treats a plugin manifest strictly as a *discovery input* that feeds the
existing catalog -> store -> symlink pipeline. It is the same decision the
dominant package managers make (Homebrew kegs, Nix store, pipx venvs, Stow): keep
an independent store and link into the host's discovery location.

- `MKT-1` `mind` recognizes a Claude plugin source by the presence of a
  `.claude-plugin/plugin.json` (a single plugin) or a
  `.claude-plugin/marketplace.json` (a catalog of plugins) at the root of a melded
  repo. A plugin elsewhere in a repo is one that a marketplace lists (MKT-14,
  MKT-19). These manifests are read as an additional discovery layer that produces
  ordinary catalog items (bare names, install-time prefix and token transforms
  unchanged). The install path is unchanged: items go to `~/.mind/store` and are
  symlinked into each lobe exactly as a convention- or `mind.toml`-discovered item
  is (storage.md, lifecycle.md). `mind` never writes into Claude's plugin cache,
  `settings.json` `enabledPlugins`, or `known_marketplaces.json`.

- `MKT-2` Precedence relative to the other discovery layers (DSC-3): a source's
  own `mind.toml` that declares `[[items]]` or `[discover]` item globs is
  authoritative and suppresses the plugin-manifest layer for that source (a note
  is printed that a `.claude-plugin/` manifest was found and ignored), the same
  way it suppresses convention discovery. When no authoritative `mind.toml` is
  present, a plugin manifest, if present, is authoritative for the items it
  declares and convention discovery (DSC-1) is skipped for the paths the manifest
  covers. A `[source]`-only `mind.toml` (metadata, no item globs) still composes:
  its `[source]` metadata is read and the plugin manifest supplies the items.

- `MKT-15` A source may ship both a `.claude-plugin/` manifest and a `mind.toml`.
  The manifest defines the *immediate source* (the repo's own items: an in-repo
  plugin's components per MKT-3, a marketplace catalog's own in-repo plugins per
  MKT-7/MKT-14) UNLESS the co-present `mind.toml` declares an own-item
  source-discovery directive, in which case the author is defining their own
  repo's items and the manifest's own-item layer is suppressed for that source
  (the MKT-2 note that a `.claude-plugin/` manifest was found and ignored is
  printed). The own-item directives are: a `[[items]]` entry, a `[discover]`
  item glob (any kind's, DSC-33), `[source].roots` (DSC-50), or
  `[source].flat-skills` (DSC-74). This broadens the MKT-2 set - which named only
  `[[items]]`/`[discover]` item globs - to add `roots` and `flat-skills`, since
  each redefines how the repo's own items are discovered. A
  consumer `meld --root` / `--flat-skills` override (DSC-51/DSC-75) suppresses the
  manifest's own-item layer the same way a source's own `[source].roots` /
  `flat-skills` does: it is the same "define my own items by convention" signal, so
  the flag is not a silent no-op on a manifest source (the MKT-15 note is printed,
  naming the consumer flag as the source of the layout).
  When none of these directives is present, the manifest defines the immediate
  source even though a `mind.toml` is present (a `[source]`-only file per MKT-2,
  or a `[discover].sources`-only file per MKT-16). Suppression is scoped to the
  immediate source's item layer; it does not disable the curator layer (MKT-16).

- `MKT-17` `meld --add-root <dir>` (DSC-84) composes with a `.claude-plugin/`
  manifest instead of suppressing it: the manifest keeps defining the immediate
  source's items (MKT-2/MKT-14) and each added root is convention-scanned in
  addition, so a consumer can install items that exist in the repo but are not
  listed in the manifest. `--add-root` is therefore NOT one of the MKT-15
  own-item directives and the MKT-15 suppression note is not printed for it.
  Items an added root and the manifest both contribute (the same on-disk path)
  de-duplicate with the manifest entry winning (DSC-85); add-root items carry
  the layer's effective prefix, which for a single-plugin source includes the
  plugin-name default, but never a marketplace's per-entry namespace (DSC-86).

- `MKT-16` A co-present `mind.toml`'s `[discover].sources` (DSC-38) composes with
  the manifest rather than suppressing it. `[discover].sources` curates OTHER
  repos; it does not redefine the immediate source's items, so it is not one of
  the MKT-15 own-item directives and does not trigger suppression (consistent with
  DSC-35, where a bare `[discover].sources` list does not disable convention
  discovery). When a repo ships both a `.claude-plugin/marketplace.json` (or
  `plugin.json`) and a `mind.toml` whose only discovery content is
  `[discover].sources`, the manifest supplies the immediate source's items (its
  own in-repo plugins and any external plugin entries, MKT-7) and the
  `[discover].sources` list adds its curated nested sources; the two nested-source
  sets union, de-duplicated by the DSC-38 identity guard, and the whole chain is
  registered and install-gated by the super-source rules (DSC-54..58). So one repo
  is a standard Claude marketplace to the native plugin system and, when melded
  with `mind`, additionally a curated super-source. This extends the MKT-2 compose
  case (a `[source]`-only `mind.toml`) to `[discover].sources`.

## A single plugin (`plugin.json`)

A plugin is a directory containing `.claude-plugin/plugin.json` whose component
directories sit at the plugin root. Claude's plugin component layout for skills,
agents, and commands is byte-for-byte `mind`'s convention layout, so the mapping
is direct.

- `MKT-3` A `.claude-plugin/plugin.json` defines a plugin rooted at the
  manifest's parent directory. Its components map to `mind` item kinds by the
  convention rules (DSC-10..12, DSC-14, WF-2) applied at the plugin root:
  `skills/<name>/SKILL.md` -> a `skill`, `agents/<name>.md` -> an `agent`,
  `commands/<name>.md` -> a `command` (MKT-18), `workflows/<name>.js` -> a
  `workflow` (WF-40). A manifest may say that it has them elsewhere (MKT-26).
  Component kinds the native format defines that have no `mind` equivalent -
  `hooks/`, `.mcp.json`, LSP, monitors, themes, output-styles, `bin/` - are not
  installed. A plugin has no `rules` or `tools` component, so nothing maps to
  those `mind` kinds from a plugin.

- `MKT-4` When a plugin declares unsupported components (MKT-3), `mind` reports a
  count of skipped components on meld (e.g. `2 hooks, 1 mcp server not installed
  (no mind equivalent)`), so the user is not misled into believing the plugin is
  fully represented. The projection is intentionally lossy and stated as such; it
  is never a silent drop. The count is the sum over the plugins that define the
  source's items: the repo's own and each in-repo marketplace entry (MKT-14). The
  sub-source of an external entry (MKT-7) counts the plugin that entry lists, also
  one without a `plugin.json`, and what the entry itself declares.

  Each executable file in `bin/` counts (Claude puts them on the `PATH` of its
  shell), and each hook handler, MCP server, LSP server, monitor, theme, and
  output style, whether the plugin's default file has it (`hooks/hooks.json`,
  `.mcp.json`, `.lsp.json`, `monitors/monitors.json`, `themes/*.json`,
  `output-styles/*.md`), or its `plugin.json` or marketplace entry declares it
  (`hooks`, `mcpServers`, `lspServers`, `monitors`, `themes`, `outputStyles`,
  also under `experimental`), inline or as a path. One declared in two places
  counts once. A declared path that is missing, does not parse, or is outside
  the clone (which is not read) counts as one. A command whose text a `commands`
  map holds itself (`content`) counts as an inline command.

  A mapped `commands/<name>.md` is not counted (MKT-18):
  it is installed, and naming it in the one message whose job is to say what was
  dropped would be false. The exception is exact: what the command scan maps is
  a FLAT `.md` file (CMD-2), so a `commands/` entry it does not map -- a
  subdirectory such as `commands/frontend/component.md`, or a non-markdown file
  such as `commands/do.sh` -- IS counted, reported as an unmapped `commands/`
  entry. Those are real drops, and a nested command group is a layout the
  harness itself allows, so leaving them uncounted would make this rule false
  for the most likely plugin that has any. A dot-prefixed entry (`.gitkeep`,
  `.DS_Store`) is not counted: it is not a component the author published, and
  counting it would put noise in the one message whose job is to say what was
  dropped.

  `workflows/` is counted by the same rule (WF-40): a flat `workflows/<name>.js`
  is installed and so is not named, and an entry that scan does not map -- a
  subdirectory, or a `workflows/deploy.ts` -- IS counted, reported as an
  unmapped `workflows/` entry. So is an `agents/` entry that is not a flat
  `agents/<name>.md`. The rule is about the directories read: a directory that
  a manifest declares (MKT-26) counts like the default one, an entry that
  another declared path reaches does not count, and a default directory that a
  manifest key replaces is not looked at. Nor is the plugin root, when a key names
  it: it holds everything else the plugin has.

- `MKT-18` A plugin's `commands/<name>.md` files map to the `command` item kind
  (commands.md CMD-1), on every path that reads a plugin: a directly melded
  `.claude-plugin/plugin.json` (MKT-3) and each in-repo entry of a
  `.claude-plugin/marketplace.json` (MKT-14). The scan is the same flat one
  convention discovery uses (CMD-2), rooted at the plugin root. An entry's
  `skills` has no effect on its agents or commands, since it names skill
  directories alone. A mapped command is an ordinary item from there on --
  namespaced by the plugin name like any other (MKT-5, MKT-8), installed and
  upgraded through the normal paths -- and is no longer reported as a skipped
  component (MKT-4). Before this rule a plugin's commands were left behind with
  a "not installed (no mind equivalent)" note, which is now false: the
  equivalent exists. What the flat scan does not map it does not install, and
  MKT-4 counts those entries, so nothing under `commands/` is dropped without
  being reported.

- `MKT-26` The `skills`, `agents`, `commands`, and `workflows` keys of a
  `plugin.json`, or of a marketplace entry, say where a plugin has those
  components. The value is a path or a list of paths, relative to the plugin
  root. For `commands` it may be a map of command names to `{"source": <path>,
  "description": <text>}` too: the command installs under that name, and the
  description stands in for the file's. The other keys take no map, as in
  Claude: one there offers nothing, and `meld` and `review` name its key.
  - A path is a component or a directory of them: for `skills`, a skill's
    directory or a directory of such directories; for the others, a file of the
    kind or a directory that is read flat (CMD-2, WF-2).
  - `skills` adds to the `skills/` directory. Each other key replaces the
    directory of its kind: with `"commands": "./extra"`, `commands/` is not read.
  - The keys of an entry are the manifest of a plugin that has no `plugin.json`.
    When it has one, the paths of the entry are read as well, and replace no
    default directory. An entry at the marketplace's own root is the exception
    in MKT-14. `strict` is not read: Claude refuses a plugin that has both under
    `"strict": false`, where `mind` reads both.
  - A path that MKT-9 refuses, that does not exist, or that is not a component of
    the kind or a directory (a symlink is neither, DSC-108) offers nothing, and
    the rest of the manifest stands. `meld` names it after the counts of MKT-4
    (`no component at the declared path plugins/a/skills/x`), at most five of
    them, and `review` reports each (CLI-295).
  - Of two components of one kind and name, from two paths, the first is offered
    and the other dropped with a warning (MKT-23). A command file that a map
    gives two names is two commands.
  - A `plugin.json` that does not load, of a plugin that a marketplace lists, is
    a warning, and the plugin is read as one without it. The repo's own is an
    error (MKT-9).

- `MKT-28` A plugin with a `SKILL.md` at its root, no `skills/` directory, and no
  `skills` key is one skill, whose directory is the plugin's. So is the path
  `"."` in `skills`. The skill has the `name` of its frontmatter, else that of
  the plugin, since the directory's name is that of a clone.

- `MKT-5` A plugin's `name` (from `plugin.json`) is the default effective prefix
  (namespacing.md) for that plugin's items, mirroring Claude's mandatory
  `plugin:skill` namespacing. Unlike the native system the prefix stays optional
  and consumer-overridable: `meld --namespace <p>` (CLI-159) overrides it, and a
  consumer may clear it. In a marketplace, `<p>` goes in front of each entry's
  own namespace instead (MKT-13). The prefix keeps two marketplaces that each
  ship a `review` skill from colliding. It does not reach agents: per NS-40 an
  agent links under its bare frontmatter `name` regardless of the prefix, and a
  same-named agent from another source is a detected collision (NS-41), since a
  flat-installed agent is keyed by the harness on its frontmatter `name`, not on
  the plugin scope it carried in Claude's plugin system. So melding a
  marketplace namespaces its skills and flattens its agents to bare names, with
  collisions surfaced rather than silently resolved.

- `MKT-6` A plugin's `version` and `description` are read as the metadata of its
  source: the `description` when the repo's `mind.toml` gives none, the
  `version` for display beside the origin (MKT-10). An item keeps the
  description of its own frontmatter. Both are read again at every `sync`,
  `upgrade` pre-sync, and re-pin, with the same precedence as at meld, so what
  the manifest no longer says is dropped. Drift and upgrade continue to compare
  source content hash and commit (lifecycle.md, namespacing.md drift note), not
  the declared plugin version: the manifest version is informational, not the
  upgrade trigger.

## A marketplace catalog (`marketplace.json`)

A marketplace lists multiple plugins, each either in-repo (a path within the
catalog repo) or an external git source. This is the native analog of a `mind`
curated super-source, so it reuses that machinery.

- `MKT-7` A `.claude-plugin/marketplace.json` is consumed as a curated
  super-source (the `[discover].sources` model, DSC-38). Each listed plugin becomes
  a discoverable sub-source: an in-repo plugin is a scan root within the catalog
  repo (DSC-50) read per MKT-3; an external plugin source is a nested source melded
  and registered like any `[discover].sources` entry, tracking its own upstream
  commit. Registration and install defaults follow the super-source rules: the
  catalog repo's own in-repo plugins are offered for install on meld like a normal
  source's items (CLI-23), external nested plugins are registered and left
  available (DSC-54), and `--recursive` (DSC-55) extends install to the whole
  chain. The post-meld `probe` hint (DSC-56) and `sync` re-walk (DSC-57) apply,
  and `curate` plans an external plugin like any other entry (curate.md). An
  external plugin whose repo refuses the consumer's credentials is skipped, as
  with `on-auth-failure = { action = "skip" }` (DSC-68), since the format has no
  key for it: the other plugins meld.

- `MKT-8` A marketplace entry's per-plugin `name` namespaces that plugin's items
  per MKT-5. A name that is empty, a kind word (NS-25), or not a safe path
  component (NS-28) gives no namespace. For an external entry neither does a
  word NS-29 reserves, since the namespace is part of its sub-source's identity;
  the sub-source is then registered as one listed without a namespace, so the
  `name` in its own `plugin.json` applies (MKT-12). The entry's `name` is the
  namespace also of a plugin whose `plugin.json` has another one, which Claude
  uses instead.
  The `description` of an external entry is that of its sub-source (MKT-6), over
  the one the plugin's repo declares. The sub-source's `version` is that of the
  plugin's `plugin.json`, else the entry's. Both are as in Claude. The plugins
  of a repo's own marketplace share one source, which has no metadata from their
  entries.

- `MKT-14` In-repo marketplace entries (those whose `source` is a string that
  names a path of the repo, MKT-9) are scanned as scan roots within the catalog
  repo, handled directly in `catalog/` without sub-melding. Each offers the
  components of MKT-3 and MKT-26. An entry whose root is the marketplace's own,
  with a `skills` that names something, offers the skills of its paths and not
  those of the `skills/` directory: several entries can share that root, each
  with some of its skills. A `marketplace.json` is authoritative for its source:
  when found, convention discovery is skipped (same as a `plugin.json` per
  MKT-2). A repo that ships both manifests offers its own plugin's items (MKT-3,
  under the MKT-5 namespace), then those of the in-repo entries. External
  entries in the marketplace are not scanned by `catalog/`; they are sub-melded
  by `commands/`. A plugin root whose canonical path (symlinks resolved) falls
  outside the clone is skipped without error.

- `MKT-23` The in-repo plugins of a marketplace are items of one source, and two
  of them may each have an item of one kind and bare name. An item's stable
  identity there is `(source, kind, plugin, bare_name)`, `plugin` being the
  entry's name, or the `plugin.json` name for the repo's own plugin beside a
  marketplace: `a:setup` and `b:setup` install side by side, and each verb that
  matches an installed item with the catalog (`upgrade`, `recall`, `probe`,
  `introspect`, `prune`, `hooks`, ...) finds the one of its own plugin. An item
  whose plugin dropped it is dropped, whatever the other plugins offer.
  - The manifest records `plugin` (STO-21). An item without it matches by its
    installed name: the item of that name, else the plugin named by the last part
    of its namespace, else, for a repo that became a marketplace, the first
    plugin's item under the namespace it has. It is an install of that item
    alone: the item another plugin has of that name is not installed. The next
    `upgrade` that changes the item records the plugin.
  - A file that several entries reach (plugins that share a root and list their
    own `skills` all reach the root's agents and commands) is the first entry's
    item, so an entry for the repo's own plugin adds nothing to it. Another file
    whose kind and effective name, or whose identity, an earlier entry has is not
    offered, with a warning.
  - An agent links under its own name (NS-40), so of two plugins' agents of one
    name only one installs. An install that covers several items (`meld`, a glob,
    `--learn`, a profile, an item's dependencies, the new items of `upgrade`)
    leaves out an agent whose link an agent of another plugin has, with a warning
    that names both, and installs the rest; the dependency tree marks it
    `[skipped]`, and `--json` lists it in `skipped` as `{"source": "<identity>",
    "item": "<key>", "reason": "agent-link-taken"}`. `learn` of that agent by
    name is refused (NS-41).
- `MKT-24` A reference in an item of an in-repo plugin (a `{{ns:}}` token, a path
  token, a `requires` entry) names the matching item of the same plugin, whichever
  other plugins have one of that name. When its own plugin has no match, it names
  the item of the only other plugin that has one, and expands to that item's
  effective name or store path (`{{ns:lint}}` in plugin `b` is `a:lint`). Matches
  in several other plugins, and none in its own, are a `BadReference` that
  "matches items of several other plugins, and none of its own": install refuses
  the item, `review` reports a hard `bad-reference`, and the reference forms no
  dependency edge. A kind qualifier narrows the matches first. Items no plugin
  offers (the source's added roots, MKT-17) count as one more plugin. The
  dependency graph, `review`, and `init-source` resolve references the same way,
  and `review --fix` and `init-source --template` wrap no name that a token could
  not resolve.
- `MKT-19` An external source object with `"source": "git-subdir"` names the
  plugin's directory in its repo with `path`, recorded as the sub-source's
  `plugin_path` (STO-102). The sub-source is that plugin and nothing else of the
  repo, as an item link is one item (LNK-7): its items are the directory's
  plugin components (MKT-3), its `version` and `description` come from the
  directory's `plugin.json` (the description, failing that, from the repo's
  `mind.toml`), and the inventory, profiles, `[discover].sources`, and manifests
  at the repo's root do not apply. `min-mind-version` (DSC-40), the `[source]`
  keys that are not about the layout, and the source's `[[hooks]]` do. A missing
  `path`, or one MKT-9 refuses, makes the entry invalid (MKT-29). A `path` that
  is not a directory in the clone, or that a symlink takes out of it, is an
  error of that sub-source (`plugin-directory-missing`).

- `MKT-20` A source object whose own `source` is given, and is not `github`,
  `url`, `git-subdir`, or `git` is of a kind `mind` cannot fetch (`npm`,
  `archive`, `command`), whatever its other keys are. `meld` skips the entry
  with a warning naming it and the kind, and reports it in the `--json`
  `skipped[]` with `reason = "unsupported-source"`. The other entries meld.

- `MKT-29` Each entry of a `marketplace.json` is read on its own, as in Claude.
  One that is invalid (it has no `name`, its `source` is missing, unsafe, or does
  not parse, its pin is refused, or a key has the wrong type) is not used, and
  the other entries stand. Neither is an external entry with the repo and the
  namespace of an earlier one: the two would be one source (STO-58).
  `meld` skips it with a warning that names it and says
  why, and reports it in the `--json` `skipped[]` with `reason =
  "entry-invalid"`; each `sync` does too (DSC-57), and `review` has a finding
  (CLI-295). To `curate`, a marketplace with such an entry is a list not read in
  full (CUR-15), since the entry may be that of a source it registered. An entry
  without a name goes by its place (`plugins[2]`).

- `MKT-21` `metadata.pluginRoot` is the directory a bare in-repo `source` starts
  from: with `"./plugins"`, `"formatter"` names `./plugins/formatter`. A `source`
  that starts with `.` is relative to the repo root as written. The value follows
  the MKT-9 path rule.

- `MKT-22` An entry `sync` finds newly listed (DSC-57) registers as it would at
  meld: at the entry's pin (MKT-9), as the plugin in its directory (MKT-19), and
  with its origin, version, and description (MKT-8, MKT-10). The directory,
  version, and description of a sub-source the marketplace registered (STO-82)
  follow its entry at every `sync`, `upgrade` pre-sync, and re-pin. A new
  directory applies once the sub-source's checkout has it, and once the
  sub-source is at the pin the entry declares: a `sync` that finds a new pin
  leaves the directory of the old one until `curate` applies it (CUR-5). Under an
  entry with no pin, a sub-source held at a commit or a tag keeps its directory
  until it is re-pinned.

- `MKT-30` A `sync`, `upgrade` pre-sync, or re-pin that applies another directory
  or other component paths from an entry (MKT-22, MKT-27) prints a note when that
  changes the items the source offers. The entry changed, or its marketplace
  adopted the source (CUR-16). The note names the source, the marketplace, and at
  most five items removed and five added. Both lists are of the same checkout, so
  what a new commit changes is not in them.

- `MKT-27` The component paths (MKT-26) of an external entry are those of the
  plugin its sub-source is, recorded with it (STO-103) and followed as the
  directory is in MKT-22.
  With them, a repo without a `plugin.json` is a plugin, and offers the
  components of MKT-3 and MKT-26 in place of a convention scan. A repo whose
  `mind.toml` declares its items (MKT-2, MKT-15) offers those.

- `MKT-25` A source object's `ref` is a branch or a tag, read as an item link's
  ref is (LNK-3): the sub-source follows the branch of that name, or the tag
  when the remote has no such branch. One it has neither of is an `InvalidRef`
  error of that sub-source, which is skipped (DSC-79). `refs/heads/<branch>` and
  `refs/tags/<tag>` name one or the other, and a full commit sha is a `pin-ref`.
  An abbreviated one is not a `ref`; `sha` and `pin-ref` take it (DSC-122).

## Plugin repos as nested sources

A `[discover].sources` entry in a curator's `mind.toml` may point to a repo that
ships a `.claude-plugin/plugin.json` -- the curator is reaching into a repo built
for Claude's native plugin system without the author having packaged it for `mind`
directly. The same namespace defaulting that applies at direct meld (MKT-5) should
apply here, so the curator does not need to re-declare the plugin's own name.

- `MKT-12` When a `[discover].sources` entry (DSC-38) points to a nested source
  that carries a `.claude-plugin/plugin.json` (recognized per MKT-1) and the entry
  does not set `namespace` (DSC-78), the plugin's `name` field
  is used as the default effective prefix for that nested source, exactly as if it
  had been melded directly under MKT-5. An explicit `namespace` on the
  `[discover].sources` entry (DSC-39) takes precedence over this default;
  `namespace = ""` explicitly clears it. The rule that `namespace`
  and `install` are registry/consumer concerns that bypass the DSC-60 fallback gate
  (DSC-60 prose, DSC-65) applies equally here: the plugin-name default is applied
  regardless of whether the nested source ships its own `mind.toml`.

- `MKT-13` When a `[discover].sources` entry carries a nested source whose
  discovered items come from a `marketplace.json` rather than a `plugin.json`
  (MKT-7), the per-plugin `name` field in each marketplace entry namespaces that
  plugin's items per MKT-8, regardless of whether the super-source set `namespace`
  on the entry. A `namespace` on the entry is an outer prefix of the nested
  source as a whole: an item of plugin `e` installs as `<namespace>:<e>:<name>`,
  or as `<namespace>:<name>` when `e` is not a safe path component. An empty
  `namespace = ""` adds no outer prefix and leaves the per-plugin ones. `meld
  --namespace` of a marketplace works the same way.

## Safety

The manifests are attacker-controlled content shipped by a melded repo and are
held to the same guards as `mind.toml`.

- `MKT-9` Plugin and marketplace manifests are parsed strictly: a document that
  is not JSON, or lacks a required key, is an error (`MindToml`-class). An entry
  of a marketplace is refused alone (MKT-29). Every path a manifest contributes
  (a plugin root, an in-repo plugin path, a component path) is validated by the
  same safe-relative-path rule as `[[items]]` `path`/`link` (DSC-71..73): a
  value that is absolute, begins with `~`, contains a `..` component, or
  contains a NUL byte is rejected, so a melded marketplace cannot read host
  files outside its clone or place a symlink outside a lobe. A component path is
  rejected alone: it is not read, and the manifest stands (MKT-26). A string
  `source` is external when it is a URL (`<scheme>://...`), an scp-style address
  (`git@host:owner/repo`), `github:<owner>/<repo>`, or `<owner>/<repo>` (one
  `/`, and no leading `.`, `/`, or `~`); any other is an in-repo path. Claude
  has only in-repo paths as strings, each but a bare name with a leading `./`.
  An external plugin `source` is parsed and pinned through the same path as a
  `[discover].sources` spec, including pin-value validation (DSC-66). A source
  object's pin key pins the sub-source as a curator pin does (DSC-65): `sha` or
  `pin-ref` is a `pin-ref`, `pin-tag` is a `pin-tag`, `follow-branch` or
  `branch` is a `follow-branch`, and `ref` names a branch or a tag (MKT-25).
  `sha` wins over the `ref` beside it. A non-string pin value, or pin keys of
  two different kinds, makes the entry invalid. Names and descriptions taken
  from a manifest have ANSI escapes and control characters stripped before
  display (DSC-69 rule), preventing terminal injection from catalog-controlled
  text. This runs through the one shared `crate::sanitize::strip_ansi` (also
  backing CLI-224/CLI-186), not a separate copy: a plugin/marketplace
  description, the collision-prompt item and source names it can carry (NS-44),
  and every other DSC-69/CLI-224 call site get the same Unicode bidi-override,
  directional-mark (U+200E/U+200F/U+061C), and zero-width (U+200B/U+2060/U+FEFF)
  stripping and control-run collapse-to-space behavior, so none of them can lag
  the others' hardening.

## Provenance

- `MKT-10` `recall --sources` and the source dialog of the `probe` TUI (TUI-26)
  label a source whose items came from a plugin manifest with its manifest
  origin (`claude-plugin` or `claude-marketplace`; the latter also for a
  sub-source an external entry lists) and the plugin's version, if it gives one:
  `origin:claude-plugin plugin-version:1.2.0` in the bracket, an `origin:` line
  with `claude-plugin 1.2.0` in the dialog. Both are read again with the rest of
  the metadata (MKT-6), so the provenance of a melded source is visible and a
  user can tell a native-plugin source from a convention or `mind.toml` source.

## Non-goals

- `MKT-11` Consuming a marketplace does not make `mind` a Claude plugin publisher:
  `mind` does not emit `.claude-plugin/` manifests, register a marketplace with
  Claude, or install into Claude's plugin cache. Producing native plugin output
  (a translate-on-export step, the chezmoi/skillkit analog) is explicitly out of
  scope for this feature and, if ever added, belongs with `dump`-style export, kept
  separate from the authoritative store - never as the install model.
