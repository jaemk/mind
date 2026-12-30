# Validate before publishing

Two commands help a maintainer: `mind review` checks a source the way a
consumer's meld would see it, and `mind init-source` scaffolds a `mind.toml` and
reports how the items reference each other.

```
mind review                  # check the source in the current directory
mind init-source             # scaffold mind.toml and report references
```

## review

```
mind review                      # the current directory
mind review ./path/to/repo       # a local path
mind review owner/repo           # a melded source, or a repo to shallow-clone
mind review . --namespace jk     # check it as it would install under a namespace
mind review . --fix              # rewrite what it can fix, in place
```

`review` changes nothing except under `--fix`. A path to an existing directory
is read as that directory, unless it first matches a melded source's name.

Findings are hard (exit 4) or advisory (exit 0). Exit 1 means the target could
not be checked, e.g. a clone that failed.

**Hard**

- a malformed `mind.toml`, or an unknown item kind
- a `min-mind-version` newer than the running `mind`
- an unresolved `{{ns:}}`, `{{self}}`, `{{tools:}}`, `{{resources:}}`, or
  `{{path:}}` reference
- an `expand:` entry naming a file the item does not ship
- a symlink inside an item (`item-symlink`): put the file itself there, or
  exclude it with [`ignore`](mind-toml.md)
- an item the source declares or ships that is not offered (`item-not-offered`):
  a declared path that is missing or is not what the kind is made of, in
  `mind.toml` or a [plugin manifest](marketplace.md#components-in-other-places), an
  invalid marketplace entry, a broken item `mind.toml`, or an unsafe name
- an invalid install profile, a profile cycle, or a profile member naming no
  item

**Advisory**

- a source that offers no items (`no-items`)
- a `[discover]` pattern that matches no item (`empty-glob`)
- a missing description
- a hardcoded install path (`hardcoded-path`); see
  [Source layout](source-layout.md#hardcoded-paths)
- a path after a token, such as `{{self}}/scripts/run.sh`, or a tool's `bin`,
  that names no file of the item (`missing-file`). Not reported when a `build` or
  install hook can make the file
- for a local git working tree, such a file that git does not track, so a clone
  does not have it (`unshipped-tooling`)
- for a local git working tree, an item in a git submodule, or with one in it
  (`submodule`): `mind` does not fetch submodules, so a consumer's clone lacks
  those files
- a sibling tool named in prose without a token
- a file or directory under `resources/` that no item references, so it is not
  offered (`unreferenced-resource`); see [Share data files](resources.md)
- a `{{ns:}}` token in a code block or path, where it does not belong
- an item that names a sibling in plain text when a namespace is in effect
- the same helper script copied into several items (`duplicate-tooling`)
- each declared source or item hook, so a consumer sees the source runs code
- workflow defects the harness would reject (see [Workflows](workflows.md))
- for a source declaring `release-tags` (see
  [Pin a source to a version](pinning.md#follow-release-versions)): a template
  that matches no tag (`no-release-tags`), a tag that fits the template and
  starts like a version but is not semver, such as `v1.2`
  (`non-semver-release-tag`), and a change since the highest stable,
  non-yanked release that would break consumers on its caret range
  (`apparent-break`): an item
  dropped, an item's kind changed, or a `{{ns:}}` referent removed. Tag a new
  major version for an apparent break. The tags come from the local repo for a
  local path, and from the remote for a melded or remote source, so that check
  makes a network call; the highest release is checked out to a temporary
  clone under `~/.mind`. When the tags cannot be listed or the release cannot
  be checked out, `release-tags-unchecked` says so.

`--fix` works on a local working tree only. It replaces recognized hardcoded
paths with tokens, unwraps misplaced `{{ns:}}` tokens, and wraps bare sibling
names in `{{ns:}}`. An item's own name in its own text stays as it is. It leaves
structural findings such as `duplicate-tooling` to you, and leaves workflow
`.js` files alone.

`review --json` returns the findings as one document; see
[Scripts and CI](scripting.md#json-output). Run it in your source's CI to catch
breakage before consumers do:

```
mind review . --json
```

`review --policy <path>` validates a managed policy file instead; see
[Managed policy](policy.md#validation).

## init-source

```
mind init-source                 # report and scaffold
mind init-source path/to/repo
mind init-source --template      # also rewrite bare sibling names to {{ns:}} tokens
mind init-source --marketplace   # also generate .claude-plugin/marketplace.json
mind init-source --flat-skills   # skills sit at the repo root
mind init-source -N acme         # set the namespace in the scaffold
```

Each run:

1. Discovers the items exactly as a meld would, so what it reports is what a
   consumer gets.
2. Writes a `mind.toml` if there is none, with a `[source]` table and a
   description placeholder. When the repo already has tags such as `v1.2.0`,
   it also declares `release-tags = "v{version}"`. An existing `mind.toml` is
   never overwritten.
3. Reports each item's references to its siblings: those already written as
   `{{ns:name}}` tokens, and bare mentions in prose. Bare mentions are reported
   as `unguarded-reference` advisories only when a namespace is in effect,
   since without one they resolve as written.
4. Reports `duplicate-tooling` for a helper file copied byte-for-byte into two
   or more items.

`--template` rewrites each bare whole-word sibling name in item text to its
`{{ns:name}}` token. It skips text already in a token, code blocks, inline
code, paths, the item's own name, and frontmatter fields other than
`description`, and leaves workflow `.js` files alone.
Sibling names are often ordinary words, so review the result with `git diff`
before committing.

`init-source` makes no network calls and touches no store or agent home.
Without `--template` it only creates an absent `mind.toml`; with it, it edits
item files in the target repo.
