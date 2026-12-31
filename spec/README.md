# mind spec

The behavioral spec for `mind`, a manager for agent tooling (skills, agents,
rules, commands, workflows, tools) that melds arbitrary git repos and links
installed items into one or more agent homes, default `~/.claude` (a tool or
resource is store-only and reached by reference, not linked). This directory is the reference the implementation
and tests verify against.

## Feature status

Every feature is documented here before or as it lands, with its status. Status
values: `done` (implemented and covered by tests), `planned` (documented, not yet
built), `partial` (incomplete). Mark a feature `done` only once it is implemented
and verified.

| Feature | Status | Spec |
|---------|--------|------|
| Upgrade preview using current checkouts | done | CLI-263 |
| Removal previews | done | CLI-264 |
| Recovery after interrupted installs | done | LIFE-59, LIFE-60, LIFE-61, LIFE-62, LIFE-63, LIFE-64, LIFE-72, LIFE-76, LIFE-78 |
| An upgrade whose install or update hook fails leaves the previous version | done | LIFE-77 |
| Read-only directories and files in an item: installed, replaced, and removed; what cannot be deleted is left with a warning | done | LIFE-73, LIFE-74, LIFE-75 |
| Recovery after interrupted manifest publication | done | STO-87 |
| Home and lobe variables: `~` expanded, relative values made absolute, blank values unset | done | STO-98 |
| Core verbs (meld, unmeld, learn, forget, sync, upgrade, recall, probe, introspect) | done | [cli.md](cli.md) |
| `learn` glob selection + `--dry-run`; `probe` install/hash; aligned columns | done | CLI-31, CLI-32, CLI-33, CLI-81, CLI-82 |
| `learn --all`: install every item of a source (sugar for `<source>#*`) | done | CLI-36 |
| On-disk layout, source registry, manifest + file registry | done | [storage.md](storage.md) |
| Multiple agent homes (link into all configured dirs) | done | STO-14, LIFE-40 |
| `config show` + `config lobes` (manage agent homes) | done | CLI-110, CLI-111, CLI-112, CLI-113 |
| An empty path (`config lobes add ''`) is a usage error, not the current directory | done | CLI-311 |
| Source identity = `host/owner/repo` (collision fix, suffix selectors) | done | STO-13, CLI-5, CLI-20 |
| Convention discovery + frontmatter descriptions | done | [discovery.md](discovery.md) |
| Frontmatter reader interprets folded/literal block scalars (`>-`, `\|-`) | done | DSC-22 |
| `recall`/`probe` mark an item out of date on source-content hash drift (local dirs, manual edits) | done | CLI-75 |
| `--json` of `recall` and `probe` says which installed items are out of date, and what a renamed one is installed as | done | CLI-319 |
| `recall` uses a distinct left-edge marker (stale `^`/`↑`) for an installed-but-out-of-date item | done | CLI-155 |
| `mind.toml`: `[source]`, `[[items]]`, `[discover]` item globs | done | [discovery.md](discovery.md) |
| Discover `include`/`exclude` per kind | done | DSC-37 |
| Curated super-source (`[discover].sources`, nested `namespace`) | done | DSC-38, DSC-39 |
| Super-source meld registers the chain but auto-installs only its own items | done | DSC-54 |
| Super-source: `--recursive`, per-source `install = true`, post-meld `probe` hint, `sync` re-walks the discover chain | done | DSC-55, DSC-56, DSC-57, DSC-58 |
| A curated source that fails to install does not stop the others in the chain | done | DSC-131 |
| Curator adopts an un-onboarded nested source: per-entry `follow-branch`/`roots`/`[[hooks]]`, applied only while its `mind.toml`, if any, declares no discovery or hooks | done | DSC-59, DSC-60, DSC-61 |
| Namespacing: prefix, `{{ns:}}` tokens, unguarded-ref warning | done | [namespacing.md](namespacing.md) |
| `--verbose`/`-v` global flag; gates unguarded-ref warning | done | CLI-162 |
| Namespace separator is `:` (reserved kind words rejected; ref parser disambiguates; old `-` installs rename on upgrade) | done | NS-25, NS-26, NS-27 |
| `meld`/`review` `--namespace`/`-N` flag | done | CLI-159 |
| Namespace mutable only until items install; changing it after requires forget-first (in-place change renames identity + relocates clone) | done | NS-30, CLI-161 |
| Identity alias (pre-clone `--namespace`/curated `namespace`/marketplace-entry) is part of source identity: melds a distinct `host/owner/repo@<alias>` instance (composes with item-link `#<path>`), coexisting with the bare repo and other aliases at independent pins/clones; a post-clone display prefix (accepted `[source].namespace`/collision) is not identity; forking a new instance prints an explicit note | done | STO-58, STO-59, STO-60 |
| Agents not namespaced: an agent links under its bare frontmatter `name` (the harness keys agents by frontmatter, not filename); same-named agents across sources are a detected collision | done | NS-40, NS-41, NS-42 |
| TUI: show + edit a source's install namespace in the details dialog (editable until items installed) | done | TUI-53 |
| Transactional install, upgrade, rename, uninstall, drift | done | [lifecycle.md](lifecycle.md) |
| `forget`/`recall`/`upgrade` honor kind + source qualifier, error on ambiguity | done | CLI-40, CLI-63, CLI-71 |
| Clobber guard: refuse to overwrite a non-mind link target | done | LIFE-41 |
| `learn` and `upgrade` refuse a batch in which an item would take a link another item holds, before changing anything | done | LIFE-67 |
| `learn` and `upgrade` refuse a batch with a symlink in an item before changing anything, and `review` reports it | done | LIFE-68, CLI-286 |
| Release pipeline + Homebrew tap (a merged version bump on `main` releases; the workflow creates the tag) | done | `.github/workflows/release.yml`, `Formula/mind.rb` |
| `curl \| sh` install script (Linux/macOS) | done | `resources/install.sh` |
| Intel macOS release artifact (`x86_64-apple-darwin`) for install.sh, `evolve`, and Homebrew | done | STO-83 |
| Homebrew formula installs the bash, zsh, and fish completions and the man page | done | STO-93 |
| `forget` glob selection | done | CLI-41 |
| `upgrade` glob selection (mirrors `forget`; namespace/kind/source in one pass) | done | CLI-65 |
| `unmeld` uninstalls source items by default; `--keep-items` keeps them | done | CLI-21, CLI-22 |
| `unmeld` glob/partial source selection (multi-source, mirrors `learn`/`forget` globs) | done | CLI-28 |
| `introspect --fix` (re-link missing symlinks) | done | CLI-91 |
| What the user put in place of a link is kept by `forget`, `unmeld`, and `upgrade`, and reported by `introspect` | done | LIFE-69, LIFE-70 |
| An installed item whose store copy is gone is reported by `introspect`, marked out of date, and reinstalled by `upgrade` | done | CLI-271 |
| Git's messages are requested in English, so a failure is recognized under any locale | done | CLI-272 |
| An item ref that matches nothing is named in full in the error, qualifiers included | done | CLI-273 |
| A pin on a local directory that is not a git repository root is refused by name | done | CLI-274 |
| `learn` notes a selected item whose name is installed from another source | done | CLI-275 |
| An item installed under an older namespace is not installed a second time | done | CLI-321 |
| `recall` lists the installed items of a source that is not melded | done | CLI-276 |
| `introspect` tells a dropped item, an item of a source that is not melded, and an unscannable source apart | done | CLI-277 |
| `recall` shows a source's tag, branch, or commit pin next to its commit | done | CLI-278 |
| A warning that ends with an error keeps the error's line breaks | done | CLI-279 |
| A clone's remote is `origin` whatever `clone.defaultRemoteName` says | done | CLI-280 |
| `meld` refuses a remote with no commits and a bare local repository | done | CLI-285 |
| A failed `meld` leaves no clone behind | done | CLI-296 |
| `mind` run from a git hook leaves the user's repository alone | done | CLI-282 |
| `dump` names the installed items it leaves out because their source is not melded | done | DUMP-13 |
| `sync --upgrade` (refresh then upgrade) | done | CLI-53 |
| `recall` (no arg): source+item status view, install state per item | done | CLI-70, CLI-74, CLI-83 |
| `probe`/`recall` `--kind` / `--source` filters | done | CLI-83 |
| `probe`/`recall` `--source` accepts a source glob (mirrors `unmeld` glob) | done | CLI-86 |
| `min-mind-version`: scans warn, `meld` asks before melding (`--yes` carries on), an unparseable too-new `mind.toml` names the version gap, `init-source` writes the running version | done | DSC-40, DSC-116, DSC-117, INIT-13 |
| `sync` per-source resilience (continue + report, exit non-zero) | done | CLI-54 |
| `sync` / `upgrade` fetch sources in parallel (up to 8), reporting in registry order; prompt-requiring failures retried serially with prompts; `MIND_MAX_PARALLEL_FETCHES` sets the limit | done | CLI-248, CLI-249 |
| `--json` output (recall, probe, introspect) | done | CLI-73, CLI-84, CLI-92, CLI-189 |
| `recall --json` has a source's namespace under `namespace` | done | CLI-312 |
| `recall <item> --json` has the store copy's absolute path | done | CLI-313 |
| `recall --json` leaves out `mind`'s own records of hooks and offered items | done | CLI-317 |
| `lobes` and `policy_lobes` in `--json` are lists of objects | done | CLI-318 |
| A linked directory without a commit has a null commit, and its hooks are settled once they ran | done | CLI-314, HOOK-208, STO-107 |
| Shell completions + man page | done | CLI-120, CLI-121 |
| `-h` prints a one-line summary of each option; `--help` has the full text | done | CLI-315 |
| Scan roots: `[source].roots` + `meld --root` (monorepo/subtree sources) | done | DSC-50, DSC-51, DSC-52, DSC-53, STO-17, CLI-16 |
| Flat skill layout: `[source].flat-skills` + `meld --flat-skills` + per-entry `[[discover.sources]]` flag (skill dirs at a root, no `skills/` container); `dump` propagates it | done | DSC-74, DSC-75, DSC-76, DSC-77, STO-44, CLI-158, DUMP-10 |
| Shallow clones: depth-1 clones for every pin kind (a `ref` pin fetches just its commit), fetches that keep a complete clone complete, `[source] history = "full"` and `meld --full-history` opt-ins | done | DSC-118, DSC-119, DSC-120, DSC-121 |
| Pin resolution limited to branches, tags, and commits: a pin name is fetched as `refs/heads/`/`refs/tags/` only, a short sha resolves to its commit, refspec syntax is refused | done | DSC-122 |
| Version pinning: single `--pin` (`HEAD`/ref freeze, `branch=`/`tag=` follow) + `[source]` directive + `learn <url> --pin` note when already melded | done | DSC-41, STO-18, CLI-17, CLI-18, CLI-200, CLI-201, CLI-202, CLI-203, CLI-55 |
| `review` verb: author-side source validation | done | CLI-130, CLI-131, CLI-132, CLI-133 |
| `review` reports a source that offers no items | done | CLI-288 |
| `review` reports each item the scan does not offer (hard) and each `[discover]` pattern that matches nothing (advisory) | done | CLI-295 |
| `review` flags path tokens + hardcoded paths + bare tool refs + misplaced `{{ns:}}`; `--fix` rewrites via a CommonMark parse (code spans, fences, containers, link syntax, brace spans) | done | CLI-135, CLI-136, CLI-137, CLI-138, CLI-139, CLI-145, NS-24, NS-46, NS-47, NS-48, NS-49, NS-50, NS-51, NS-52 |
| A token expands in a file when the file has a markdown extension, or the item is of the `workflow` kind, or the file is on the item's NS-57 `expand:` list; `review --fix`'s rewrites and the unguarded-reference scan still gate on the markdown-extension test alone, reading a CommonMark structure map so code spans/blocks and link syntax are never touched; `templatize` also wraps a bare sibling mention in the frontmatter `description:` value, the one frontmatter field that is free prose | done | NS-53, NS-54, NS-55, NS-56, TOOL-19, WF-25, WF-28 |
| `review` flags any `{{...}}` token found in a non-markdown item file (`inert-token`), resolvable or not, since none of them expand outside markdown | done | CLI-223 |
| Opt-in token expansion in a non-markdown file: an item's `expand:` frontmatter lists item-relative files scanned like markdown, path tokens rendered absolute; a bad entry is a hard install/`review` error; convention discovery stays on | done | NS-57, TOOL-20, CLI-226 |
| `review` findings and a refused install name the item's file with the bad token or path | done | CLI-290 |
| `review` finding messages are sanitized (`strip_ansi`) at construction, so both the text and `--json` output inherit it | done | CLI-224 |
| `review`/`init-source` flag helper scripts duplicated across items (`duplicate-tooling`) | done | CLI-144, INIT-7 |
| An unknown source error suggests the repo's other instances; an empty `probe` or `recall` listing says why | done | CLI-291, CLI-292 |
| A source's full name selects that source alone | done | CLI-320 |
| `evolve` verb: in-place upgrade of the `mind` binary | done | CLI-140, CLI-141, CLI-142, CLI-143 |
| Managed policy (enterprise): trusted-source allowlist, require-pinned, auto-meld, lobe lock; `mind review --policy` | done | [policy.md](policy.md) |
| Install hooks: `[[hooks]]` / `meld --install-hook`, safety prompt, `--accept-hooks` | done | [install-hooks.md](install-hooks.md) |
| Lifecycle hooks: multiple named `[[hooks]]`, optional hooks, uninstall hooks at `unmeld`, `init-source` scaffold | done | [install-hooks.md](install-hooks.md) (HOOK-50..60) |
| Within-source dependency resolution: a partial `learn` pulls in referenced siblings; dependency-tree display + install order | done | [dependencies.md](dependencies.md) |
| Explicit item dependencies: optional `requires:` frontmatter key, unioned with the `{{ns:}}`-derived edges | done | DEP-4, DEP-5, DEP-6 |
| Dependency-graph operations: `forget` warns about dependents, `recall --tree`, non-interactive `probe` tree + `--json` edges | done | DEP-60, DEP-61, DEP-62 |
| TUI dependency navigation: expand an item to its dependency subtree, Enter on a dependency jumps to its item | done | TUI-50, TUI-51 |
| `recall --tree --json`: structured (nested) dependency forest output | done | DEP-63 |
| An installed item left without a dependency is named by `forget`, `prune`, `upgrade`, and `introspect` | done | DEP-65 |
| `meld` installs by default (`--register-only`/`--yes`); no-arg melds `.`; prefix prompt when declared | done | CLI-23, CLI-24 |
| `meld` with no arg defaults to the current directory | done | CLI-25 |
| `init-source`: scaffold `mind.toml`, detect references, `{{ns:}}` templating (maintainer) | done | [init-source.md](init-source.md) |
| Removed `mind.toml` keys (`[source].prefix`, `[source].install`, `[[discover.sources]].as`) are refused with an error naming the replacement | done | DSC-127, HOOK-1, HOOK-90 |
| Item `[[items.hooks]]` array (parity with source `[[hooks]]`); nested lifecycle order `source.install -> item.install* ... item.uninstall* -> source.uninstall` | done | HOOK-86, HOOK-87 |
| `init-source` flags bare sibling references only under a prefix; `hardcoded-path`/`bare-tool` messages note install-hook-populated locations are safe | done | INIT-9, CLI-146 |
| Concurrency: global advisory lock + atomic registry writes (via `fd-lock`) | done | STO-40, STO-41, STO-42, STO-43 |
| Lock holder record: an exclusive holder writes `.lock.holder`, a waiting command names it in its wait step | done | STO-84, STO-85, STO-86 |
| `probe` matches description text, not just name | done | CLI-85 |
| README quickstart and mental model; troubleshooting/FAQ on the docs site | done | [../README.md](../README.md), [../docs/src/](../docs/src/) |
| Starter source example (plain convention layout) | done | [../examples/](../examples/) |
| Interactive TUI: `probe` default, Installed/Available tree, full-parity actions, preview + registry meld | done | [tui.md](tui.md) |
| `probe -n` short form of `--no-tui` | removed (TUI-54: `--no-tui` is long-only) | TUI-3 |
| `tool` item kind: store-only installable, referenced not discovered | done | [tooling.md](tooling.md) (TOOL-1..7) |
| Path-reference tokens `{{self}}` / `{{tools:name}}` / `{{path:ref}}` | done | [tooling.md](tooling.md) (TOOL-10..16) |
| `{{tools:name}}` `BadReference` names its cause (a miss vs. a tool with no resolvable bin) | done | [tooling.md](tooling.md) (TOOL-17) |
| `{{path:ref}}` `BadReference` names its cause (a miss vs. an under-qualified cross-kind ambiguity) | done | [tooling.md](tooling.md) (TOOL-18) |
| `requires` install-time `BadReference` names its cause (malformed / cross-source / ambiguous / miss) | done | [dependencies.md](dependencies.md) (DEP-7) |
| `review` `unshipped-tooling`: a tool whose entrypoint resolves only via a git-untracked file (works locally, breaks on clone) | done | CLI-190 |
| `review` `unshipped-tooling` extends to any item's `{{self}}`/`{{path:}}` bundled files git does not track | done | CLI-191 |
| `review` `missing-file`: a `{{self}}/`, `{{path:}}/`, or `{{resources:}}/` path, or a tool's `bin`, that the item does not have | done | CLI-304 |
| `review` `ns-tool-reference`: a `{{ns:name}}` naming a store-only tool by its bare (non-runnable) name | done | CLI-192 |
| `review` `unshipped-tooling`: an authoritative `mind.toml` git does not track (applies locally, absent from a clone) | done | CLI-193 |
| `review` `submodule`: an item in a git submodule, or with one in it, which a clone does not have | done | CLI-316 |
| Item build hooks: per-item `build`, staging-time, transactional | done | [install-hooks.md](install-hooks.md) (HOOK-70..73) |
| Per-item install/uninstall hooks: host side effects at install/removal, re-run on upgrade | done | [install-hooks.md](install-hooks.md) (HOOK-80..85) |
| Polished output: global `--json`/`--yes`/`--ascii`, color+Unicode gate, structured JSON results | done | CLI-150, CLI-151, CLI-152, CLI-153, CLI-154 |
| Unmanaged lobe items: `recall`/`probe` listing + `forget` with a not-managed-by-mind warning | done | [unmanaged.md](unmanaged.md) (UNM-1..5) |
| Unmanaged items in the `probe` TUI group node | done | UNM-6 |
| `forget --unmanaged [glob]`: bulk-remove unmanaged lobe items (the default glob stays managed-only) | done | UNM-7, UNM-8 |
| An unmanaged lobe file whose derived name is unsafe (`.`, `..`, empty) is skipped (warned about) rather than surfaced | done | [unmanaged.md](unmanaged.md) (UNM-9) |
| `absorb`: claim an unmanaged lobe item into a version-controlled source, then install it managed | done | [absorb.md](absorb.md) |
| `dump`: generate a pinned super-source `mind.toml` from the installed set (`--whole-sources`) | done | [dump.md](dump.md) |
| `[discover].sources` `install-items`: install only a named subset of a nested source | done | DSC-62, DSC-63, DSC-64 |
| Pin/ref value validation at parse time + `--` terminator in git subcommands | done | DSC-66 |
| `[[items]]` traversal guard: reject an unsafe `name`, escaping `link`, or out-of-clone `path` | done | DSC-71, DSC-72, DSC-73 |
| Source-controlled item names sanitized at every CLI human/`--json` print site (display accessors; the `ItemKey` newtype withholds `Display` so the default formatting path can't leak, while `as_str()`/`Into<String>` remain explicit, discipline-guarded escape hatches); scan-error messages sanitize echoed source strings | done | DSC-95 |
| auth failure handling for nested sources: `on-auth-failure = { action, message }` per entry | done | DSC-68, DSC-69 |
| `on-auth-failure` scope: descendant auth failures are not attributed to the entry | done | DSC-70 |
| `[discover].sources` entries take `namespace`, which `dump` emits | done | DSC-78 |
| TUI: keep the highlighted row in the middle two-thirds (scroll margin) | done | TUI-16 |
| TUI: Enter opens a details dialog with the node's valid actions | done | TUI-26 |
| Cross-harness lobes: per-lobe `kinds` filter, non-Claude home presets (Gemini/Codex/Devin/Antigravity), auto-detect-and-prompt | done | [harness-lobes.md](harness-lobes.md) (HARN-1..9) |
| Devin (formerly Windsurf): global `devin-cli` preset (Desktop and CLI, the one detection offers), opt-in `devin` project preset as the `link-project` default, legacy `windsurf` preset, `introspect` note for `.windsurf` lobes | done | HARN-24, HARN-25, HARN-26 |
| Project lobes: `link-project`, `--preset`+base, `--subdir`, `--snapshot` freeze, `remove --snapshot`, `introspect` vanished-lobe prune | done | [harness-lobes.md](harness-lobes.md) (HARN-10..13), CLI-198, CLI-199 |
| Consume Claude plugin marketplaces: `.claude-plugin/marketplace.json` + `plugin.json` read as a discovery source, own store+symlink install unchanged | done | [marketplace.md](marketplace.md) (MKT-1..11) |
| Marketplace + curator compose: a co-present `mind.toml` `[discover].sources` layers on a `.claude-plugin/` manifest; `roots`/`flat-skills`/`[[items]]`/`[discover]` globs suppress the manifest's own-item layer | done | MKT-15, MKT-16 |
| A repo with both a `plugin.json` and a `marketplace.json` offers its own plugin's items and those of the other in-repo plugins; `meld` counts what each plugin declares that has no `mind` equivalent | done | MKT-14, MKT-4 |
| Same-named items of two in-repo plugins of a marketplace install side by side and are upgraded, removed, and tracked apart; a reference names its own plugin's item first | done | MKT-23, MKT-24 |
| Graceful degradation of nested non-auth clone failures (skip + curator-empty guard) | done | DSC-79, DSC-80 |
| Namespace prefix is a safe path component; future kind words reserved (command, hook, mcp, plugin, prompt, mode, output-style) | done | NS-28, NS-29 |
| `is_safe_prefix_component` guard rejects multi-byte control/bidi/zero-width the byte scan misses, for both an auto-generated prefix and a user-supplied `--namespace`/`[source].namespace` (`validate_prefix` shares the same guard) | done | NS-72 |
| `[discover]` glob confinement: reject absolute/`..` patterns, canonicalize matches into the clone | done | DSC-81 |
| `evolve` integrity: SHA256SUMS verification before extraction, unique staging name, exclusive lock (self-managed, no outer lock), download size cap | done | STO-45, STO-46, STO-47, STO-48, STO-96 |
| Uninstall confinement: recorded paths must resolve under the store or a configured lobe | done | LIFE-44 |
| State-file schema versions in sources.json/manifest.json (absent = 1; newer errors whatever the file's shape), and an unknown config key pointing at `evolve` | done | STO-50, STO-51, STO-94, STO-95 |
| A home written by 0.60 or later keeps working, its content hashes included | done | STO-106 |
| Content-hash framing: length-prefixed fields, type-tagged symlinks | done | LIFE-35 |
| Content hash covers the execute bit, so an upstream `chmod +x` is offered by `upgrade` | done | LIFE-66 |
| TUI sanitization: source-derived strings stripped of ANSI/control/bidi at the model boundary | done | TUI-60 |
| Managed-policy pin values validated as git refs | done | POL-33 |
| Managed-policy `auto-meld` and `follow-branch` keys; `auto_meld` and `follow_branch` parse aliases | done | POL-81 |
| Managed-policy `[binary].self-update` control: disable, pin to a version, or allow | done | POL-51, POL-52, POL-53, POL-54 |
| Managed-policy `auto-meld` pin reconciliation: pin-bump propagates to already-provisioned machines on next `sync` | done | POL-55 |
| Managed-policy `[sources].allow-local` knob: forbid local-path and `file://` melds under lock | done | POL-56, POL-57 |
| Managed-policy `[sources].allow-insecure-transport` knob: forbid `http://` and `git://` for every source | done | POL-70, POL-71 |
| `hooks run` is refused for a source a locked allowlist does not permit | done | POL-72 |
| A managed policy that is there but cannot be reached fails closed | done | POL-75 |
| Managed-policy `auto-meld` `install = true`: headless item install after provisioning; `run-build-hooks` opt-in; per-item soft-fail | done | POL-58, POL-59, POL-60 |
| Managed-policy `min-mind-version` gate: checked before strict parse; gives a clear error on schema skew instead of an opaque unknown-field error | done | POL-61, POL-62, POL-63 |
| Managed-policy permission warning: warn when the system policy file or its parent dir is group/world-writable or not root-owned; skipped for `$MIND_POLICY_FILE` | done | POL-64, POL-65 |
| Managed-policy lobes marked in `config show` and `config lobes list`; `recall` works while the policy cannot be read | done | POL-73, POL-74 |
| Managed-policy `[hooks]`: `accept` runs a source's hooks without the prompt, `lock` forbids every other hook, `allow-accept-hooks = false` turns `--accept-hooks` off | done | POL-77, POL-78, POL-79, POL-80 |
| Managed-policy pin skew warning: when running binary is above the policy pin, print a human-only warning that the pin is an upper bound and does not downgrade; `--json` outcome is the machine hook | done | POL-66 |
| `evolve`/install.sh network fetch timeouts (`MIND_HTTP_TIMEOUT_SECS`) | done | STO-52 |
| `evolve` GitHub API auth: send `GH_TOKEN`/`GITHUB_TOKEN` as a bearer header on `api.github.com` to escape the unauthenticated per-IP 403 rate limit, never forwarded to the artifact host across a redirect | done | STO-57 |
| Actionable git-failure hints: auth (SSH/config/helper), proxy (407); clone errors lead with stderr, detail behind `--verbose`; `learn` typo points at `probe` | done | CLI-177, CLI-178, CLI-179, CLI-180 |
| `--json` error envelope on stdout (`{"schema":1,"error":{"kind","message"}}`); stable per-variant `kind`; clap usage errors stay text | done | CLI-181, CLI-182, CLI-183 |
| `-n` reserved for `--dry-run`; `-N` short for `--namespace`; `probe --no-tui` long-only | done | CLI-163, CLI-164, TUI-54 |
| `meld --register-only` / `unmeld --keep-items` | done | CLI-165, CLI-166 |
| Removed flag spellings are usage errors that name the current flag | done | CLI-281, CLI-202, CLI-227, CLI-251 |
| JSON envelopes: `{"schema": 1, "items": [...]}` for read verbs; `"schema": 1` on mutating results | done | CLI-167, CLI-168 |
| Every `--json` document is an object with `"schema": 1`, checked in the shared serializer | done | CLI-270 |
| `--json` values from a fixed set are hyphenated | done | CLI-309 |
| `upgrade` syncs involved sources first; `--no-sync` opt-out | done | CLI-169 |
| `MIND_DEFAULT_LOBE` env var; `CLAUDE_HOME` legacy fallback | done | CLI-170 |
| `CLAUDE_CONFIG_DIR` names the default lobe of a new setup; `introspect` notes an existing one that does not link there | done | CLI-307, HARN-35 |
| config.toml `absorb-to` canonical (kebab); `absorb_to` parse alias | done | CLI-171 |
| Conventional verb aliases (add/install/uninstall/update/search/list/doctor/self-update); `detach` and `config target` removed | done | CLI-172 |
| meld/unmeld help states the install/uninstall defaults | done | CLI-173, CLI-174 |
| Exit-code contract: 0 success, 1 runtime error, 2 usage error | done | CLI-175 |
| `--accept-hooks=build`: run item build hooks non-interactively (CI installs) | done | HOOK-74 |
| `[source].namespace` declares a source's namespace | done | DSC-82 |
| Frontmatter reader strips a leading UTF-8 BOM | done | DSC-23 |
| `compare_url` suppressed for gitlab/bitbucket hosts (GitHub-shaped link was wrong for those forges) | done | CLI-188 |
| `introspect --json` includes `"schema": 1`; shape is `{"schema":1,"issues":[...],"sources":N,"items":N}` | done | CLI-189 |
| Hook consent disclosure adds a commit-pinned version-control browse URL alongside the labeled on-disk clone path | done | HOOK-24 |
| `mind hooks run` / `hooks list`: run or inspect a source's and items' hooks on demand (rerun skipped/failed/lost hooks); a target matching a registered source identity resolves as a source even when it contains `#`; an item's install hooks already run at the current commit are recorded and filtered from a later run, so a repeat `hooks run` on that item does not re-offer them | done | [install-hooks.md](install-hooks.md) (HOOK-100..105, HOOK-110), STO-75, CLI-194, CLI-195, CLI-196 |
| `meld --add-root`: compose extra convention roots with a manifest or authoritative source (install items a `marketplace.json` does not list); `dump` round-trips the recorded add-roots | done | DSC-84, DSC-85, DSC-86, DSC-87, MKT-17, STO-55, CLI-197, DUMP-11 |
| Item links: `learn`/`meld` a deep `tree`/`blob` skill URL as a single-item source instance (`host/owner/repo#path` identity, duplicates coexist); a malformed link tail reports the expected URL shapes | done | [item-link.md](item-link.md) (LNK-1..12, LNK-14, LNK-15, LNK-24, LNK-26) |
| Item links in `dump`: emit a link instance as a reconstructed deep-URL source entry | done | LNK-13 |
| Repo-spec identity parts (`host`, `owner`, `repo`) must each be a single safe path component; refused at parse time before any clone or delete | done | CLI-204 |
| TUI stdout capture writes to an exclusively created 0600 file in a 0700 temp dir, not a predictable create-and-truncate path | done | TUI-61 |
| `evolve` token safety: refuse a token carrying characters that would inject curl config directives | removed (STO-62: no curl invocation carries the token since 0.26.0; an unencodable token now fails the request) | STO-62 |
| A zero-item `meld` names the convention paths it scanned and the `--root`/`--add-root`/`--flat-skills` escapes, instead of reporting success with `(0 item(s))` | done | CLI-205 |
| A re-meld notes which discovery flags it ignored, instead of dropping them silently | done | CLI-206 |
| `meld` takes the name of a melded source, as `recall` shows it | done | CLI-289 |
| `meld --pin` on an already-melded source re-pins it: resolves against the current pin, re-checks-out the clone if the commit differs, records the new pin and commit | done | CLI-209 |
| `upgrade` reports an item whose recorded source is not registered distinctly from one blocked by the allowlist | done | POL-69 |
| Per-part `@`/`#` legality in `host`/`owner`/`repo`, closing an identity and clone-path collision between a repo named `foo@bar` and repo `foo` aliased `@bar` | done | STO-64, CLI-204 |
| An item link's path may not carry `@` or `#`, closing the same collision one segment over | done | LNK-16 |
| Metadata reads (`mind.toml`, item frontmatter, plugin and marketplace manifests) are size-capped at 8 MiB | done | DSC-91 |
| The metadata cap is configurable per invocation, per environment, or per config, and reported by `config show` | done | DSC-103..107, CLI-240, CLI-241 |
| `evolve` names the resolved release target triple before downloading, so a gnu to musl artifact change is visible up front | done | STO-65 |
| `evolve` verifies the downloaded archive's zipsign signature against the verifying keys built into `mind` (`release.pub`, `release-backup.pub`), with no external tool; a missing or bad signature aborts the swap | done | STO-88 |
| Bare `mind` prints help on stdout at exit 0 | done | CLI-207 |
| `learn <source-name>` hints at `learn --all <source>` when the query names a melded source rather than an item | done | CLI-208 |
| The fork note names the pre-existing instances by their registered identities, which are the handles `unmeld` accepts | done | STO-63 |
| A curator's `add-roots` on a `[discover].sources` entry is gated like `roots`, so it cannot override a nested source's authoritative export control | done | DSC-88 |
| Add-root de-duplication keys on (kind, path), so one directory can still contribute both a tool and a skill | done | DSC-89 |
| `hooks run`/`hooks list` error on a target that matches both a registered source and an installed item, with escapes for each reading | done | HOOK-105 |
| Accepted risk: item content hashing and copying, beyond the capped metadata and content text reads, is not size-capped | done | DSC-90 |
| Item content read as text (expansion, reference scans, `review`, preview) is capped at 16 MiB per file | done | DSC-125 |
| Managed-policy allowlist matching derives the base identity structurally from the source's fields, never by scanning an identity string for a `#`/`@` marker | done | POL-68 |
| Managed-policy `allow`/`lock` matching is always performed on the base `host/owner/repo` identity, never on an extended instance identity carrying an item-link `#path` and/or consumer `@alias` suffix | done | POL-67 |
| A repo spec may leave out `https://` (`github.com/owner/repo`), and its SSH form takes any login name | done | CLI-297 |
| A remote repo whose host is `local`, the identity of a repo on disk, is refused | done | CLI-298 |
| A shorthand prefix other than `github:` (`gh:owner/repo`) is refused | done | CLI-310 |
| A remote repo named in another letter case is the source that is registered; the host of an identity is lowercase | done | STO-104, STO-105 |
| Marketplace entries in a repo's subdirectory (`git-subdir`), under `metadata.pluginRoot`, or from a package registry (skipped); entries found by `sync` keep their pin, and sub-sources follow their entry's directory and metadata | done | MKT-19..22, STO-102 |
| A marketplace entry's `ref` follows the branch, or the tag, it names | done | MKT-25 |
| A note names the items a marketplace entry adds to or takes from a melded source | done | MKT-30 |
| An invalid marketplace entry, or one of a kind `mind` cannot fetch, is skipped and named; the other plugins meld | done | MKT-20, MKT-29, CUR-15 |
| Component paths in a `plugin.json` or a marketplace entry (`skills`, `agents`, `commands`, `workflows`), and a plugin that is one skill | done | MKT-26..28, WF-41, STO-103 |
| `ssh://user@host/owner/repo` parses: the identity host strips a userinfo prefix (split on the last `@`), the full authority is preserved in the clone url for the ssh scheme; userinfo is refused for `http`/`https` so a credential is never persisted into `sources.json` or emitted by `dump` | done | STO-67 |
| `Registry::load` revalidates identity parts, the identity alias, and pin values, dropping an offending entry with a warning rather than failing | done | STO-68 |
| Clone-path confinement: a destructive or clone operation refuses a resolved clone path that escapes the sources dir | done | STO-69 |
| Per-instance clone dir for item links: the clone leaf mirrors the identity, so link instances at different refs hold independent checkouts | done | STO-70 |
| `install.sh` Linux artifact resolution: musl preferred, one fallback to gnu, because the script is served from `main` but resolves against the latest release | done | STO-71 |
| `introspect` reports a per-source scan failure as an issue and completes the run | done | CLI-210 |
| `upgrade` reports a source it could not scan instead of reporting everything up to date | done | CLI-211 |
| A local-path spec is made absolute before the source is constructed; identity derives from the absolute path | done | STO-72 |
| `~`, `~/path`, `.`, and `..` are local-path specs | done | STO-97 |
| Commands that change `config.toml` keep the user's comments and layout | done | STO-99 |
| A symlinked `config.toml`, `sources.json`, or `settings.json` is written through and keeps its mode | done | STO-100 |
| `init-source --namespace` refuses an invalid namespace before it writes | done | INIT-14 |
| `Registry::load` migrates a relative local url to absolute when it resolves to an existing directory, rewriting `url` only, never `name` | done | STO-73 |
| `install.sh` requires curl or GNU wget on `PATH` before its first request, instead of surfacing a misleading generic download failure | done | STO-74 |
| `install.sh` runs only once it has arrived in full, and cleans up when interrupted | done | STO-101 |
| A nested `[discover].sources` relative local path resolves against the declaring `mind.toml`'s directory; a curator's own relative entry that resolves to a never-cloned sibling inside mind's managed sources tree is skipped with a warning rather than hard-failing the meld, since `dump`'s absolute entry for the same nested source still installs it | done | DSC-92, DSC-93 |
| A linked source whose working tree is gone is reported with an unmeld-or-restore message when named directly, and `meld` on an already-melded instance names it too, instead of reporting a healthy source with 0 items | done | CLI-212 |
| A source that cannot be scanned does not stop `recall`, `probe`, `learn`, `prune`, or a `meld` from using the others; a command naming it, and `dump`, still error | done | CLI-213, CLI-283 |
| `recall --json` and `probe --json` report each source that could not be scanned (`error`, `errors`) | done | CLI-284 |
| Output to a closed pipe is dropped, without a crash or a change stopped partway | done | CLI-287 |
| Output that cannot be written (a full disk) ends in an error, without a crash or a change stopped partway | done | CLI-294 |
| `review` treats a target naming an existing directory as a local path unless it first matches a melded source's identity, and notes the reading when it is also a valid owner/repo | done | CLI-214 |
| `InvalidRepoSpec` names the local-path forms; an owner/repo spec shadowed by an existing directory gets a note before any clone, printed at most once per ambiguous spec even though multiple call sites parse it | done | CLI-215, CLI-216 |
| Under `--json`, stdout is reserved for the single result document the invoked verb answers with: an advisory note, a progress line, and a nested verb's own output all route to stderr instead of leaking onto stdout ahead of or alongside the result | done | CLI-217 |
| `--json` is universal: every verb answers it with one JSON document, except a closed exclusion list (`dump`, `completions`, `man`, `evolve`, `init-source`); `review` answers with its findings document and folds a hard finding into the error envelope's `details` member, `hooks list` answers with its hooks document, and `hooks run` answers a successful run with an existed/ran/skipped tally | done | CLI-218, CLI-219, CLI-220, CLI-221, CLI-222 |
| A hook skipped for want of a terminal states the cause and the exact `hooks run` remedy (naming the `--event` it selected), for both a source target and an item target | done | HOOK-106, HOOK-107, HOOK-108 |
| A `meld`, `learn`, or `upgrade` that skips hooks for want of a terminal ends with the `hooks run` commands that run them | done | HOOK-200 |
| `hooks run` and `hooks list` fail when a matched source's `mind.toml` cannot be read | done | HOOK-204 |
| `hooks list`, `hooks run`, and a re-meld use the recorded `--install-hook` override and the curator-supplied hooks of a source | done | HOOK-206, HOOK-207 |
| `hooks run --event build` keeps the item's record and refuses an item with changes to upgrade | done | HOOK-201 |
| `unmeld` warns when it cannot read a source's uninstall hooks | done | HOOK-202 |
| `forget` with a source that cannot be scanned: other sources' hooks and dependents still count, its own items' hooks are warned about | done | HOOK-203 |
| Every printed remedy that splices a source-or-user-influenced identity into a runnable copy-paste command shell-quotes it (`mind unmeld`/`forget`/`meld`/`hooks run`), generalizing the `hooks run` rule so a crafted name cannot turn a pasted remedy into an injection | done | CLI-225 |
| `hook::is_tty` honors a `$MIND_TTY` override ahead of inspecting stdin, so the interactive-consent branches are reachable from a headless test | done | HOOK-109 |
| Registering a lobe creates its directory, so a preset for an uninstalled harness is reachable immediately | done | HARN-15 |
| An install fan-out that skips an unreachable lobe says so once per run, naming both remedies | done | HARN-16 |
| Registering a fan-out-mode lobe links every admitted installed item into it immediately; an occupied foreign target is reported with the `--force` remedy, not clobbered | done | HARN-17 |
| Lobe paths compared by the directory they name (`~`, relative, `.` components) in `config lobes add`/`remove`/`detect` and `introspect` | done | HARN-27 |
| Links a removed item left in a lobe that could not be written are reported and removed by `introspect` | done | LIFE-71 |
| `sync` replaces a damaged clone | done | CLI-293 |
| `unmeld --json` with a glob reports every source it matched | done | CLI-299 |
| `introspect --fix` carries on past a link it cannot recreate, and `--json` lists the repairs | done | CLI-300 |
| `introspect` reports an item whose source files cannot be read | done | CLI-301 |
| `config show` reports `absorb-to` | done | CLI-302 |
| `learn <url> --dry-run` previews an unmelded item link without registering it | done | LNK-25 |
| Links in a directory that is no longer a lobe: kept by `upgrade`, noted by `introspect` | done | HARN-28, HARN-29, HARN-31 |
| `config lobes remove --unlink` removes the links in the lobe, or in one removed earlier | done | HARN-30 |
| Links compared by the directory entry they name, through a respelled or shared lobe | done | HARN-32 |
| Snapshots change nothing when they collide or a copy fails | done | HARN-33 |
| A snapshot into a lobe `mind` links into names the command that replaces the links | done | HARN-34 |
| `introspect --fix` re-filters findings after repair; a lobe pruned in the same run is not also reported outstanding | done | HARN-18 |
| The TUI's lobes action shares `config lobes add`'s implementation (lobe-dir creation, kinds-filtered backfill, `--force`-gated foreign-file guard), so it carries the same guarantees with no separate implementation | done | TUI-62 |
| Selective lobe mode: `--local` on `learn`/`meld` scopes an install to the single registered project lobe the cwd sits inside, instead of the default fan-out | done | HARN-19, HARN-20, HARN-21 |
| A dangling-symlink path component is reported as a named broken link, not the OS's bare `File exists` | done | HARN-22 |
| `--json` treated as always non-interactive for a destructive confirmation (unmeld, forget --unmanaged, upgrade apply, evolve binary-swap, learn's dependency-closure confirmation) | done | LIFE-45 |
| `upgrade` refuses a rename that would evict a different installed item already occupying the new key, instead of silently deleting it | done | LIFE-46 |
| `upgrade` rename excludes the new install's own links from the old item's link cleanup, so a shared link path (e.g. an agent's bare-name link) is not deleted out from under the new install | done | LIFE-47 |
| A mid-batch `upgrade`/hook-rerun failure saves the manifest/registry for every already-applied item before the error propagates | done | LIFE-48 |
| `sync --upgrade --yes` forwards `--yes` into the upgrade pass instead of forcing it off | done | LIFE-49 |
| mind builds only for unix-like platforms (on Windows, under WSL) | done | LIFE-50 |
| `upgrade`'s rename-collision checks run after the pending report, so an aborting batch still shows what else was pending | done | LIFE-51 |
| `upgrade` and `sync --upgrade` install items new to a source installed whole; `--skip-new` defers them, `--ignore-new` records them as seen | done | LIFE-53, LIFE-54, LIFE-55, LIFE-56 |
| `mind prune [source]` removes installed items no longer part of a melded source (the `forget --dropped` set), narrowed by a source filter | done | CLI-261 |
| A source declaring `[source] prune = true` has the items a new commit dropped removed by the upgrade pass | done | LIFE-57, LIFE-58 |
| TUI poll re-scans a source's catalog only when its registry record changes (linked sources on the TUI-87 schedule) | done | TUI-85 |
| TUI poll runs on a background thread, off the input thread | done | TUI-86 |
| TUI lobes window shows the managed policy's lobes, and takes no change under a lobe lock | done | TUI-90 |
| TUI overlays taller than the terminal keep their keys and scroll to the highlighted row | done | TUI-91 |
| TUI redraws with a status line before it runs a confirmed action or a preview | done | TUI-92 |
| TUI text fields: `Ctrl-u` empties the field, other modified keys are not typed | done | TUI-93 |
| TUI: an available item whose name another source's installed item has says so, and is not installed over it | done | TUI-94 |
| TUI waits at most 3 seconds for a busy lock, and loads for the first time before it takes over the screen | done | TUI-95 |
| TUI shows the `--kind` and `--source` filters in effect; `--source` takes a glob | done | TUI-96 |
| TUI shows that its refresh fails until it works again | done | TUI-97 |
| TUI poll reads on-screen sources every tick, off-screen ones every 10s | done | TUI-87 |
| TUI builds dependency subtrees only below expanded nodes | done | TUI-88 |
| TUI loads with a source that cannot be scanned and shows its error | done | TUI-89 |
| Source-derived item descriptions (frontmatter and `[[items]]` overrides) are sanitized (ANSI/control/bidi stripped) at catalog capture, not per display site | done | DSC-94 |
| TUI: installed rows carry a `stale` flag with a drift marker and an explicit per-item upgrade-confirm list | done | TUI-63 |
| TUI: `?` opens a keymap help overlay; hint line names `/`, `h`/`l`, paging, and `?` | done | TUI-64 |
| TUI honors `NO_COLOR` (monochrome style) and falls back to an ASCII glyph set on a non-UTF-8 locale | done | TUI-65 |
| Text measurement for TUI wrapping/sizing uses display-width, not char count; truncated tree-row descriptions get a trailing `...` marker | done | TUI-67 |
| TUI: an empty Installed/Available group shows a call-to-action row instead of a bare blank list | done | TUI-68 |
| TUI: Esc on a settled search filter arms a clear on the first press and only clears on a second consecutive Esc | done | TUI-69 |
| TUI status/error line's row budget scales with terminal height instead of a flat 3-row ceiling | done | TUI-70 |
| `probe` also falls back to the non-interactive listing under `--ascii` or a non-UTF-8 locale | done | TUI-71 |
| `--accept-hooks[=<events>]` on every hook-running verb: bare accepts every hook, a list (`install,update,uninstall,build`) only those events | done | CLI-250, HOOK-150 |
| Hook results: one record per hook considered (outcome, exit code or signal, run time) in the `--json` document and error envelope, and on the closing frame line | done | HOOK-160, HOOK-161, HOOK-162 |
| Hook history: the newest `hook-history` results (default 100) in `~/.mind/hooks/history.jsonl`, shown by `mind hooks history` and as each hook's last result in `hooks list` | done | HOOK-163, HOOK-164, HOOK-167, HOOK-168, CLI-253 |
| Hook output logs: `--hook-log[=DIR]` / `hook-log` save each hook's output while still streaming it; owned logs are pruned with the history | done | HOOK-165, HOOK-166, CLI-252 |
| `hooks history --show` prints saved hook output; `--outcome`, `--event`, `--since` filters | done | HOOK-169, CLI-254 |
| `--hook-log-keep failed` / `hook-log-keep` keep only the logs of hooks that did not succeed | done | HOOK-170 |
| A Ctrl-C during a hook is recorded as `interrupted` and stops `mind` with exit 130 | done | HOOK-171, CLI-255 |
| A failed or interrupted hook's error names the item it belongs to | done | HOOK-205 |
| A failed hook exits 3, distinct from other errors | done | CLI-255 |
| An override's hook record names the declared commands it replaced, so `hooks list` shows its last result | done | HOOK-160, HOOK-168 |
| `hooks run` applies the recorded `--install-hook` override to install and update hooks, as `upgrade` does | done | HOOK-111 |
| The TUI details dialog shows the last hook result; a hook failure points at `hooks history` | done | TUI-83, TUI-84 |
| `mind hooks run --rerun` is a visible alias for `--force` | done | CLI-228 |
| `evolve`'s pin-a-version flag is `--to <VERSION>` | done | CLI-229 |
| `evolve` refuses a Homebrew-managed binary (canonical path under a `Cellar`) and points at `brew upgrade mind`; `--check` still reports | done | CLI-243 |
| `unmeld` accepts `remove`/`rm` as additional visible aliases | done | CLI-230 |
| `sync [source]` accepts an optional source filter, syncing every matching source | done | CLI-231 |
| `sync <filter> --upgrade`'s upgrade pass and its hook re-run are scoped to the filter's matched sources | done | CLI-232 |
| `upgrade --source <filter>` syncs and upgrades only the matched sources; composes with `[item]` | done | CLI-244 |
| `upgrade <source>`: a positional matching no installed item but a melded source upgrades that source; an item match keeps its meaning | done | CLI-262 |
| `upgrade <target>` that matches nothing is an error | done | CLI-305 |
| `meld` with nobody to ask needs `--yes` or `--register-only` | done | CLI-306 |
| `review` exits 4 on a hard finding, 1 when the target cannot be checked | done | CLI-308 |
| `sync <filter> --upgrade` names the filter's matched sources in the confirmation when it matched more than one | done | CLI-233 |
| Item-name capture rejects control/bidi/zero-width code points: a hard error for a `mind.toml` declaration, skip-with-warning in the convention scan | done | DSC-96 |
| `[[items]] link` target is confined to the item kind's directory; anything else is refused | done | DSC-97 |
| An unprefixed source whose bare item name contains `:` (the spelling a prefixed source produces) is warned about by `meld` and `learn` and reported by `review` as a `forged-namespace` advisory; the catalog scan itself stays silent, so the read-only surfaces and the `probe` TUI's poll tick never print it | done | DSC-99, DSC-101 |
| The scan's remaining degraded-state warnings (dead linked source, unparseable item manifest, unsafe item name, revalidation-dropped registry entry) are muted while the TUI owns the terminal and restored when it gives it back, so a persistent condition is not redrawn into the alternate screen every poll tick | done | DSC-102 |
| Blocked-character set extended to the Unicode format class (tag block, variation selectors, U+00AD, U+180E, U+2061-2064, U+206A-206F, U+FFF9-FFFB, U+3164, U+115F) | done | NS-73 |
| Blocked-character set covers every Unicode default-ignorable code point (ZWNJ/ZWJ, U+034F, Hangul/Khmer/Mongolian invisibles, reserved ignorables) | done | NS-75 |
| Broken-symlink diagnosis is substituted only for an `AlreadyExists` mkdir failure whose offending component is a `NotFound` symlink | done | HARN-23 |
| Resolved `evolve` target version is validated as a plausible release tag (which may carry a semver prerelease/build suffix) before any URL is built | done | STO-76 |
| TUI: staleness flag is memoized against a fingerprint of a stat-derived hash | done | TUI-72 |
| TUI: `u` applies pending upgrades without syncing first (the confirm modal says so); the applied set is exactly the confirmed key set by construction, and a confirmed key that became inapplicable before apply is skipped silently | done | TUI-73 |
| TUI: `u` recomputes staleness authoritatively before building the upgrade confirm list, bypassing the display-only hash memo | done | TUI-74 |
| The multi-source disclosure also fires when an `upgrade <filter>` (including the `'<suffix>#*'` form) resolves to installed items spanning more than one source | done | CLI-234 |
| The multi-source disclosure is emitted before the install-hook re-run pass, even with nothing pending, and is not suppressed by `--yes` | done | CLI-235 |
| TUI confirm/dialog strings render the sanitized display key; the identity key on a queued action stays raw | done | TUI-75 |
| TUI: `u` with nothing out of date says so and asks nothing | done | TUI-76 |
| `evolve --to` prerelease target ordering, and the leading-`v` strip | done | STO-77 |
| Dependency-tree rendering is bounded: each node's subtree renders once, a later occurrence is a `(seen)` leaf, with a depth/line cap and a truncation notice | done | DEP-64 |
| `meld <repo> --learn <NAME\|GLOB>` installs only the matching subset (repeatable, matches bare or effective name, dependency closure applies, conflicts with `--register-only`) | done | CLI-236 |
| An item link's unsatisfiable intra-source references: a `requires` entry is dropped with a warning, a sibling-naming token errors; both name the unmeld-then-`meld --learn` remedy | done | LNK-18 |
| A dropped `requires` is recorded on the installed item and surfaced by `recall`, `recall --json`, and `introspect` | done | LNK-19 |
| Ignored files: `[source].ignore` / `[[items]].ignore` plus a built-in VCS set exclude paths from both the store copy and the content hash, so an item can point at a directory holding more than itself | done | [ignore.md](ignore.md) (IGN-1..21) |
| `evolve` verifies TLS against the machine's certificate store, so an intercepting proxy's company CA is trusted; a certificate failure gets its own hint | done | STO-78, STO-79 |
| A GitHub request `evolve` makes that the endpoint refuses is its own error (`self-update-refused`), reporting the status, endpoint, and wait, and naming the token remedy (`GH_TOKEN`/`GITHUB_TOKEN`) when the environment supplies none | done | STO-80 |
| Update hooks: `event = "update"` runs at `upgrade` instead of re-running install hooks, for a source and for an item; install hooks stay the idempotent default | done | [install-hooks.md](install-hooks.md) (HOOK-120..127), CLI-195 |
| An item declares its own hooks: `install:`/`update:`/`uninstall:` frontmatter on any kind, and a scoped `mind.toml` (`[[hooks]]` only) in a skill or tool directory | done | [install-hooks.md](install-hooks.md) (HOOK-130..134) |
| The `command` item kind: `commands/<name>.md` discovered, stored, linked, namespaced, and upgraded like any other kind | done | [commands.md](commands.md) (CMD-1..9), DSC-14, STO-2 |
| A Claude plugin's `commands/` maps to the `command` kind (single plugin and marketplace in-repo entries), and is no longer reported as a skipped component | done | [marketplace.md](marketplace.md) (MKT-18), MKT-3, MKT-4 |
| Single-file item links: a `blob` URL to an `agent`/`rule`/`command` `.md` file installs as a single-item source instance, kind resolved by explicit `--kind` / `kind =`, else the containing directory, else the file's frontmatter | done | [item-link.md](item-link.md) (LNK-20..22), CLI-239, DSC-100, STO-81 |
| `dump` emits a file link as a `blob` URL, with `kind` when the instance recorded an explicit one | done | LNK-23 |
| `mind curate`: one pass over every registered curator that registers and installs newly listed entries, re-pins against the curator's directive, upgrades curated sources, reports entries the curator dropped, and offers `--adopt` to bring a pre-existing source under a curator's ownership (`--check`, `--yes`, `--prune`, `--no-sync`, `--adopt`) | done | [curate.md](curate.md) (CUR-1..24), STO-82 |
| The `workflow` item kind: `workflows/<name>.js` discovered, stored, linked, namespaced, and upgraded like any other kind; `meta` read for the description, `{{ns:}}` expanded in the file | done | [workflows.md](workflows.md) (WF-1..6, WF-8, WF-10, WF-12, WF-21..23, WF-25..27, WF-50..52) |
| A workflow the harness will not load, a `meta.name` that diverges from the item name, and a duplicate `meta.name` are reported by `learn`/`review`/`recall <item>`/`upgrade`, never enforced | done | [workflows.md](workflows.md) (WF-7, WF-24, WF-29..32, WF-53..55) |
| A plugin root's `workflows/` maps to the `workflow` kind | done | [workflows.md](workflows.md) (WF-40..42) |
| A project lobe needs no special handling for a workflow: the harness reads project workflows from `<project>/.claude/workflows/`, exactly where a filterless project lobe already links one; `link-project` never produces such a lobe (it resolves to a skill-only preset or `--subdir` filter), so only a bare `config lobes add <project>/.claude` links a workflow | done | [workflows.md](workflows.md) (WF-13) |
| An over-cap workflow `.js` is reported as hitting `mind`'s own metadata cap (named with `--max-metadata-size`), not asserted as a harness verdict | done | [workflows.md](workflows.md) (WF-56) |
| `export const meta` is recognized only at statement position; a decoy like `shim.export.const.meta` does not match | done | [workflows.md](workflows.md) (WF-57) |
| A `meta.name` carrying blocked characters yields no harness name and is a skip reason | done | [workflows.md](workflows.md) (WF-58) |
| One collision finding per colliding harness name, claimants capped with "and N more" | done | [workflows.md](workflows.md) (WF-59) |
| `recall <item> --json` carries the harness-facing name and divergence/collision findings | done | [workflows.md](workflows.md) (WF-60) |
| The convention scan classifies entries with `symlink_metadata`, not `is_file` | done | [discovery.md](discovery.md) (DSC-108) |
| A source manifest is read through a symlink only when it resolves inside the source | done | [discovery.md](discovery.md) (DSC-126) |
| A declared workflow item's path must be a file, not a directory | done | [discovery.md](discovery.md) (DSC-109) |
| One zero/unlimited rule for the metadata cap across flag, env, config, and library | done | [discovery.md](discovery.md) (DSC-110) |
| A present-but-undecodable `MIND_MAX_METADATA_SIZE` is a hard error, never a silent fallback | done | [discovery.md](discovery.md) (DSC-111) |
| A registered source whose prefix is now a reserved kind word: a consumer-set prefix is warned about once per scan, a source-declared `[source].namespace` is a hard error naming `unmeld` | done | [discovery.md](discovery.md) (DSC-112) |
| `completions` and `man` skip metadata-cap resolution, so a malformed cap never blocks them | done | [discovery.md](discovery.md) (DSC-113) |
| `--json` integers fit i64: the unlimited metadata cap is emitted as `i64::MAX` bytes | done | [cli.md](cli.md) (CLI-242) |
| Token and install-path scans are linear in the file's size | done | [namespacing.md](namespacing.md) (NS-76) |
| A kind-qualified ref with no source selector also matches the effective name `<kind>:<name>`; both matching is ambiguous | done | [namespacing.md](namespacing.md) (NS-74) |
| An unmanaged lobe workflow claims its harness name in the collision check | done | [workflows.md](workflows.md) (WF-61) |
| TUI: "Install enabled profiles" in the source dialog; a link conflict offers a `--force` retry; the confirm modal owns the keyboard and takes `f` to confirm an install with `--force` | done | [tui.md](tui.md) (TUI-79..82) |
| `meld --overwrite` / `learn --overwrite` accept every link-target overwrite without a prompt per conflict; the overwrite prompt takes `a` for all | done | [cli.md](cli.md) (CLI-246, CLI-247) |
| `--json` carries a workflow's `when_to_use` separately from `description` | done | [workflows.md](workflows.md) (WF-62) |
| `[discover].workflows` globs match only regular non-symlink `.js` files | done | [discovery.md](discovery.md) (DSC-114) |
| `[discover]` globs offer only matches shaped like the kind; a declared path that is missing or the wrong shape is dropped with a warning; one source offers a kind and name once | done | [discovery.md](discovery.md) (DSC-128..130) |
| Item-link skill and tool `TOOL.md` anchors are classified no-follow | done | [discovery.md](discovery.md) (DSC-115) |
| The `meta` reader rejects expression-headed strings; blank workflow description/whenToUse read as absent | done | [workflows.md](workflows.md) (WF-63) |
| Install profiles: a source declares named, composable item sets (`[profiles]`, cargo-feature style); `meld`/`learn --profile` installs them additively over `default`, the enabled set is recorded and tracked by `upgrade`/`curate`/`dump` | done | [profiles.md](profiles.md) (PROF-1..30) |
| Profile discovery after meld: `recall --profiles [source]` lists each profile's members, enabled state, and installed count with the `learn` command to enable it; `learn <source> --profile` with no value lists the same; the meld/learn header names both commands; a profile install prints a progress line and resolves in one catalog scan; the listing wraps to the terminal width | done | [profiles.md](profiles.md) (PROF-31..36) |
| A `[profiles]` table whose summed inclusion closures exceed 1,000,000 is refused at load, bounding `--all-profiles` and `review`'s profile lint | done | PROF-42 |
| `upgrade` warns about a source whose enabled profiles do not expand and upgrades the rest; `introspect` reports it | done | PROF-43 |
| Prune to the enabled profiles: items only a disabled or shrunk profile wanted are profile leftovers, removed by `prune` and by the upgrade pass of a source declaring `prune`; a re-meld with profile flags and a curator entry replace the recorded set | done | [profiles.md](profiles.md) (PROF-37..41) |
| `resource` item kind: a store-only file or directory under `resources/`, offered by convention only when an item references it, reached by `{{resources:name}}` | done | [resources.md](resources.md) (RES-1..14) |
| Path tokens (`{{tools:}}`, `{{resources:}}`, `{{path:}}`) are dependency edges, so a partial `learn` installs what they point at | done | DEP-8 |
| Hooks receive the enabled profiles: `MIND_PROFILES` (the source's enabled set) and `MIND_ITEM_PROFILES` (the profiles an item is installed for) | done | [install-hooks.md](install-hooks.md) (HOOK-140..143) |
| Release versions: a source declares its semver release tags (`release-tags`); `--pin version=<range>` (any cargo version requirement: `^1.2`, `<2.0`, `>=1.2, <2`, `~1.2`, `=1.2.3`) follows compatible releases, and a breaking release is applied only on a prompt or `--allow-breaking`; a source's default-branch `pin-version` (an exact version reads as its caret) shows as a recommendation next to a breaking release | done | [versions.md](versions.md) (VER-1..142) |
| Progress spinner on stderr for slow steps (clone, fetch, source refresh, item staging, catalog scan, a wait on another command's lock, `evolve` lookup and download) when stderr is a terminal; `--no-progress` / `MIND_PROGRESS`; notes, prompts, and hooks clear it first; git runs prompt-free under it and retries a suppressed prompt interactively | done | [progress.md](progress.md) (PRG-1..10) |
| Unified install prompt: `meld`/`learn`/`upgrade`/`unmeld` show one plan (items plus every hook, with an inspect path for item hooks) and ask once before anything runs; `[Y/s/r/n]` runs all hooks, skips all, reviews each, or cancels; an unclear reply re-asks, EOF takes the default | done | [install-hooks.md](install-hooks.md) (HOOK-180..186) |
| Every fixed-choice prompt rejects an unrecognized reply and asks again, and EOF takes the prompt's default; prompts appear only on a TTY, and without one a run that would prompt needs `--yes` | done | CLI-257, CLI-258, CLI-259 |
| Items hooks: a source `[[hooks]]` entry with `event = "items"` runs once per command after the source's installed set changes, getting the added/updated/removed items and the full installed set in `MIND_ITEMS_FILE`; pending until a run applies the current set; `hooks run --event items`; listed in the unified plan | done | [install-hooks.md](install-hooks.md) (HOOK-190..198) |
| Auto-update: a session-start trigger syncs and upgrades version-pinned sources at the level the consumer grants per source (`meld --auto-update`; the maintainer's `[source].auto-update` sets the default and the first-meld prompt), capped by policy: compatible releases, or breaking ones within the source's recommended range | done | [auto-update.md](auto-update.md) (AUP-1..30) |
| Multiple mind homes: extra homes from `MIND_HOMES` / the `mind-homes` config key, or with neither set any free directory, recorded under `source-homes`; `meld --home`, `learn <url> --home`, a curator entry's `mind-home`, or a source's `[source] mind-home` picks a source's home; each home keeps its own registry, manifest, clones, and store, and commands see the union; `dump`, `recall --sources`, and the TUI carry the home; scratch space falls back to a writable home; `meld --home` moves a melded source, and `upgrade` follows a source's new `mind-home` | done | [homes.md](homes.md) (HOME-1..17) |
| Source lobes: a source's `[source] lobe` or the consumer's `meld/learn --lobe` replaces the default lobe for its items, other lobes still linked; restricted to the mind homes once extra homes are set, otherwise any directory, called out at install; `upgrade` relinks items when it changes; an unwritable lobe is skipped with a note instead of failing | done | [source-lobes.md](source-lobes.md) (LOBE-1..9) |

## Documents

- [cli.md](cli.md) - the command surface: verbs, flags, output, exit status.
- [storage.md](storage.md) - on-disk layout, the source registry, the manifest.
- [discovery.md](discovery.md) - how a source's items are discovered and described.
- [namespacing.md](namespacing.md) - prefixes, `{{ns:}}` reference tokens, warnings.
- [lifecycle.md](lifecycle.md) - install, upgrade, uninstall, and drift semantics.
- [dependencies.md](dependencies.md) - within-source dependency resolution: a
  partial `learn` pulls in referenced siblings, with a dependency tree and order.
- [tui.md](tui.md) - the interactive TUI (`probe` default): browse, search, and
  the interactive front end for the CLI verbs.
- [policy.md](policy.md) - the enterprise managed policy: a fixed-path,
  admin-controlled file that restricts a client to trusted sources and locks
  related settings.
- [commands.md](commands.md) - the `command` item kind: harness slash commands
  (`commands/<name>.md`) discovered, installed, and namespaced like any item.
- [workflows.md](workflows.md) - the `workflow` item kind: harness subagent
  orchestration scripts (`workflows/<name>.js`), whose harness-facing name comes
  from the script's own `meta` rather than its file name.
- [install-hooks.md](install-hooks.md) - install hooks: a source-declared or
  user-supplied build command, gated by a safety prompt before it runs; and
  item-level build hooks (HOOK-70..73) that build an item's tooling at install.
  Also covers the update event (HOOK-120..127), which runs at `upgrade` in
  place of re-running install hooks, and where an item declares its own hooks
  (HOOK-130..132): scalar frontmatter keys, or a scoped `mind.toml` in a skill
  or tool directory. Items hooks (HOOK-190..198) run once per command with a
  source's installed set.
- [tooling.md](tooling.md) - resource and helper tooling: the `tool` item kind,
  path-reference tokens (`{{self}}`, `{{tools:name}}`, `{{path:ref}}`), and how an
  item references the tooling it ships.
- [resources.md](resources.md) - the `resource` item kind: a store-only file or
  directory a source's items read, reached by `{{resources:name}}` and offered
  by convention only when something references it.
- [init-source.md](init-source.md) - `init-source`, the maintainer scaffolder:
  generate a `mind.toml`, report the intra-source reference graph, and add
  `{{ns:}}` templating.
- [absorb.md](absorb.md) - `absorb`: claim an unmanaged lobe item into a
  version-controlled source the user owns, then install it through the managed path.
- [dump.md](dump.md) - `dump`: generate a pinned super-source `mind.toml` from the
  melded and installed state, to reproduce or share an agent home.
- [unmanaged.md](unmanaged.md) - unmanaged lobe items: skills, agents, rules,
  commands, and workflows present in an agent home that `mind` did not install, surfaced in `recall`/`probe` and
  removable via `forget` with a distinct not-managed-by-mind warning.
- [harness-lobes.md](harness-lobes.md) - cross-harness lobes: link skills and
  agents into non-Claude agent homes (Gemini CLI, Codex CLI, Antigravity, Devin) via a
  per-lobe `kinds` filter and detected-home presets.
- [item-link.md](item-link.md) - item links: a deep `tree`/`blob` URL to one
  skill, or one agent/rule/command file, inside a repo, consumed as its own
  single-item source instance with an extended `host/owner/repo#path`
  identity; several links into the same repo coexist as separate sources.
- [marketplace.md](marketplace.md) - consume Claude Code's native plugin manifests
  (`.claude-plugin/marketplace.json`, `plugin.json`) as a discovery source so a
  repo published for the built-in plugin system melds without re-packaging; the
  manifest is an input (a source), not a sink, and the store+symlink install model
  is unchanged.
- [curate.md](curate.md) - `curate`: reconcile the melded state with what the
  registered curators now declare (register and install newly listed entries,
  re-pin, upgrade curated sources, report entries a curator dropped).
- [ignore.md](ignore.md) - ignored files: which paths under an item are excluded
  from the store copy and the content hash, so an item can point at a directory
  that holds more than the item itself (a top-level `SKILL.md` at a repo root).
- [profiles.md](profiles.md) - install profiles: named, composable item sets a
  source declares in `[profiles]` (cargo-feature style), selected additively at
  `meld`/`learn`, recorded on the source, and tracked by `upgrade`, `curate`, and
  `dump`.
- [versions.md](versions.md) - release versions: a source's semver release tags,
  version-range pins resolved by `sync`, and the consent rules for taking a
  breaking release at `upgrade`.
- [auto-update.md](auto-update.md) - auto-update: a trigger that runs release
  resolution unattended, at the level a source's consumer grants, capped by
  policy.
- [progress.md](progress.md) - progress: the transient stderr spinner shown
  while a slow step runs, when it is on, and how it shares the terminal with
  notes, prompts, hooks, and git.
- [homes.md](homes.md) - mind homes: extra `~/.mind`-style trees a source can
  be melded into, and how commands see and write them.
- [source-lobes.md](source-lobes.md) - a lobe a source or its consumer names
  in place of the default lobe, and how an unwritable lobe is skipped.

## Conventions

- Each normative statement has a stable ID (e.g. `CLI-30`, `LIFE-14`). Tests cite
  these IDs (in `// spec: ID` comments) so a spec line maps to its verification.
  IDs are append-only: retire an ID by marking it removed, never reuse the number.
- A coverage gate (`tests/spec_coverage.rs`, run by `cargo test` and CI) fails
  when a defined ID is neither cited by a test nor in its ALLOWLIST. Adding a new
  requirement therefore forces a coverage decision: write a citing test, or
  allowlist it with a reason.
- "item" means a skill, agent, rule, command, workflow, tool, or resource. "source" means a melded
  repo. "store" means `~/.mind/store`. "link" means a symlink in a lobe (an agent
  home, default `~/.claude`).
- Statements use present-tense declaratives ("`mind learn` installs ..."). Where
  ordering matters it is stated explicitly.
- Paths honor the `MIND_HOME` and `CLAUDE_HOME` overrides (see storage.md).

## Glossary

- bare name: an item's name as it appears in its source repo.
- effective name: the installed name, `<prefix>:<bare>` when namespaced, else the
  bare name.
- effective prefix: the namespace in force for a source (see namespacing.md).
- stable identity: `(source, kind, bare_name)`, with the plugin's name for an
  item of a marketplace (MKT-23). Survives a prefix change.
- file registry: the `store` + `links` paths a manifest entry records for an item.
