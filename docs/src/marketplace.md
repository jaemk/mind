# Claude plugins and marketplaces

Claude Code ships its own plugin system: a repo can carry a
`.claude-plugin/plugin.json` (a single plugin) or a `.claude-plugin/marketplace.json`
(a catalog of plugins). `mind` reads these manifests as a discovery input, so a
repo published for Claude's plugin system melds like any other source, with no
re-packaging by its author.

```
mind meld owner/claude-plugin-repo   # a repo with .claude-plugin/plugin.json
mind probe                           # its skills, agents, commands, and workflows show up as items
mind learn <plugin-name>:<skill>     # install one, same as any source
```

## A marketplace is a source, not a sink

`mind` treats a plugin manifest strictly as a way to *discover* items. Discovered
items go to `~/.mind/store` and are symlinked into each lobe exactly like a
convention- or `mind.toml`-discovered item. `mind` never writes into Claude's
plugin cache (`~/.claude/plugins/cache/...`), its `settings.json`
`enabledPlugins`, or `known_marketplaces.json`. Consuming a marketplace does not
turn `mind` into a plugin publisher: it does not emit `.claude-plugin/` manifests
or register anything with Claude.

This keeps everything `mind` gives a source: namespacing, `{{ns:}}` reference
expansion, the broader `rule`/`tool` taxonomy, and the source-hash drift model
that `sync`, `upgrade`, and `introspect` use.

## A single plugin (`plugin.json`)

A plugin is a directory with `.claude-plugin/plugin.json` whose component
directories sit at the plugin root. Claude's layout for skills, agents,
commands, and workflows is `mind`'s convention layout, so the mapping is direct:

| Plugin component | `mind` item |
|------------------|-------------|
| `skills/<name>/SKILL.md` | a `skill` |
| `agents/<name>.md` | an `agent` |
| `commands/<name>.md` | a `command` |
| `workflows/<name>.js` | a `workflow` |
| `hooks/`, `.mcp.json`, LSP, monitors, themes, output-styles, `bin/` | not installed (no `mind` equivalent) |

A plugin has no `rules` or `tools` component, so nothing maps to those kinds. A
plugin with a `SKILL.md` at its root and no `skills/` is one skill, called by the
`name` in its frontmatter, else by the plugin's.

The projection is lossy and says so. When a plugin declares components `mind`
cannot represent (the last row of the table), in their default files, in
`plugin.json`, or in its marketplace entry, `meld` prints a count of what it
skipped, for example `2 hooks, 1 mcp server not installed (no mind equivalent)`.

### Components in other places

A `plugin.json`, or the plugin's marketplace entry, may say where its skills,
agents, commands, and workflows are, each as a path or a list of paths relative
to the plugin root:

```json
{
  "name": "acme-tools",
  "skills": "./more-skills",
  "agents": ["./agents", "./reviewers/security.md"],
  "commands": { "about": { "source": "./README.md", "description": "What this is" } }
}
```

- A path is one component, or a directory of them.
- `skills` adds to `skills/`. The other keys replace the directory of their kind,
  so list it too (`"./agents"` above) to keep it.
- `commands` may map a command's name to its file and description. One whose text
  is in the manifest (`content`) is counted as not installed. The other keys take
  no map, as in Claude.
- A marketplace entry's paths add to those of the plugin's `plugin.json`. Without
  a `plugin.json`, the entry is the manifest.

`meld` names a declared path with nothing `mind` can install at it, and `mind
review` reports it. The rest of the plugin is still offered.

### Naming: the plugin name is the default prefix

A plugin's `name` becomes the default [namespace prefix](namespacing.md) for its
items, mirroring Claude's mandatory `plugin:skill` naming. So a plugin named
`acme-tools` shipping a `greet` skill installs as `acme-tools:greet`. Unlike the
native system the prefix stays optional and consumer-overridable:
`meld --namespace <p>` overrides it and `meld --namespace ''` clears it.

The prefix does **not** reach agents. An agent links under its bare frontmatter
`name` regardless of the prefix (the harness keys agents by that name, not by the
plugin scope), so two sources shipping a same-named agent collide and `mind`
surfaces the collision rather than silently resolving it. See
[namespacing](namespacing.md).

A plugin's `version` and `description` describe its source. `recall --sources`
shows both. Drift and upgrade still compare source content, not the declared
version, so bumping `version` alone is not what triggers an upgrade.

## A marketplace catalog (`marketplace.json`)

A `marketplace.json` lists several plugins, each either in-repo (a path inside the
catalog repo) or an external git source. This is the native analog of a `mind`
[curated super-source](mind-toml.md#discoversources---curated-super-source), so it
reuses that machinery: each listed plugin becomes a sub-source.

- An **in-repo plugin** is a scan root inside the catalog repo, read per the
  single-plugin rules above. Like a normal source's own items, in-repo plugins are
  offered for install on `meld`.
- An **external plugin** is a nested git source, melded and registered like any
  `[discover].sources` entry, tracking its own upstream commit. Like other nested
  sources it is registered and left available; `meld --recursive` extends install
  to the whole chain. A `git-subdir` source is the plugin in the directory `path`
  names. Nothing else of its repo is offered, whatever the `mind.toml` or
  manifest at the root lists. `sync` and `upgrade` follow the entry when the
  plugin moves. A note names the items that a changed entry adds or removes.
- A plugin that is not in a git repo (`"source"` is `npm`, `archive`, or
  `command`) is skipped with a warning, as are an external one whose repo you
  cannot read and an entry that is invalid. The others meld.
- An entry may [say where the plugin's components
  are](#components-in-other-places). When its `source` is the marketplace's own
  root (`"./"`), its `skills` are the only ones it offers, so several entries can
  split the `skills/` directory of one repo between them.

A repo that ships both manifests offers its own plugin's items and those of the
marketplace's other in-repo plugins.

Each entry's `name` namespaces that plugin's items, also when the plugin's
`plugin.json` has another name. An external entry's `description` describes its
source, over the one in the `plugin.json`. Its `version` counts only when the
`plugin.json` has none, as in Claude.

Two plugins of one catalog may ship items of the same name. `a:setup` and
`b:setup` install side by side, and `upgrade` and `forget` treat them as separate
items. Agents are the exception, since they link without the namespace: when two
plugins ship an agent of one name, `meld` installs the first and names the one it
skips. To use the other, `mind forget 'agent:a:helper'`, then `mind learn
'agent:b:helper'`.

A [reference token](namespacing.md#why-nsname-tokens-exist) or `requires` entry in
an in-repo plugin's item names the item of that plugin. If the plugin has none of
the name, it names the one of the only other plugin that does: `{{ns:lint}}` in
plugin `b` becomes `a:lint`. If several others do, the item does not install, and
`mind review` reports it.

A melded catalog that lists external plugins is a super-source like any other.
`sync` registers a plugin added to it. [`mind curate`](curate.md) does too, and
it follows a changed pin, upgrades what you installed, and reports a plugin that
was renamed or dropped. A catalog has no way to mark a plugin for install, so
`curate` installs nothing from a new one. Run `mind learn` for that.

## Installing items the manifest does not list

A `marketplace.json` often lists a curated subset of what the repo actually
contains. Two ways to reach the rest:

**Compose extra scan roots: `meld --add-root <dir>` (repeatable).** The
manifest keeps defining its items and each added root is convention-scanned in
addition, so unlisted skills under those directories become installable:

```
mind meld owner/marketplace-repo --add-root community --add-root experimental
```

Each added root is scanned in both skill layouts at once (the `skills/`
container and flat bare-name directories), plus `agents/`, `rules/`,
`commands/`, `workflows/`, and `tools/`. An item both the manifest and an
added root contribute is offered once, under the manifest's namespace. Unlike
`--root` (which replaces the scan layout and suppresses the manifest),
`--add-root` never suppresses anything; it also composes with an
authoritative `mind.toml`. The roots persist on the source and apply to later
scans and `sync`.

**Link one item directly.** Paste the skill's `tree`/`blob` URL (or, for an
agent, rule, or command file, its `blob` URL); the manifest does not gate it
because you named the exact path:

```
mind learn https://github.com/owner/marketplace-repo/tree/main/community/foo
```

See [item links](item-links.md).

## Precedence: when a plugin manifest is used

The plugin-manifest layer slots alongside the [other discovery
layers](mind-toml.md). A source's own `mind.toml` still wins:

- A `mind.toml` that declares `[[items]]` or `[discover]` kind globs is
  **authoritative** and suppresses the plugin-manifest layer, the same way it
  suppresses convention scanning. `[source].roots` and `[source].flat-skills`
  suppress the manifest too, as do a consumer's `meld --root` and
  `--flat-skills`. `meld` prints a note that a `.claude-plugin/` manifest was
  found and ignored.
- A `mind.toml` with none of those keys composes: its other metadata is read and
  the plugin manifest supplies the items.
- With no authoritative `mind.toml`, a plugin manifest (if present) is
  authoritative for the items it declares, and convention scanning is skipped for
  the paths it covers.

## Safety

Manifests are attacker-controlled content shipped by a melded repo and are held
to the same guards as `mind.toml`:

- They are parsed strictly. A malformed `plugin.json` or `marketplace.json` is an
  error, and an invalid entry of a marketplace is skipped.
- Every path a manifest contributes (a plugin root, an in-repo plugin path, a
  component path) is validated by the same safe-relative-path rule as `[[items]]`
  `path`/`link`: an absolute path, a leading `~`, a `..` component, or a NUL byte
  is refused, as is one that a symlink leads out of the repo. A melded
  marketplace cannot read files outside its clone or place a symlink outside a
  lobe.
- An external plugin source is pinned and validated through the same path as a
  `[discover].sources` spec. A source object's `ref` follows the branch or tag of
  that name, e.g.
  `{"source": "github", "repo": "owner/plugin", "ref": "v1.2.0"}`. `sha` or
  `pin-ref` pins a commit, `pin-tag` a tag, and `follow-branch` or `branch` a
  branch.
- Names and descriptions taken from a manifest have ANSI escapes and control
  characters stripped before display, so catalog-controlled text cannot inject
  terminal sequences.

## Provenance

`recall --sources` and a source's details in the `probe` TUI label a source whose
items came from a plugin manifest with its origin (`claude-plugin` or
`claude-marketplace`) and the plugin's version, so you can tell a native-plugin
source from a convention or `mind.toml` source at a glance.

## Authoring a plugin or marketplace

You don't need a `mind.toml` to make a Claude plugin repo meldable: the manifest
layer is enough on its own, and everything below is Claude's own format, not
something `mind` adds.

**A single plugin.** Put `.claude-plugin/plugin.json` at the repo root with
`name`, and optionally `version` and `description`:

```json
{
  "name": "acme-tools",
  "version": "1.0.0",
  "description": "Acme developer tools plugin"
}
```

Lay out `skills/<name>/SKILL.md`, `agents/<name>.md`, `commands/<name>.md`,
and `workflows/<name>.js` next to it, same as any `mind` source ([Source
layout](source-layout.md)). `hooks/`, `.mcp.json`, and the other Claude-only
component kinds are fine to keep in the repo for Claude users; `mind` just
skips them (with a printed count) rather than erroring, so one repo layout
serves both consumers. A plugin has no place for a `rule` or a `tool`. To offer
those to `mind` users, declare every item, the plugin's skills and agents
included, in a `mind.toml` with `[[items]]` or `[discover]` globs. It replaces
the manifest's items rather than adding to them
([Precedence](#precedence-when-a-plugin-manifest-is-used)). A consumer can
reach unlisted ones without that, with `mind meld <repo> --add-root .`.

Pick `name` deliberately: it becomes every consumer's default namespace prefix
(`acme-tools:greet`), so treat it like a package name - short, unique enough to
avoid colliding with other plugins someone might meld, and stable across
releases (renaming it renames every item for existing consumers).

**A marketplace catalog.** Put `.claude-plugin/marketplace.json` at the repo
root listing each plugin by `name` and `source` (a repo-relative path for an
in-repo plugin, or a git URL for an external one), plus optional `version` /
`description`:

```json
{
  "name": "Acme Marketplace",
  "plugins": [
    { "name": "alpha", "source": "./plugins/alpha", "description": "Alpha plugin" },
    { "name": "beta", "source": "./plugins/beta", "description": "Beta plugin" }
  ]
}
```

Each in-repo entry's `source` must resolve inside the repo (no `..`, no
absolute path, no `~`) or `mind` skips it ([Safety](#safety)). An external
entry's `description` overrides the one in that plugin's own `plugin.json`, so a
curator can describe a plugin without editing its manifest.

Validate either shape the same way you'd validate any `mind` source: `mind
review <path>` reports each invalid entry and each declared path with no
component at it. `mind meld <path-or-repo>` against a local clone and `mind
probe` show the items and namespacing.

## Try it

Two runnable fixtures live in the repo:

- [examples/marketplace-plugin](https://github.com/jaemk/mind/tree/main/examples/marketplace-plugin)
  - a single plugin: one skill (namespaced by the plugin name), one agent (bare),
  a `commands/` slash command, workflows in two directories its `plugin.json`
  lists, and an unsupported `hooks/` that reports a skipped count.
- [examples/marketplace-catalog](https://github.com/jaemk/mind/tree/main/examples/marketplace-catalog)
  - a catalog listing two in-repo plugins, each with its own name and items.

The normative behavior is [spec/marketplace.md](https://github.com/jaemk/mind/blob/main/spec/marketplace.md).
