# Changelog

All notable changes to `mind` are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project aims to
follow [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.61.0] - 2026-12-30

### Added

- `recall --json`, `recall <item> --json`, and `probe --json` mark an installed item that is out of date with `"outdated": true`, and a listing has the name it is installed under in `installed_as` when a namespace changed it. Only the text output said so.

### Changed

- `recall --json` and `recall --sources --json` have a source's namespace under `namespace`. It was `alias`; a script that reads `.alias` now reads `.namespace`. `recall --sources --json` no longer has `as_alias`, which repeated the `@<namespace>` at the end of `name`.
- `recall --json` no longer has what `mind` records for its own use: `install_hooks`, `items_hooks`, `profile_snapshot`, and `whole_snapshot`. `hooks list --json` has the hooks.
- `lobes` and `policy_lobes` in `config show --json` and `config lobes list --json` are lists of objects with `path` and `kinds`. In `lobes`, a lobe without `kinds` was a plain string, and `policy_lobes` was a list of paths.
- `recall <item> --json` has an absolute path in `store`, also for an item in the default home, where it was relative (`store/skill/review`).
- An unmanaged item in `probe --json` has a null `source`. It was an empty string.
- In `skipped` of `--json`, a source that a curator lists has the `reason` it was left alone, e.g. `source-not-allowed` when the managed policy does not allow it. It was `clone-failure` for everything. That is now only for a clone that failed.
- The managed policy spells its two underscored keys with a hyphen like every other key: `[[sources.auto-meld]]` and its `follow-branch`. The old spellings still work.
- Only `commands` can be a map in a plugin manifest, as in Claude. `mind` also followed a map under `skills`, `agents`, and `workflows`, and installed a skill under the name it gave. `meld` and `review` now name the key.
- `sync`, `upgrade`, and `curate` print a note when a marketplace's entry changes the items a melded source offers, e.g. after `curate --adopt`. They said nothing.
- The host in a repo URL is read without regard to letter case, also in the managed policy's patterns.
- `learn --dry-run` no longer waits for other read-only commands, or keeps them waiting.
- `forget --unmanaged` with nothing unmanaged says so and exits 0. It was an error.
- `forget --dropped --dry-run` and `prune --dry-run` with nothing to remove say so, as they do without `--dry-run`.
- `u` in the TUI with nothing out of date says so on the status line. It asked to upgrade anyway, and `y` could then install a source's new items, or remove and rename items, that no confirm had listed.
- Installing at a source, a kind, or the Available group in the TUI installs the items the search and the filters let show, and the confirm says how many. It installed the hidden ones too.
- An action in the TUI waits up to 3 seconds for another `mind` command and then says which one is running. The TUI froze until that command was done.
- The TUI shows the `--kind` and `--source` filters it was opened with, in the title of the search box and in an empty group.
- `hooks list --json` no longer repeats the text listing on stderr.
- `hooks run` takes `-f` for `--force`, as the other verbs do.
- `-h` describes each option in one line, and so do shell completions. `--help` still has the full text. `-h` printed whole paragraphs.
- A build for Windows stops with a message that names WSL. It failed with compiler errors.

### Fixed

- A repo spelled in another letter case (`Acme/agents` for `acme/agents`) is the source that is already melded, in `meld`, in an item link, in what a curator lists, and in a policy's `auto-meld`. It was melded a second time, and its items collided with the first one's. A repo melded again after `unmeld --keep-items` takes the spelling its kept items have. When a locked policy's `allow` does not match the melded spelling, `sync` names the source to unmeld.
- A curated source that fails to install no longer keeps the sources listed after it from being melded. `meld` installs the others, names the ones that failed, and exits 1. With `--json`, the error's `details` list what was installed and what failed.
- Aborting a curator's install hook at the prompt stops the whole `meld`. The sources listed after the first were still offered.
- `curate --adopt` drops the hooks the source's former curator declared, unless the new one declares them too. A managed policy that accepts only the new curator's hooks then ran them.
- `sync` and `upgrade` leave the directory and the component paths of a marketplace plugin as they are until `curate` applies the entry's new pin. They applied the new paths to the files of the old pin, and `upgrade` could prune the plugin's items.
- A marketplace plugin in another repo whose name `mind` reserves (`hook`, `mcp`, `plugin`, `prompt`) or that cannot be a namespace (`x/y`) installs without a namespace, as one in the marketplace's own repo does. It was skipped on every `sync`, and `curate` proposed it every time.
- The hooks in the `mind.toml` beside the `SKILL.md` of a plugin that is one skill are offered. They were ignored, and `review` did not list them.
- `review` of a melded source checks what is melded: the one plugin or item of a repo, or its `--add-root` and `--root` directories. It checked the repo as if nothing had been chosen.
- `meld <curator> --no-default-profile` with nobody to ask registers the sources and notes how many of their items it left. It registered them and then failed with `confirmation-required`. With `--recursive` it is refused before it clones, as without the flag.
- A managed policy's lobe lock without `targets` pins `~/.claude`, as documented. `MIND_DEFAULT_LOBE`, `CLAUDE_HOME`, and `CLAUDE_CONFIG_DIR` moved it.
- The note about a lobe whose parent directory is gone suggests `config lobes remove` only when that command would remove it, not for a lobe the managed policy or `MIND_AGENT_HOMES` names.
- The warning for a plugin command with a name like `a/b` or `..` says that a name must be a single path component. It named control characters.
- `gh:owner/repo` is refused. It was read as a GitHub owner named `gh:owner`.
- `config lobes add ''`, `config lobes remove ''`, `link-project ''`, and `review ''` are usage errors. An empty path, e.g. from an unset variable in a script, was taken for the current directory.
- `review --policy` refuses `--namespace`, which it ignored.
- `review` reports an item in a git submodule, or with one in it (`submodule`, advisory). `mind` does not fetch submodules, so a consumer gets no such item, or gets it without those files. `review` found no issues.
- The `confirmation-required` error under `--json` names `--yes` alone. It also suggested an interactive terminal, where `--json` does not ask either.
- `meld --auto-update=<level>` records the level also when an item then fails to install, or when there is nobody to confirm the install. `--auto-update=off` was dropped, and the source kept updating.
- A melded directory without a commit (not a git repository) runs its update hook once, as `hooks list` then says. The hook ran again on each `upgrade --no-sync`, and a hook that ran at `meld` was listed as never run. After a `sync`, `recall --json` had an empty `commit` for the source and `dump` wrote `pin-ref = ""`; the commit is null, and `dump` writes no pin.
- An `upgrade` whose install or update hook fails leaves the version that was installed. When another item had been upgraded in the same run, it removed that version, and the item stayed listed as installed.
- A hook that replaces its item's link, or an agent's own file (`sed -i`), and then fails no longer makes every later command fail with `transaction-journal`. When the link had replaced a file of yours (`--force`), your file is put back.
- An install that fails, or is interrupted, no longer leaves a copy of the item in `.tmp/staging`.
- `hooks run` and `hooks list` say that a malformed glob (`[bad`) is one. They said there is no source with that name.
- The TUI acts on exactly the item, or the source, that is selected. Forgetting an installed item could take an unmanaged one with the same name, or the other way around, and a name with a glob character selected the items it matches.
- The TUI lists an item that is installed under an older namespace once. It was also listed as available. An item with the name of another source's installed item is listed, marked `[name taken by <source>]`. It was hidden.
- `probe --source` takes a glob (`acme/*`) in the TUI too, where it matched nothing. An invalid one is an error.
- `--accept-hooks` in the TUI's meld input is refused when the managed policy turns it off, and otherwise covers the items hooks that run after the meld.
- A panic in the TUI while it draws, or inside an action, no longer leaves the terminal in raw mode without a message.
- The TUI redraws the whole screen after a `meld` or `unmeld` on a terminal that does not answer when asked where its cursor is, or answers late. Only what had changed was drawn.
- The TUI prints what it recovered from an interrupted command, and the scan warnings of a `meld` it runs, where they can be read. They were drawn over the tree, or lost.
- The TUI's key list fits a terminal of 24 rows, its input boxes keep the input in view on a short one, and the out-of-date marker comes before the description, where it is not cut off.
- A dependency that shows in several places in the TUI's tree is selected and expanded only where you are. The cursor jumped to its first row.
- `unmeld` no longer runs the uninstall hooks of a source's items after it warned that it could not read them, which it did for a source with a bad `[source].ignore`.
- `absorb` takes a destination spelled through a symlink when the scan root its `mind.toml` declares does not exist yet. It said the root was invalid. An absolute scan root, or one that leaves the destination through a symlink, is refused before anything changes.
- A `{{ns:name}}` in a file over 16 MiB makes no dependency. Installing leaves such a file as it is, but `learn` still pulled the item in.
- A source's full name always selects that source. When it was also the end of a longer name (`github.com/a/tools` and its mirror `gitlab.com/github.com/a/tools`), `unmeld` and `review` called it ambiguous and `sync` fetched both, and an item link whose path has a glob character (`skills/pdf[x]`) could only be named with the character escaped.
- An item installed under an older namespace, whose rename `upgrade` has not applied yet, is not installed a second time under its new name by `learn`, a curator's `install`, a profile, or `auto-meld`. `learn` names the `mind upgrade` that renames it. `recall --profiles` counts such an item as installed.
- `forget`, `prune`, and `recall --tree` know the dependencies of such an item too. `forget` did not name what depends on the item it removes, and `prune`, `forget --profile`, or an `upgrade` of a source that declares `prune` could remove what the item needs.
- `upgrade --ignore-new` prunes what only the ignored items need in the same run, for a source that declares `prune`. It took a second `upgrade`.
- An item installed before its repo became a marketplace belongs to one plugin. When several plugins have an item with that name, `recall` and `probe` listed all of them as installed, and `learn` and `upgrade` did not install the others.
- `unmeld`, `forget`, and `prune` do not read the manifest again for each item they remove, which took seconds for a source with many items.
- `cargo test` passes in an unpacked `.crate` again. The crate had left out the docs and the workflows that some tests read.
- Enabling a profile no longer records its name on an item of another source that has the name of one of its members.

## [0.60.0] - 2026-12-25

### Added

- `CLAUDE_CONFIG_DIR`, the directory Claude Code reads in place of `~/.claude`, is the default lobe of a new setup. An existing `config.toml` is not changed: `introspect` notes when items are not linked in that directory, with the command that links them.
- `evolve` also accepts a release signed with a backup key, whose private half is kept offline, so a lost or leaked signing key can be replaced without a reinstall.

### Changed

- `upgrade <target>` that matches neither an installed item nor a melded source is an error (`upgrade-target-not-found`), as it is for `forget`, `prune`, and `sync`. It reported up to date and exited 0.
- `review`, also with `--policy`, exits 4 on a hard finding, so a CI job can tell it from a run that failed (exit 1). It exited 1 for both. A `--policy` file that cannot be read is an error, not a finding.
- The `reason` of a `skipped` entry in `--json` is hyphenated like every other value (`source-not-allowed`, `clone-failure`, was `source_not_allowed`, `clone_failure`), and so are the `action` of `auto-update run` (`auto-update-run`) and of `config auto-update` (`config-auto-update`). `curate` prints the same reasons.
- `meld` that has nobody to ask (stdin is not a terminal, or `--json`) needs `--yes` or `--register-only`, and is an error (`confirmation-required`) without either. A new source is refused before it is cloned. It registered the source, installed nothing, and exited 0. The `pending_items` count is gone from the `--json` result.

## [0.59.0] - 2026-12-25

### Added

- `review` reports each `[discover]` pattern that matches no item (`empty-glob`, advisory) and each item the source declares or ships that is not offered (`item-not-offered`, hard), e.g. an `[[items]]` path that does not exist. It called such a source publishable.
- `review` reports a path after a token (`{{self}}/scripts/run.sh`), and a tool's `bin`, that names no file of the item (`missing-file`, advisory). Such an item installs, and the path in its text leads nowhere.
- A repo or item link may be given without its `https://` (`meld github.com/owner/repo`), and the SSH form with any login name (`org-12@github.com:owner/repo`), which was read as a GitHub owner.
- A marketplace plugin in a subdirectory of another repo (`git-subdir`) is melded as that plugin alone, whatever else its repo offers, and `sync` follows it when the marketplace moves it. A bare plugin path starts from `metadata.pluginRoot`, and `skills` may be one string or name a directory of skills.
- A Claude plugin's `skills`, `agents`, `commands`, and `workflows` keys say where its components are, in its `plugin.json` or its marketplace entry, e.g. `"skills": "./more-skills"`. `mind` read only an entry's `skills`, and said nothing about the others. `meld` and `review` name a declared path with no component at it.
- A Claude plugin that is one skill, with a `SKILL.md` at its root, is offered as that skill. It offered nothing.
- `learn`, `sync`, and `upgrade` with `--json` list each source the managed policy does not allow in `skipped` (reason `source_not_allowed`). `learn` answered `installed` with nothing installed; it is `no-op` now.
- `hooks list` shows the `--install-hook` command a source was melded with, and marks the hooks it replaces (`replaced_by` in `--json`).
- `introspect --fix --json` lists what it repaired in `repaired`.
- `config show` reports `absorb-to`.
- `curate` handles the plugins a marketplace lists in other repos like any curated source: it registers a new one, follows a changed pin, and reports a renamed one. It only upgraded them, and proposed to drop a renamed one.
- `recall --sources` takes a source filter (`recall --sources 'acme/*'`, or `--source`), which was ignored.
- A managed policy rules on hooks with a `[hooks]` table: `accept` lists the sources whose hooks run without the prompt, `lock = true` skips every other hook, and `allow-accept-hooks = false` refuses `--accept-hooks`. `hooks list` shows which hooks it accepts or forbids, and the hook history has the outcome `forbidden`.
- `recall --sources` shows the version a Claude plugin declares (`plugin-version:1.2.0`), which only `--json` had.

### Changed

- `meld --learn` with several matches, and a curator's `install-items`, install as one batch: one preview, and nothing installs when one of the items is refused. The items ahead of it stayed installed.
- An `[[items]]` entry whose path is missing or is not what the kind is made of (a file for a skill, a directory for an agent) is skipped with a warning, and the source's other items install. A missing path stopped the install partway, and the others installed as something the harness does not load.
- An `[[items]]` skill may name its `SKILL.md` as the `path`. It installed as a link to the file, which the harness does not load.
- A plugin whose `plugin.json` has an `agents`, `commands`, or `workflows` key offers what the key lists in place of the default directory, as in Claude. Items only the default directory has are no longer offered: `upgrade` warns about the installed ones, and `mind prune` removes them.
- The `skills` of an in-repo marketplace entry add to the plugin's `skills/` directory. They limit the plugin to those skills only when its `source` is the marketplace's own root, where several plugins can share one `skills/`.
- An invalid entry of a marketplace (an unsafe `source` or `skills` path, a pin that is refused, no `name`) no longer makes the whole marketplace fail to meld. The entry, or the path, is skipped with a warning, and `review` reports it.
- The version shown for a plugin that a marketplace lists in another repo is the one in its `plugin.json`, as in Claude. The marketplace entry's applies when there is none; it won before.
- `config lobes` and the other commands that change `config.toml` keep your comments and layout. They wrote the whole file again.
- The TUI lists the items a suggested source offers before it asks to meld it. It gave only their number.
- The TUI closes the confirm and shows `Working...` while an action runs. The confirm stayed on screen, as if `y` had done nothing.
- `Ctrl-u` empties the TUI's search box and inputs. It typed a `u`, as `Ctrl` or `Alt` with any other letter did.
- Installs and upgrades sync the installed files to disk before they are recorded, so a power cut does not leave a recorded item with empty or missing files.
- `--json` with `--dry-run` has outcome `dry-run` for `forget`, `prune`, `unmeld`, and `upgrade`, as `learn` has (was `preview`), and a `target`.
- The `target` of `--json` is the filter given, or `*` when there is none, for every verb that takes one. `sync` left it empty, `upgrade` gave `all` even with a source filter, and `forget --dropped` gave the flag's name.
- Update dependencies.

### Fixed

- `meld` of a source that is already melded keeps running your `--install-hook` command in place of the source's own install hooks. It offered the hooks you had replaced, and ran them under `--accept-hooks`.
- `hooks list`, `hooks run`, and `meld` of a source that is already melded include the hooks a curator declared for it. One skipped at the first `meld` could not be run later: `hooks run` said the source declares none.
- The first `upgrade` after `meld --install-hook` no longer runs the command again when the source declares an update hook and has not changed.
- `sync` of a source pinned to a release range keeps it at the recorded commit when its clone has to be made again after the release's tag moved, or was left at another release by an interrupted `upgrade --allow-breaking`. It recorded the other commit under the old release.
- `introspect --fix` carries on past a link it cannot recreate, e.g. because `skills` in an agent home is a file, and reports the reason. It stopped there, without the other repairs.
- `review` no longer calls the harness's own files (`~/.claude/settings.json`, `~/.claude/CLAUDE.md`), a whole directory of items, or a glob such as `~/.mind/store/**` a hardcoded install path, and reports a path that a file repeats once.
- `review --fix` and `init-source --template` no longer wrap the name of a tool or resource in `{{ns:}}`, which reaches neither, and `meld --verbose` and `review` no longer advise it. `review` reported the token they had written (`ns-tool-reference`), and now reports one that names a resource.
- `introspect` reports an installed item whose files in the source cannot be read. It said all was good.
- `unmeld --json` with a glob that matches several sources reports each of them, in `sources`. It reported only the last one.
- `unmeld` of a source whose clone cannot be deleted drops the source and names the directory left behind. It failed with the items gone and the source still melded.
- `hooks run` on an item whose hooks have all run says so, as it does for a source. It printed nothing.
- `learn --dry-run` of an item link that is not melded changes nothing. It registered the source, and ran its install hooks under `--accept-hooks`.
- An item link copied from a browser with `%20` or another escape in its path (`tree/main/skills/my%20skill`) finds the item.
- `curate --prune` removes what the curators dropped after its upgrades, so one that fails leaves the dropped sources in place. A run that fails names the change it stopped at.
- `curate` offers a source to another curator that lists it (`adopt`) once the curator that registered it was unmelded or dropped it. It reported nothing, `--adopt` refused it, and the source was never updated again.
- `curate` skips a newly listed source that it cannot clone, as `sync` does, and applies the other changes. The run stopped there, every time.
- `sync` skips a newly listed source whose entry is invalid (e.g. an unknown `kind`), and `curate` leaves it out of the plan. Both failed.
- A marketplace plugin whose repo you may not read no longer makes the whole marketplace fail to meld, or every `sync` fail. It is skipped with a warning.
- `absorb` refuses an item whose name is installed already (kind `absorb-name-taken`), and a destination the locked managed policy does not allow. It removed the item from the agent home, installed nothing, and reported success.
- `absorb --force` that fails to copy or commit puts the destination's old content back. It was deleted, with any uncommitted edits.
- `absorb --force` works when the destination already holds the same content. `git` had nothing to commit, and `absorb` failed.
- `absorb` whose `meld` step fails leaves the destination repo clean and names the commit it made. The working tree was left with the file deleted.
- `upgrade` and `curate` do not fetch a source the locked managed policy does not allow. They moved it to the newest commit, then skipped its items.
- `learn` of an item the managed policy does not allow no longer previews or asks about its dependencies.
- An item with glob characters in its name (`pdf[x]`) installs from `install-items` and from a policy's `auto_meld`. Another item was installed, or none.
- The command `meld` prints to install a curator's `install-items` later names those items. It installed everything the source offers.
- `sync --json` and `upgrade --json` print why a source could not be fetched, read, or provisioned on stderr. Only the number of failures was reported.
- An item whose hook left read-only directories in it (Go's module cache is read-only) can be upgraded and removed. Doing so failed with `Permission denied`, as did every command after it.
- An old copy that `mind` cannot delete, e.g. because a hook made files in it as another user, is left with a warning that names it. Every later command failed.
- An item with a read-only file (mode 0444) that contains tokens installs. It failed with `Permission denied`.
- `expand: ./run.sh` expands the tokens in `run.sh`. The entry was accepted, and the tokens stayed as written.
- An item file with very many `{{` and no closing `}}` no longer takes hours to scan. The time grew with the square of the file's size, and `mind` held its lock meanwhile.
- One marketplace plugin that comes from npm, a zip archive, or a command no longer makes the whole marketplace fail to meld. It is skipped with a warning.
- A marketplace plugin whose `ref` is a branch or a tag is recorded as following that branch or pinned to that tag. It was recorded as pinned to a commit: `sync` did not move one that names the repo's default branch, and a policy with `pinned = true` let a branch pass. Run `mind curate` for the ones melded before. A `ref` that is an abbreviated commit is refused, and the plugin skipped; `sha` takes one.
- A source whose `pin-ref` names a branch stays at the commit it was melded at. `sync` moved it, unless the branch was the repo's default.
- A plugin that `sync` finds newly listed in a marketplace is registered at the commit, tag, or branch the marketplace pins, with its version and description. It followed the plugin's default branch.
- The description and version of a plugin that a marketplace lists in another repo survive `sync` and `upgrade`, and follow the marketplace's entry and the plugin's `plugin.json`. The first `sync` dropped the description, and the version stayed the first one.
- `sync` and `upgrade` record the label, version, and description of a `plugin.json` a source gained, and drop those of one it lost. They kept what `meld` had recorded.
- Two in-repo plugins of one marketplace can have items of the same name (`a:setup` and `b:setup`). Only the first plugin's was installed, and `recall` called the other outdated, with nothing for `upgrade` to do. Agents of one name share a link, so `meld` installs the first and names the one it skips.
- A file that several entries of a marketplace share is offered once, by the first. It was listed under each.
- A reference token or `requires` entry in a marketplace plugin's item names the item of its own plugin, else that of the only other plugin that has one, under that plugin's namespace. `{{ns:lint}}` in plugin `b` became `b:lint` when only `a` has a `lint`, `{{path:skill:setup}}` failed as ambiguous when both have a `setup`, and `learn` installed the `setup` of both.
- `meld` counts everything a Claude plugin declares that `mind` does not install: each hook, MCP and LSP server, monitor, theme, output style, and executable in `bin/`, also for the plugins in a marketplace. It counted at most one hook and one MCP server, and said nothing for a marketplace.
- A repo with both a `plugin.json` and a `marketplace.json` offers the items of the marketplace's other in-repo plugins too. Only its own plugin's were offered, without a message.
- `review` checks the items of a Claude plugin under the plugin's name, their namespace. It reported no bare mention of a sibling there (`unguarded-reference`).
- `review` and `init-source` no longer report a bare mention of a sibling agent. An agent keeps its name under a namespace.
- `ssh = true` works for a repo whose https URL has a port. The port ended up in the SSH path.
- A repo URL whose host is `local` is refused. `mind` took it for a repo on disk, which a managed policy may allow.
- A repo with a plain file named `tools`, `rules`, `agents`, `commands`, `workflows`, or `skills` can be melded. It failed with `Not a directory`.
- A `[discover]` glob offers only what an item of its kind is made of. `skills/*` installed the whole `skills` directory as one skill, listed once per match, `agents/*` a subdirectory as an agent, and `tools/*` a `README.md` as a tool. Two matches of the same kind and name are an error; one of the two was installed.
- A changed `config.toml` that is a symlink, e.g. into a dotfiles checkout, stays one, and keeps its file mode. It was replaced with a regular file.
- An SSH login refused by a server that also takes other methods (`Permission denied (publickey,password)`) counts as an authentication failure. It got no hint, `on-auth-failure` did not apply, and a passphrase or password was not asked for while progress was shown.
- A `mind-home` in a `mind.toml` that is a relative path is refused. It named a directory under wherever `mind` ran, so `upgrade` run from elsewhere moved the source.
- A `meld` that fails, e.g. on a `mind.toml` that does not parse, removes what it cloned.
- The warning for a curated source skipped because its `mind.toml` does not parse or the managed policy refuses it gives that reason. It said the clone failed.
- `auto-update run --if-stale` runs when the last run is recorded in the future, e.g. under a wrong clock. It skipped every run until then.
- A blank `bin` in a `TOOL.md` or `[[items]]` entry falls back to the file named after the tool, as a missing one does.
- A managed policy file that cannot be reached (its directory is not searchable, or it is a symlink that leads nowhere) is an error on every command. It was ignored, without a message.
- `init-source --namespace` and `--flat-skills` edit a `[source]` table in any form TOML allows. With a quoted key, `source.namespace = ...`, or an inline table they wrote a `mind.toml` that does not parse. A `--namespace` that is not a valid namespace is refused. It was written, and `mind` then refused the source.
- Melding a suggested source in the TUI applies the namespace, pin, and kind its curator gives it. It melded the plain repo.
- The TUI's preview of a suggested source refuses one the managed policy does not allow, before it clones, and uses `ssh = true`.
- A source melded over SSH is no longer suggested in the TUI, and a repo listed under two namespaces is suggested for both.
- A confirm in the TUI that is taller than the terminal keeps its keys on screen and says how many lines are cut. The details dialog wraps a long description, which was cut after one line, and long lists scroll.
- A source's details in the TUI name its plugin manifest origin, and every plugin's namespace for a marketplace. They showed no origin, and only the first plugin's namespace.
- The note after `meld` that a source curates others no longer appears for a marketplace whose plugins are all in its own repo.
- `Enter` on a dependency in the TUI finds its line when the Installed or Available group is collapsed, and goes to the one of its own source.
- The TUI draws its borders in ASCII with `--ascii` or a non-UTF-8 locale.
- `install.sh` runs only once it has arrived in full, so a dropped connection no longer runs part of it. An interrupted install removes its temp directory.
- `install.sh` treats any `MIND_REQUIRE_ATTESTATION` value but `0` as on. `true` left the check optional.
- `install.sh` says it needs `curl` or GNU `wget` when only BusyBox's `wget` is there, e.g. on Alpine. It failed with "could not download latest release metadata".
- `install.sh` over `wget` no longer stalls, now and then, for ten minutes after a download that ends at once.
- A command whose output cannot be written, e.g. to a full disk, finishes, prints the error, and exits 1. It crashed partway, or with `--json` exited 0 with the output missing.
- `review` no longer says that a hardcoded `~/.mind/store/tool/<name>` path does not resolve. It does in the default mind home without a namespace, and the message says so.

## [0.58.0] - 2026-12-24

### Added

- `config lobes remove --unlink` removes the links `mind` made in the lobe, including one removed from the config earlier.
- `recall --json` puts an `error` (`kind`, `message`) on each source that could not be scanned. `probe --json` and `recall --tree --json` list them in a top-level `errors`.
- `review` reports a source that offers no items (`no-items`, advisory). It found no issues in one whose layout or `[discover]` globs matched nothing.

### Changed

- One source that cannot be scanned (e.g. its `mind.toml` does not parse) no longer makes `recall`, `probe` and its TUI, `learn`, `prune`, or the install step of `meld` fail. They warn and go on with the other sources. `recall` marks the source and still lists its installed items, and `prune` keeps them. Naming the source (`learn owner/repo#item`, `prune owner/repo`) still fails with its error.
- An item link may name a tag (`learn https://github.com/owner/repo/tree/v1.2.0/skills/foo`), and stays on it. It was refused with "the remote has no branch with this name".
- `learn` or `meld` of an item link that is already melded, with another ref in the URL, says the ref is ignored and prints the command that moves the link. It said there was nothing to do.
- `introspect` notes each directory that holds installed items' links and is not a configured lobe, with the commands that link there again or remove the links (`unconfigured-lobe` in the `--json` `notes`).
- A `[discover]` kind written as a plain list (`skills = ["packages/*/SKILL.md"]`) is refused with the form to write, `{ include = [...] }`.
- `config lobes remove` of the last configured lobe notes that items now link into the default one, and of a lobe the managed policy also names, that they still link into it.
- Under a managed policy with `[lobes]`, `config lobes list` and `config show` print the policy's lobes, and only those when they are locked. They printed the ones in `config.toml`, which a lock ignores. `--json` adds `policy_lobes` and `lobes_locked`. The TUI's lobes window lists them too, and takes no change under a lock.
- The error of an item's hook that failed or was interrupted names the item, not only its source.
- `auto-update run` says when no source is allowed to auto-update, instead of that everything is up to date.
- The error for a source name that matches nothing suggests the same repo melded under a namespace (`did you mean 'github.com/owner/agents@jk'?`).
- `recall` and `probe` say when `--source` or `--kind` matches nothing. `recall` printed nothing, and `probe` said "no items match ''". `recall --tree` notes that it ignores both.
- `introspect`, and `upgrade` when it cannot fetch a source, keep the line breaks of the error they report.
- Update dependencies.

### Fixed

- `forget`, `unmeld`, `prune`, and an `upgrade` that renames an item no longer delete a file or directory of yours that took the place of the item's link. They leave it, with a warning. `introspect` reports it (`replaced-link`). It said all was good.
- `mind` run from a git hook (e.g. `post-merge`) no longer writes to the repository the hook belongs to. Git passes `GIT_DIR` and `GIT_INDEX_FILE` to its hooks, and `meld`, `sync`, and `upgrade` ran their git commands on that repository, damaging its index.
- `forget`, `unmeld`, and `prune` remove the store copy when `MIND_HOME` is written with `..` (e.g. `../state`). They left it behind with a warning.
- `upgrade` and `learn` replace a link `mind` made while `MIND_HOME` named the same directory another way (e.g. through a symlink). They refused it as not managed by `mind`.
- `upgrade` no longer removes, without a message, the links in a directory that is not a lobe now: one taken out of the config, or every configured lobe when run with `MIND_AGENT_HOMES`. It keeps them, and names the directory when a rename means it cannot.
- `sync` and `upgrade` follow a source's default branch when its repository renames it or picks another. They failed with git's "couldn't find remote ref", or stayed on the old branch.
- `absorb --to lib` (a relative path without a leading `./`) works. It committed the item into `lib`, then failed.
- `absorb` without a terminal and with no destination configured says how to set one (kind `no-absorb-destination`, was `confirmation-required`). It said to re-run with `--yes`, which does not help there. `absorb --json` in a terminal fails the same way instead of asking.
- `absorb` into a directory that is already a source records the item at the commit it just made, not the one last synced.
- `install-items` in a curator's entry accepts a name without a kind (`"review"`). Such a ref passed the check at `meld`, then installed nothing without a message.
- `curate` warns about an `install-items` ref that names nothing the source offers (`install_item_not_offered` in the `--json` `skipped`).
- `curate` registers a second entry for a repo under another namespace. It reported it as a change of the first one's namespace.
- The command `curate` prints for a changed namespace keeps the entry's pin, item list, and curator. It melded the repo directly, with all of its items.
- A relative `MIND_HOME` no longer installs links that lead nowhere, and a blank `MIND_HOME`, `CLAUDE_HOME`, or other directory variable counts as unset instead of naming the current directory. A leading `~` in `MIND_HOME`, `MIND_DEFAULT_LOBE`, and `CLAUDE_HOME` is expanded.
- `upgrade` no longer removes the link it just made when a lobe's path in the config now reaches the same directory through a symlink.
- Piping output to a command that stops reading (`mind completions bash | head -1`, `mind learn review | true`) no longer crashes `mind` before it finishes.
- `forget` no longer skips an item's uninstall hooks and the check for items that depend on it, without a message, when another source's `mind.toml` cannot be read. `forget --profile` removed items still in use then. When the item's own source cannot be read, `forget` warns that the hooks do not run.
- `curate` prints why a curator or curated source could not be read, once. It listed only `curator_unreadable`, repeated the error for each check, and then said the curated sources are up to date.
- `review --fix` leaves an item's own name in its text alone, as `init-source --template` does. It rewrote headings and ordinary words (`# review`, "house style" in a rule named `style`) to `{{ns:}}` tokens.
- `hooks list` and `hooks run` fail with the file's error when a source's `mind.toml` cannot be read. They reported that it declares no hooks. `hooks list '*'` warns and lists the other sources.
- `recall` no longer says the items of a local source whose directory is gone were removed upstream. It told you to run `mind prune`, which keeps them.
- `meld`, `learn`, and `upgrade` refuse a symlink inside an item before installing anything, with one error (kind `item-symlink`, was `io`). They installed the items ahead of it and then stopped. `review` reports it as a hard finding; it called the source publishable.
- `introspect` no longer reports a link deleted by hand from a removed lobe as missing on every run.
- The error for a file in the way of an item's link suggests `--force` only for a command that has it. `upgrade` and `introspect --fix` do not.
- `introspect` reports the links that dangle after the mind home was moved to another directory, and `--fix` makes them again. It said all was good.
- `recall`, `probe`, and `forget --unmanaged` no longer take `mind`'s own links for unmanaged items after a lobe's path in the config changes to a symlink to the same directory. `forget --unmanaged` removed them.
- `introspect` no longer reports those links as missing from the lobe.
- The error for an `upgrade` that would give two items one name prints commands that resolve it. `mind meld -N` added a second copy of the source and left the collision, and `mind forget` could name an item not installed yet.
- `recall` names the item a pending rename is installed as, and `introspect` gives its new name (it said "namespace changed to" and the item's name).
- `introspect` no longer says a melded local directory that is not a git repository has no clone. A deleted clone or directory is one issue, not two.
- A source whose clone was deleted is reported as that, with `mind sync` as the fix (error kind `no-clone`), instead of "scan root '.' is not a directory in the clone".
- `review` reports every token that does not resolve, not the first in each file, and names the file when it is not the item's `SKILL.md` or `TOOL.md`. So does the error of an install that such a token stops.
- `absorb` of an item `mind` installed says that it is managed already (kind `absorb-managed`). It said the item is not installed.
- `meld` of an empty remote repository says it has no commits (error kind `no-commits`) instead of printing git's output. `meld` of a bare local repository without a pin is refused (`bare-repository`). It was registered with no items.
- `curate` re-pins a curated item link that is not on the ref in the curator's URL, whether the curator changed the ref or you re-pinned the link. It reported everything as up to date.
- `meld` takes the name of a melded source, as `recall` shows it (`meld github.com/owner/repo --pin tag=v1.2.0`). The version pin command `recall` suggests for a source on a release tag uses it, and always failed.
- The commands `meld` prints for applying a curated source's `add-roots` yourself work. They named a source that was melded already, where the flag is ignored.
- `dump` of a source installed through its `default` profile alone reproduces it. It wrote `profiles = []`, which installs nothing.
- `dump` lists the installed items of a profile that the source no longer declares. They were left out, so the reproduction lacked them.
- `config lobes remove --snapshot` leaves the links in a lobe inside the removed one, and in a directory it shares with another lobe.
- `--snapshot` on `config lobes add`, `config lobes remove`, and `link-project` changes nothing when a target is occupied or a copy fails. It stopped partway.
- `recall` works while the managed policy cannot be read. It printed its list and then failed. It now warns that it leaves out the unmanaged items.
- `review --policy` keeps the line breaks of a parse error, and `link-project` refused by a lobe lock no longer calls itself `config lobes add`.
- `--snapshot` on `config lobes add` and `link-project` into a lobe `mind` already links into names the command that replaces the links with copies (`config lobes remove <path> --snapshot`), which now also works on a lobe removed from the config earlier. It said the links were not `mind`'s, and `--force` replaced them while leaving them recorded.
- `sync` and `upgrade` clone a source again when its clone is damaged (e.g. its `.git` was deleted). They failed with git's "not a git repository" on every run, and `introspect` found nothing wrong.
- `introspect` reports a link that `forget` left in a lobe it could not write (`leftover-link`), and `--fix` removes it. The note about such a lobe names the command that finishes the work. It said to run the same command again, which does not help after `forget` or `learn`.
- An error no longer prints the same cause twice.
- `introspect` reports a deleted link once, not twice, and a lobe whose project is gone as one issue instead of one more per item.

## [0.57.0] - 2026-12-22

### Removed

- The hidden old spellings of renamed flags. Each is now a usage error that names the current flag:
  - `meld --link-only`: `--register-only`
  - `unmeld --unlink-only`: `--keep-items`
  - `meld --as` and `review --as`: `--namespace`
  - `meld --follow-branch B`, `--pin-tag T`, and `--pin-ref C`: `--pin branch=B`, `--pin tag=T`, and `--pin C`
  - `evolve --version V`: `--to V`
  - `--dangerously-skip-install-hook-check` and `--dangerously-skip-hook-check`: `--accept-hooks=install,update,uninstall`
  - `--dangerously-skip-build-hook-check`: `--accept-hooks=build`
- The deprecated `mind.toml` keys. A source that sets one is refused with an error (kind `mind-toml-removed-key`) naming the replacement, and while one is melded, `recall`, `upgrade`, and the other commands that scan sources fail, naming it, until its author fixes it (then `mind sync`) or it is dropped (`mind unmeld`). Every `mind` since 0.13.0 reads the replacements:
  - `[source] prefix`: `[source] namespace`
  - `[source] install`: a `[[hooks]]` entry with `run`
  - `[[discover.sources]] as`: `namespace`
- The `guidance` array in `config lobes detect --json`, which was always empty.

### Changed

- `recall --tree --json` prints `{"schema": 1, "items": [...]}` instead of a bare array. A script that reads the array now reads `.items`.
- `recall <item> --json` (with or without `--tree`), `config show --json`, `config lobes list --json`, `config lobes detect --json`, and `evolve --json` carry `"schema": 1`, as every other `--json` document does.
- An unknown key in `config.toml` also says to run `mind evolve` if a newer `mind` wrote it. One in a source's `mind.toml` that declares no `min-mind-version` says the same.
- Installing, upgrading, and removing items sync the disk about a third as often, and the interrupted-change journal no longer grows more expensive with each item. An older `mind` cannot recover a journal this version leaves behind.
- `upgrade <name>` notes on stderr when the name matches no installed item or melded source. It still exits 0.
- `learn <name>` with no match names `mind probe <name>` once, in the error, instead of in the error and a hint. `learn --dry-run` of an installed item says it is already installed.
- A `meld`, `learn`, or `upgrade` that skips install, update, or build hooks because there is no terminal ends with the `mind hooks run` commands that run them.
- The "is not installed" error points at `mind recall`. It and "no item matches" name the whole ref (`other#review`), not only the bare name, which may be installed from another source.
- `hooks run` on an installed item its source dropped says so (error kind `item-dropped`) instead of calling it not installed.
- `learn` notes on stderr when a selected item's name is installed from another source. It printed only "already installed".
- Pinning a local directory that is not the root of a git repository says so (error kind `not-a-repo-root`) instead of printing git's "does not exist".
- `recall` shows a source's tag, branch, or commit pin after its commit (`[1a2b3c4d tag v2.0]`), as it already did a version range.
- A pin to a branch, tag, or commit the remote does not have says so in one line (error kind `invalid-ref`, was `git`) instead of printing git's output.
- `evolve` stops a download larger than 256 MiB.
- `sync --upgrade` is no longer marked deprecated.
- Update dependencies, including off the yanked `serde` 1.0.229, `sha2` 0.11.2, and `pin-project-lite` 0.2.18.

### Fixed

- A `sources.json`, `manifest.json`, or interrupted-change journal with a newer schema names its version instead of failing with a JSON parse error.
- `sync` and `meld` of a version-pinned source no longer fail when the default branch's `mind.toml` uses keys this `mind` does not know.
- A pinned `meld` checks the `lobe`, and whether a curator's `roots`, `add-roots`, `flat-skills`, and `hooks` apply, against the `mind.toml` at the pinned commit instead of the default branch's.
- An installed item whose store copy was deleted is no longer reported as fine: `introspect` names it, `recall` and `probe` mark it out of date, and `upgrade` reinstalls it.
- A `mind.toml` parse error keeps its line breaks, so the caret points at the offending text again instead of being joined onto one line.
- Under a non-English locale, an authentication failure is recognized: `meld` and `sync` print the credential hint, and a curator's `on-auth-failure` applies.
- `hooks run --event build` keeps the item's profiles and hook run records, which it dropped: disabling a profile then left the item installed, and its install hooks were pending again. On an item with upstream changes it names `mind upgrade` instead of installing them without running the update hooks.
- `hooks run` refuses a source that a locked managed-policy allowlist does not permit. Only its uninstall hooks still run.
- `upgrade` no longer repoints another source's agent link when an agent's frontmatter `name` changes to one already in use. It refuses, with error kind `agent-collision`, before changing anything.
- An item whose declared `link` is a path another installed item links at is refused (error kind `link-collision`) instead of taking the link over.
- An agent collision in a `learn` or `meld` of several items is refused before any of them is installed, and the `mind forget` command it prints names the installed agent's own ref (`agent:jk:dev`). When `meld` refuses a name collision, it also names the colliding agents, which the suggested namespace does not help.
- `recall` lists the items that `unmeld --keep-items` left installed, under their source's name. They were missing from its text and `--json` output. The `--json` entry of such a source has `"melded": false` and a null `url`.
- `introspect` reports an item whose source is not melded as `source-not-melded` instead of `removed-upstream`, and names `mind prune` for both. It no longer reports every item of a source it could not scan as removed upstream.
- `dump` warns about the installed items it leaves out because their source is not melded.
- `introspect` no longer reports a lobe written with `~` in `config.toml`, including the default `~/.claude`, as vanished, and `introspect --fix` no longer removes it from the config. A relative entry is left alone too.
- `config lobes remove` matches a lobe however its path is spelled (`~/.agents`, `./.devin`, or the full path), and `--snapshot` freezes its links. `config lobes add` and `detect` recognize a lobe configured under another spelling.
- `forget`, `prune`, and `upgrade` warn when they leave an installed item without a dependency, and `introspect` reports it as `missing-dependency`. Each names the `mind learn` command that installs it.
- `upgrade` no longer fails for every source when one source's enabled profile names an item it does not offer. It warns, leaves that source's profile changes for later, and upgrades the rest. `introspect` reports it as `profiles-not-expanded`.
- `learn <source> --profile` lists the profiles enabled earlier as enabled, in its header and in the `--json` `profiles`.
- `~/repo` in a repo spec that no shell expanded (quoted, in a `mind.toml`, or typed into the TUI) is the local directory. It was read as a GitHub repo owned by `~`. `mind meld ..` works, as `mind meld .` does.
- `meld --pin branch=<name>` refuses a name that is only a tag. It melded, and every later `sync` failed.
- `unmeld` warns when a source's `mind.toml` no longer parses, so its uninstall hooks do not run. It removed the source without saying so.
- `upgrade` keeps the line breaks of a `mind.toml` error in its "could not check" warning.
- `config show` and `config lobes detect` print plain ASCII when output is not a color terminal or `--ascii` is given.
- `sync` works when git's `clone.defaultRemoteName` is set to something other than `origin`. A source melded with that setting has to be unmelded and melded again.
- `evolve` runs when `config.toml` has a malformed `max-metadata-size` or an unknown key.

## [0.56.0] - 2026-12-14

### Added

- The Homebrew formula installs bash, zsh, and fish completions and the `mind(1)` man page.

## [0.55.3] - 2026-12-14

### Fixed

- `recall`, `probe`, and the `learn` and profile tables keep their colors on a color terminal.
- The hook history file is created owner-only, instead of narrowed to owner-only after it is created.
- A `[[items]] link` that names only a kind directory (`link = "skills"`) is rejected at scan, so it can no longer replace a lobe's whole `skills/` with a link to one item.
- A git failure's error message strips escape sequences from git's output (including a remote's `remote:` lines), its url, and its arguments on every path, not only the top-level `meld` and `sync`.
- The SSH remedy in the authentication hint is shell-quoted, so pasting it cannot run a command carried in a source's owner or repo.
- `meld` and `sync` print git's output with its line breaks intact instead of joined onto one line.
- A network repo spec whose owner or repo contains a bidi override or invisible character is refused, and the refusal shows such characters as `\u{..}` escapes instead of printing them raw.
- A malformed `sources.json` or `manifest.json` is named by its path in the error, so an extra home's file is told apart from the default home's.
- `introspect --fix` recreates a recorded link only inside a lobe mind trusts, so a doctored manifest cannot have it plant a link at an arbitrary path.
- `forget` removes a recorded path only inside a lobe mind trusts: a lobe named only by an extra home's own manifest or registry no longer counts, so a doctored entry there cannot have it remove a file.
- A failed copy or hash no longer leaves a partial staging tree behind.
- A source's `mind.toml`, `.claude-plugin/plugin.json`, or `marketplace.json` that is a symlink leading outside the source, or to nothing, is refused instead of read, so a source cannot use one to probe or read a file elsewhere on the machine.
- A marketplace entry named `command`, `workflow`, or `resource` no longer becomes its items' prefix, which made them read as kind-qualified refs (`command:foo`).
- An item link whose path contains a control, bidi, or invisible character is refused at parse, since the path joins the source's identity; an unparseable repo spec or item link is echoed with such characters escaped.
- An item link to a symlinked `.md` file is refused at scan, as a symlinked skill directory already was, instead of failing at install.
- A curated source's unknown `install-items` ref is stripped of escape sequences in the error that names it.
- A `mind.toml`, plugin manifest, size-cap, or I/O error strips escape sequences from the path it names and the text it echoes, including a nested source's `source` string in its validation errors.
- An unknown kind in a lobe's `kinds` filter is answered with all seven kinds, not five.
- A `[profiles]` table with a very long inclusion chain is validated without overflowing the stack.
- The warning for a `sources.json` entry dropped at load strips escape sequences from the entry's name.
- The `running ... hook` lines of `meld`, `unmeld`, and `hooks run`, and the `meld` and `unmeld` skip notes, strip escape sequences from the hook's declared name.
- `config lobes remove --snapshot` no longer deletes a real file or directory found at a recorded link path, and neither snapshot direction follows a recorded link spelled with `..` out of the lobe. The same holds for the backfill `config lobes add` runs into a new lobe.
- The unreachable-lobe note shows a control character in the lobe's path as a visible escape, and the duplicate-source warning strips the home paths it names.
- The `--dry-run --json` hook rows of `forget`, `prune`, `unmeld`, and `upgrade` report a named hook's command under `command` (it held the hook's name) and add a `label` field.
- `review` and `hooks list` report a tool's `build` hook (`review` as an `item-hook` advisory, `hooks list` as a required `build` row); both left it out. `review`'s hook advisories read "an optional" instead of "a optional".
- An insecurely owned or permissioned system policy file warns once per command instead of once per policy read; the `probe` TUI prints the warning before it takes the terminal and never writes it onto its screen. The TUI's repo-spec preview and registry suggestions no longer print the "also a directory here" note onto its screen.
- The `probe` TUI leaves raw mode and restores the previous panic hook when it fails to start after enabling raw mode.
- The `probe` TUI keeps an action's status-bar summary when a hook it ran printed bytes that are not UTF-8.
- `config auto-update off` keeps a `SessionStart` group in `settings.json` that was already empty; it removes only a group the trigger's removal empties.
- `sync` and a re-pin keep a plugin source's `plugin.json` description instead of clearing it, and `sync`, `upgrade`, and a re-pin refresh the plugin's description and version.
- A `[profiles]` table whose inclusion chains reach more than 1,000,000 profiles in total is refused when `mind.toml` loads, so `--all-profiles` on it cannot run for hours; `review`'s profile lint and profile expansion no longer redo work per included profile.
- `--if-stale` and `--every` refuse a duration with a sign (`+1d`), as they already did with a space or a fraction.
- `config auto-update --json` lists the `settings.json` files it changed (`files`) and the non-Claude lobes it skipped (`skipped_lobes`).
- `install.sh` strips one leading `v` from `MIND_VERSION`, as `evolve --to` does, instead of requesting a `vv<version>` release that does not exist.

## [0.55.2] - 2026-12-07

### Changed

- Update `serde_json` to 1.0.157, fixing RUSTSEC-2026-0649 and RUSTSEC-2026-0650.

## [0.55.1] - 2026-12-01

### Changed

- Update `self_update` to 1.3.4, which uses `zipsign-api` 0.3 (RustSec advisory fix) to verify update signatures. This moves `curve25519-dalek` to 5.1.0, fixing RUSTSEC-2026-0620.

### Fixed

- `dump` honors a source's direct pin when the dump is re-melded.
- `recall` keeps installed items in its trees when a source's catalog fails to load.
- `introspect` recognizes linked Git worktrees.
- Unmanaged cleanup preserves directories with Markdown-style names.
- `absorb` validates its destination before writing any files.
- `probe` scans only the sources it was asked to select.

## [0.55.0] - 2026-11-22

### Added

- `MIND_REQUIRE_ATTESTATION=1` makes `resources/install.sh` require a valid
  build-provenance check: the install stops if `gh` is missing or the check
  fails. The check now also pins the release workflow as the signer.

### Changed

- The release workflow creates a release as a draft, checks the uploaded
  assets, then publishes it. A draft left by a failed run is re-uploaded; a
  published release is verified (asset set, checksums, build provenance) and
  never changed.

### Fixed

- `resources/install.sh` replaces `mind` atomically (staged in the install
  directory, then renamed), refuses a directory at the executable path, ends a
  wget download at the same 600 s deadline curl has, and no longer reads a
  version from a failed `releases/latest` transfer.
- A version pin's resolved release tag, which comes from the remote's tag list,
  gets the same checks as a typed pin (no leading `-`, no `:` or `*`) before it
  is used in a fetch refspec.
- Reading an item's content as text (token expansion, the reference scans,
  `review`, the `probe` preview) is capped at 16 MiB per file, so a source
  cannot exhaust memory with a file that compresses well in git. A larger file
  is skipped like a non-UTF-8 one.
- `resources/install.sh` refuses a `MIND_VERSION` (or latest-release tag) that
  is not a release-tag shape, so it cannot add a path segment to the download
  URL or move the archive path out of the temp dir.

## [0.54.0] - 2026-11-21

### Added

- Managed-policy key `[sources].allow-insecure-transport` (default `true`).
  `false` refuses an `http://` or `git://` meld before cloning
  (`insecure-transport-forbidden`) and sets `GIT_ALLOW_PROTOCOL=https:ssh:file`
  (narrowed by any existing value) on every git child, which also covers sync,
  `review`, submodules, and redirects.

### Changed

- `config.toml` records `known-lobes`, the lobes of sources in other mind
  homes that `mind` linked items into. Crash recovery trusts those instead of
  the lobes an extra home's own config lists.
- A repo spec whose scheme is not https, http, ssh, git, git+ssh, or ssh+git
  is refused (`unsupported-repo-scheme`). git reads `<helper>::<address>` as a
  remote helper call, and `ext::` runs a shell command.
- A network repo spec whose host is not a hostname (optional `:port`, or
  bracketed IPv6), or whose owner or repo contains `?`, is refused.
- Item file walks and `[discover]` globs no longer follow symlinks. A glob
  through a symlinked directory matches nothing, and a symlink inside an item
  is not walked.
- `absorb` commits only the item's path, refuses a symlink inside the item
  before writing anything, and a failed `learn` restores a symlinked lobe entry
  as the symlink.
- A file with an execute bit hashes differently, so `upgrade` picks up an
  upstream `chmod +x`. Installed items that ship an executable file show as
  changed once and are re-linked on the next `upgrade`.
- Hook commands on consent surfaces are shown with control characters escaped
  instead of stripped.
- A curator's roots and hooks are gated only when its `mind.toml` declares its
  own discovery.
- Updated dependencies.

### Fixed

- Every git child runs with `core.fsmonitor` off (needs git 2.31 or later), so
  `review <path>` no longer runs a command named in the reviewed repo's
  `.git/config`.
- A clone's `core.sshCommand` is read from system and global git config only;
  a `.git` in the temp dir could supply the command a non-interactive clone was
  given.
- A marketplace entry's `skills` path that resolves outside the clone is
  skipped.
- `review` resolves a `{{self}}/...` or `{{path:...}}/...` reference only when
  it stays inside the item, so it cannot report whether an arbitrary file
  exists.
- Uninstall and in-place upgrade remove only links into a store when the link
  is outside every lobe.
- A tag pin clones the tag when a branch has the same name.
- A marketplace plugin source's pin keys are applied.
- `curate` upgrades a repinned source's items in the same run.
- Frontmatter must be closed, plain-scalar comments are stripped, and a
  multibyte dedent no longer panics.
- A workflow template literal ends at its own closing backtick.
- The unmanaged scan skips dot-entries and wrong-type entries.
- An ignore entry with a leading `!` is refused.
- A non-UTF-8 prompt reply asks again.
- `dump` omits `namespace` for a source's own prefix, and leaves gated add-root
  items out of `install-items`.
- `init-source` patches only the `[source]` table, finds a quoted or spaced
  header, and escapes control characters.
- A spinner frame is no longer drawn after the erase on Ctrl-C or SIGTERM.

## [0.53.1] - 2026-11-18

### Fixed

- Frontmatter values resolve YAML quote escapes (`''` in single quotes; `\"`,
  `\\`, `\n`, `\t` in double quotes) and accept a `# comment` after the closing
  quote. A value wrapped onto more-indented lines is read in full instead of
  only its first line. This applies to descriptions and to the `install:` /
  `update:` / `uninstall:` hook scalars.
- A workflow's `meta` strings resolve `\xHH`, `\uHHHH` (including surrogate
  pairs), `\u{H...}`, `\b`, `\f`, `\v`, and line continuations as JavaScript
  does. A `meta.name` written with one of these no longer reads as its escape
  text, which reported a false name divergence (WF-24).
- An `ignore` entry with an interior `.` or empty component (`a/./b`, `a//b`,
  `scratch/.`) is normalized and matches the path it spells instead of
  matching nothing. An entry naming only the item root (`.`, `./`) is refused.
- A numeric prerelease identifier too large for a 64-bit integer orders
  numerically, below any alphanumeric identifier, instead of as alphanumeric.
- A FIFO, socket, or device node in an item tree fails the install copy and
  the content hash with an error naming it. A FIFO previously hung the command
  while it held the lock.
- Moving a source's clone to another mind home across filesystems recreates a
  FIFO instead of hanging on it, skips a socket or device node with a note on
  stderr, and caps the copy at 1024 nested directories.
- Content hashing streams file contents instead of reading each item whole
  into memory. A file that changes size while it is being hashed is read again,
  then reported as an error. A file that keeps growing is read only one byte
  past its stated size. Hash values are unchanged, except for a directory
  holding two file names that differ only in bytes that are not valid UTF-8.
- The install copy and the cross-filesystem clone copy open each file
  non-blocking and check the opened handle, so an entry swapped for a FIFO
  after the type check fails instead of hanging.
- The `probe` TUI's change-detection walk is capped at 128 nested directories
  like the content hash, so a pathological item tree is an error rather than a
  stack overflow.

## [0.53.0] - 2026-11-18

### Added

- `upgrade --dry-run` previews against the current checkouts without fetching,
  running hooks, or changing installed items. It lists the breaking releases it
  would leave unapplied, the source moves a newly declared `mind-home` would
  make, and the dependencies and install hooks of new items. It cannot be
  combined with `--allow-breaking`.
- `forget`, `prune`, and `unmeld` take `-n`/`--dry-run`, showing the selected
  items, paths, dependents, and hooks without removing anything or running
  hooks.
- Installs, uninstalls, and hooks inside a command are journaled in
  `<home>/.tx-journal.json`. If `mind` is killed mid-change, the next command
  rolls the change back, or finishes it if it had committed. A journal naming
  paths outside the configured homes, stores, and lobes, or one over state
  another `mind` has since changed, is refused and kept; the error says how to
  discard it. Previous copies are held in `.tmp/tx/` (was `.tmp/backup/`) until
  the change commits.

### Changed

- `evolve` verifies the downloaded archive's zipsign (ed25519) signature
  against the release key built into `mind` (`release.pub`), and no longer runs
  `gh attestation verify`. A missing or bad signature aborts the swap with
  `signature-verification-failed`, which replaces the
  `attestation-verification-failed` error kind. No external tool is needed.
  Release archives are still attested, so `gh attestation verify` and
  `install.sh` keep working.

## [0.52.0] - 2026-11-13

### Changed

- `config lobes detect` offers the global `devin-cli` lobe (`~/.config/devin`)
  for any Devin install: Devin Desktop and the Devin CLI both read its
  `skills/` for every workspace. It no longer offers the `devin` project lobe
  or prints `link-project` advice; `devin` and `link-project` remain for
  skills only one project should see. Under `--json`, `guidance` is now
  always empty.

## [0.51.0] - 2026-11-12

### Added

- A command holding the state lock exclusively records itself in
  `<home>/.lock.holder` (pid, command line with URL credentials removed, cwd,
  start time), and removes it before releasing the lock. A command waiting on
  the lock names the holder in its wait step, e.g. `waiting for another mind
  command to finish: mind upgrade --yes (pid 4242, running 1m15s)`, and
  follows a change of holder while it waits. A record left by a crashed
  holder is ignored. The lock itself is unchanged, so older and newer
  binaries still exclude each other; a holder that writes no record shows
  the bare label.

## [0.50.0] - 2026-11-10

### Changed

- With no `MIND_HOMES` and no `mind-homes` config key, `meld --home`, a
  source's `[source] mind-home`, and a curator entry's `mind-home` take any
  directory that is missing, empty, or already a mind home, not only
  `~/.mind`. The home is recorded under the new `source-homes` config key so
  later runs read it, and called out in bold the first time. Setting
  `MIND_HOMES` or `mind-homes` restricts homes and lobes to that list as
  before, and `source-homes` is then not read. `config show` lists
  `source-homes`, and `--json` adds `source_homes` and `homes_restricted`.
- `home-not-allowed` errors name the reason a home was refused.

## [0.49.0] - 2026-11-09

### Added

- Source lobes: a source's `[source] lobe = "<dir>"`, or the consumer's `meld
  --lobe <dir>` / `learn <url> --lobe <dir>`, names a lobe its items link into
  in place of the default lobe (`~/.claude`); other lobes, project lobes
  included, still get links. A relative lobe is taken against the source's
  mind home. With `MIND_HOMES` or `mind-homes` set it must lie under an
  allowed home; otherwise any directory is allowed. The install confirmation
  names the lobe in bold, and marks one outside every mind home. `upgrade`
  moves the links when a new commit adds, changes, or drops it, and `meld
  --lobe` on a melded source moves them at once. A lobe a new commit names
  that is not allowed holds back only that source's upgrade, and `introspect`
  reports it.

### Changed

- `meld --home <dir>` (and `learn <url> --home`) on a source already melded in
  another mind home moves it there, with its installed items and the curated
  sources that follow it, instead of refusing. `upgrade` reinstalls an item
  whose store copy is in another home than its source's.
- `upgrade` moves a source whose `[source] mind-home` names another home in
  a new commit, with its items, unless its home was chosen with `--home` or a
  curator entry's `mind-home`. A source melded with `--home` before this
  release has no record of that choice, so it follows its own `mind-home`;
  run `meld --home` again to keep it where it is.
- A move rebuilds a tool with a build hook in its new home. Where the build
  hook cannot run (no terminal, no `--accept-hooks=build`), the move does not
  happen: `meld --home` is refused (`move-needs-build`), `upgrade` keeps the
  source in place, and `auto-update run` holds the release.
- A lobe that cannot be written (permission denied, a read-only filesystem)
  is skipped with a note instead of failing `learn`, `meld`, `upgrade`,
  `forget`, or `introspect --fix`. A link already pointing at the store copy
  is left alone, so an in-place upgrade writes nothing in the lobe.

## [0.48.0] - 2026-11-09

### Added

- Mind homes: extra `~/.mind`-style trees listed in `MIND_HOMES` or the
  `mind-homes` config key. `meld --home <dir>` or a source's `[source]
  mind-home` melds a source into one; each home keeps its own registry,
  manifest, clones, and store, and every command sees all homes as one set
  while writing each source back to its own home. `learn <url> --home` and a
  curator entry's `mind-home` pick a home too; `dump` records it, and `recall
  --sources` and the `probe` source dialog show it. With `~/.mind` read-only,
  `absorb` into an extra-home source, `review`, and the `probe` preview still
  work.

### Changed

- `auto-update run` warns instead of failing when it cannot save its state.

## [0.47.0] - 2026-11-08

### Added

- Items hooks: a source `[[hooks]]` entry with `event = "items"` runs once per
  command that changes the source's installed items, after the items' own
  hooks. `$MIND_ITEMS_FILE` names a JSON document listing the items added,
  updated, and removed since the hook last ran successfully, plus the full
  installed set. A skipped or failed run stays pending and is offered again
  by the next `upgrade`, or on demand with `mind hooks run <source> --event
  items`. `--accept-hooks=items` accepts it, and `init-source` scaffolds an
  example. On a terminal, `meld`, `learn`, `upgrade`, and `unmeld` list it in
  their hook plan, and `probe` actions offer it too.

### Changed

- Update dependencies to their latest compatible versions.

## [0.46.0] - 2026-11-03

### Added

- `mind prune` also removes profile leftovers: items installed only for a
  source's profiles that its enabled profiles no longer include, because the
  consumer switched to fewer profiles or the author took the item out of a
  profile. An item learned by name, and one another installed item depends
  on, is kept. A leftover's uninstall hooks run, so `prune` takes
  `--accept-hooks`.
- A source declaring `[source] prune = true` has the upgrade pass remove its
  profile leftovers too, listed under `no longer in the enabled profiles, to
  prune`.
- `meld --json` and `curate --json` list the profile leftovers a changed
  profile set left behind in `profile_leftovers`.

### Changed

- `meld <source>` with `--profile`, `--no-default-profile`, or
  `--all-profiles` on a source that already has profiles enabled now replaces
  the enabled profiles instead of adding to them, computed as a first meld
  computes them. `learn <source> --profile` still adds. The re-meld names the
  items the old set left behind and `mind prune <source>`.
- `curate` sets a curator-owned source's enabled profiles to exactly what its
  entry selects, disabling a profile the entry no longer lists (the change
  says `disables <names>`). On a source declaring `prune = true`, the same run
  prunes what the disabled profiles left.

## [0.45.0] - 2026-11-02

### Added

- `mind prune [<source>]` removes every installed item that is no longer part
  of a melded source: its source no longer offers it, or the source was
  unmelded with `--keep-items`. The optional filter is the one `sync` takes,
  matched against the source each item came from. It is the same operation as
  `forget --dropped`, which still narrows by item. The hint `upgrade` prints
  for a dropped item and `recall`'s `(removed upstream)` marker now name
  `mind prune`. An item the scan skips because its own `mind.toml` will not
  parse is still shipped, so neither `prune` nor `forget --dropped` removes
  it, and `recall` marks it `(its manifest upstream is unreadable)`.
- `[source] prune = true` in a source's `mind.toml` makes `upgrade` (and
  `sync --upgrade`, `curate`, `auto-update run`) remove the installed items
  the new commit no longer offers, listed in the report and covered by the
  upgrade's confirmation. Under `--json` the pruned keys are in `removed`.
  `auto-update run` prints and logs each item it pruned, lists them in its
  `--json` `pruned`, and counts them in the summary `recall` shows.
  Older `mind` versions reject the key, so set `min-mind-version = "0.45"`.
- `mind upgrade <source>`: a value that matches no installed item but does
  match a melded source upgrades that source, as `--source` does.

### Changed

- `mind upgrade <name>` where `<name>` matches no installed item but names a
  melded source now upgrades that source instead of reporting everything up to
  date. A name that matches an installed item keeps its meaning, with a note
  when it also names a source.
- A `ref` pin of 4 to 39 hex digits is read as an abbreviated commit sha. A
  branch or tag with such a name is pinned with `--pin branch=<name>` or
  `--pin tag=<name>`.

### Fixed

- A `ref` or `follow-branch` pin name is fetched only as a branch
  (`refs/heads/<name>`) or a tag (`refs/tags/<name>`). Git's own name lookup
  let a pin such as `pull/1/head`, including one a curator declares, reach a
  GitHub pull request head. Any other `refs/...` value is refused.
- A `ref` pin holding an abbreviated commit sha resolves to that commit, not to
  a branch or tag on the remote named like it.
- A `ref`, `follow-branch`, or tag pin value holding `:` or `*` is refused
  before any clone or fetch instead of being passed to `git fetch` as a
  refspec, where `:` could write a ref into the source's clone and `*` fetched
  every matching tag.
- A `mind` command run from inside a hook no longer waits forever on the lock
  held by the `mind` that runs the hook. Every hook runs with `MIND_IN_HOOK=1`,
  and a `mind` started with it fails with `nested-in-hook` when the lock is
  held, which fails the hook.

## [0.44.0] - 2026-11-02

### Added

- `devin` lobe preset for Devin Desktop (formerly Windsurf): a project lobe at
  `<dir>/.devin`. `config lobes detect` offers it when `~/.config/devin`,
  `~/.devin`, or `~/.codeium/windsurf` exists.
- `devin-cli` lobe preset for the Devin CLI's global skills dir,
  `~/.config/devin`.
- `introspect` notes each `.windsurf` lobe, with the commands to move it to
  `.devin`. The note is not counted as an issue; `--json` lists it under `notes`.
- `[source] history = "full"` in `mind.toml` makes `meld` and `sync` deepen a
  source's clone to its complete history, for hooks and tools that read it.
- `meld --full-history` does the same for any source, from the consumer side,
  and every later `sync` keeps it. On an already-melded source it deepens the
  existing clone.

### Changed

- `link-project` defaults to the `devin` preset (`<dir>/.devin`) instead of
  `windsurf`. `--preset windsurf` still adds the legacy `<dir>/.windsurf`
  lobe, which Devin still reads, and existing windsurf lobes keep working.
- `config lobes detect` no longer offers the `windsurf` preset; the same
  machines are offered `devin`.

- A source pinned to a commit (`pin-ref`, `--pin <sha>`) clones at depth 1 and
  fetches only that commit, instead of cloning the whole history. A remote that
  refuses a fetch by sha still gets the full fetch.
- `sync` of a commit-pinned source no longer fetches when the clone already
  holds the commit.
- A clone with complete history is fetched without `--depth`, so `sync` no
  longer cuts it back to one commit.

### Fixed

- Updated `pulldown-cmark` to 0.13.6 for RUSTSEC-2026-0433.

## [0.43.0] - 2026-11-02

### Changed

- `meld`, `learn`, `upgrade`, and `unmeld` show one plan on a terminal: the
  items, then every hook the run would offer (with where it runs and, for an
  item hook, the clone path to inspect), and ask once before anything runs.
  `[Y/s/r/n]` runs every hook, skips them all, prompts each one, or cancels;
  `[Y/n/r]` when only hooks need an answer. No source hook runs before the
  answer, so declining `meld` or `upgrade` runs none.
- Every yes/no and lettered prompt asks again on an unrecognized reply, and
  EOF takes the prompt's default instead of declining.
- Every `unmeld` confirms before removing anything, including a single-item
  source and `--keep-items`, and the answer defaults to no (`[y/N]`, or
  `[y/s/r/N]` when uninstall hooks are listed), so Enter and EOF remove
  nothing. `--yes` skips it; without a terminal `unmeld` now requires `--yes`.
- Without a terminal, an `upgrade` with items to apply, a `learn` that pulls
  in dependencies, and `learn <source> --profile` refuse with
  `ConfirmationRequired` unless `--yes` is given, instead of reading a reply
  from the pipe.

### Fixed

- The `probe` TUI no longer hangs when a `learn`, `upgrade`, `forget`, or
  profile install reaches a hook prompt: it suspends and runs the action on the
  normal terminal instead.

## [0.42.0] - 2026-10-31

### Added

- A progress spinner on stderr names the slow step in flight: a clone or
  fetch, a `sync`/`upgrade` source refresh (counted when sources are fetched
  in parallel), an item install, the catalog scan, a wait on another `mind`
  command's lock, and `evolve`'s release lookup and download. It shows only
  when stderr is a terminal and clears when the step ends, including on
  Ctrl-C or SIGTERM; `--no-progress` or `MIND_PROGRESS=never` turns it off.
  While it is on, git runs with prompts off and retries a credential,
  passphrase, or host-key prompt interactively.

### Changed

- `evolve` shows the progress spinner during its download instead of the
  byte-count download bar.

### Fixed

- A parallel `sync`/`upgrade` fetch and the `probe` TUI's git calls ignored
  `core.sshCommand` and `GIT_SSH`: the prompt-free ssh command was built from
  `GIT_SSH_COMMAND` or plain `ssh`, which overrides both. It now starts from
  the command git itself would run. An ssh program with no prompt-off flag
  (a wrapper script, TortoisePlink) runs detached from the terminal under the
  TUI, so a passphrase or host-key prompt fails fast instead of hanging it.

## [0.41.0] - 2026-10-29

### Added

- Intel macOS release binaries (`x86_64-apple-darwin`). The install script,
  `mind evolve`, and the Homebrew formula now cover Intel Macs.

## [0.40.0] - 2026-10-29

### Changed

- A plain interactive `meld` of a source that declares a `default` profile no
  longer asks which profiles to enable; it goes straight to the install preview.
  A source that declares profiles but no `default` now asks instead, and an
  empty answer keeps the offer to install every item.

## [0.39.1] - 2026-10-29

### Fixed

- The `probe` TUI was slow to start, and froze on each collapse or expand,
  when items had long or shared dependency chains: it built every item's
  dependency subtree to full depth, listing an installed item's dependencies
  twice, which grows exponentially and could exhaust memory. It now builds a
  subtree only when its row is expanded.

## [0.39.0] - 2026-10-29

### Added

- `upgrade` and `sync --upgrade` install items new to a source that was
  installed whole, in the same batch and behind the same prompt as the other
  upgrades. Existing whole installs are recorded at the next `sync` or
  `upgrade`.
- `--skip-new` leaves new items for the next upgrade, and `--ignore-new`
  records them as seen so they are not offered again; both also cover items a
  profile adds. The ignore note names the `mind learn` command that installs
  one.
- `upgrade --json` reports `new_items` and `ignored_new_items`.

### Changed

- A source with every item forgotten is no longer treated as installed whole.

### Fixed

- The `probe` TUI no longer stalls on large or linked catalogs: each source's
  scan is cached between refreshes, the refresh runs off the input thread, and
  sources off screen are re-read every 10s instead of every tick.
- The `probe` TUI stopped refreshing after a declined forced retry.

## [0.38.0] - 2026-10-28

### Added

- Hook results: every hook mind considers is reported with its outcome (`ok`,
  `failed`, `skipped`, `declined`, `aborted`), exit code or signal, and run
  time. Under `--json` they are the document's `hooks` array, and a failed run
  carries them on the error envelope. The closing frame line shows the exit
  status (`====== (end hook: setup, exit 0, 2.1s) ======`).
- `~/.mind/hooks/history.jsonl` keeps the newest 100 hook results
  (`hook-history` in `config.toml` sets the count; `0` turns it off).
  `mind hooks history [target] [--failed] [--limit N]` shows them, and
  `hooks list` shows each hook's last result.
- `--hook-log[=DIR]` (or `hook-log` in `config.toml`) saves each hook's output
  to a log file named for the source and the hook or item, while still
  showing it, readable only by you. Logs under `~/.mind/hooks/logs` are
  deleted when their result leaves the history, or after 30 days with the
  history off. `--no-hook-log` turns it off for one run.
- `--hook-log-keep failed` (or `hook-log-keep = "failed"`) keeps only the logs
  of hooks that did not succeed.
- `mind hooks history` filters by `--outcome`, `--event`, and `--since`, and
  `--show` prints each result's saved output.
- A Ctrl-C during a hook is recorded as `interrupted`; `mind` waits for the
  hook to exit, then stops with exit 130. A second Ctrl-C ends `mind` at once.
- `hooks list` shows the last result of a hook replaced by `--install-hook`,
  naming the command that ran in its place.
- The `probe` TUI's details dialog shows the last hook result, and a hook
  failure in the TUI points at `mind hooks history`.

### Changed

- The closing hook frame line now includes the exit status, so a script
  matching `====== (end hook: <name>) ======` exactly must match the prefix
  instead.
- A run that stops on a failed hook exits 3 instead of 1.

### Fixed

- A nested or marketplace source whose install hook failed was skipped as a
  clone failure and the meld succeeded; the failure now stops the meld. A
  curator profile member's failed hook during `curate` likewise stops the run
  instead of being skipped as an invalid selection.
- `meld --json` aborted at an install-hook prompt reported `"outcome":
  "melded"`; it now reports `"aborted"`.
- `unmeld --json` aborted at an uninstall-hook prompt wrote no document; it now
  answers with `"outcome": "aborted"`.
- `hooks run` ran a source's declared install and update hooks even when the
  source was melded with `--install-hook`; it now runs the override in their
  place, as `upgrade` does.

## [0.37.0] - 2026-10-28

### Changed

- The hook consent flags are now one flag, `--accept-hooks`, on every verb that
  runs hooks (`meld`, `learn`, `forget`, `unmeld`, `upgrade`, `sync --upgrade`,
  `curate`, `hooks run`). Bare, it runs every hook without the prompt;
  `--accept-hooks=install,update,uninstall,build` takes any subset. Unlike the
  old flags, install and update hooks are accepted separately. The
  `--dangerously-skip-install-hook-check`, `--dangerously-skip-hook-check`, and
  `--dangerously-skip-build-hook-check` flags still work, hidden from `--help`,
  and accept what they did before.

### Added

- `forget --help` shows source-qualified examples: one item, every item, and
  every skill from a source (`'local/projects/agents#*'`), including a local
  one.

## [0.36.1] - 2026-10-28

### Changed

- `sync` and `upgrade` fetch sources in parallel, up to 8 at once, and report
  them in registry order as before. While fetching in parallel, git does not
  prompt; a source that failed where git would have prompted (credentials, an
  ssh passphrase or host key) is retried on its own with prompts allowed.

### Added

- `MIND_MAX_PARALLEL_FETCHES` sets how many sources `sync` and `upgrade` fetch
  at once (default 8). `1` fetches one at a time, prompts allowed throughout.

## [0.36.0] - 2026-10-27

### Added

- Version pins accept any cargo version requirement, not only caret and exact
  forms: comparators and comparator lists (`--pin 'version=<2.0'`,
  `'version=>=1.2, <1.5'`), tilde (`~1.2`), wildcards (`1.*`), and a partial
  exact (`=1.2`). `'version=*'` tracks every stable release, taking a new
  major like any other upgrade. The same ranges work in `[source].pin-version` and a policy
  `auto_meld` entry. A release above the range is offered as a breaking move
  like one past a caret.

## [0.35.1] - 2026-10-27

### Changed

- `recall --profiles` and bare `learn <source> --profile` print one block per
  profile with the members wrapped to the terminal width (`COLUMNS` overrides)
  and the counts aligned, instead of one long row per profile.

## [0.35.0] - 2026-10-27

### Added

- `recall --profiles [source]` lists each source's install profiles with their
  members, which are enabled, how many of their items are installed, and the
  `mind learn <source> --profile <name>` command that enables each one.
  `learn <source> --profile` with no name prints the same listing.
- A profile install prints `resolving profile(s) <names> of <source> ...`
  before it resolves.

### Changed

- The profile header at `meld` and `learn` names `mind recall --profiles` and
  `mind learn <source> --profile <name>` for the profiles that are not enabled.

### Fixed

- `learn <source> --profile` and a profile meld no longer rescan the catalog
  once per profile member. Enabling a profile of a large source took time
  quadratic in its size (about 40s for 480 items) and now takes about a second.

## [0.34.0] - 2026-10-27

### Added

- `meld --overwrite` and `learn --overwrite` replace every link target mind did
  not create without a prompt per conflict. Unlike `meld --force`, a re-meld
  does not re-run install hooks that already ran. The overwrite prompt now
  reads `[y/N/a]`, where `a` overwrites the rest of the run's conflicts.
- probe: the source dialog offers "Install enabled profiles", installing the
  missing members of the source's enabled profiles.
- probe: an install that stops on a link target mind did not create offers to
  retry with `--force`, and an install's confirm takes `f` to run it with
  `--force` up front.
- A source's default-branch `pin-version` is recorded at each `sync` as its
  recommended range. When it includes a breaking release, `upgrade` and
  `recall` say so next to that release (`acme/skills recommends ^2`), and
  `--json` reports it as `recommended`. Taking the release still needs consent.
- Auto-update. `mind auto-update run` syncs and upgrades version-pinned
  sources without prompting, and `mind config auto-update on` runs it from a
  Claude Code `SessionStart` hook at most once a day. A source updates at the
  level the consumer allowed (`meld --auto-update`), capped by the managed
  policy's `[sources].auto-update`; a maintainer's `[source].auto-update` sets
  what a bare `--auto-update` allows and what a first meld asks for. `breaking`
  moves to a new major once the maintainer
  recommends it with `pin-version`. A move that would run a hook is held for
  `mind upgrade`, and the next `recall` or `upgrade` summarizes each run.

### Changed

- An exact `[source].pin-version` (`"=1.2.3"`) reads as its caret (`^1.2.3`),
  both as the range a plain meld pins and as the recommendation, and `review`
  notes it. Consumers still hold a release with `--pin version==1.2.3`, and a
  curator's `[[discover.sources]]` entry may still pin one.

### Fixed

- probe: the confirm modal owns the keyboard. Enter no longer opens a dialog
  over it, and tree actions no longer act behind it.

## [0.33.0] - 2026-10-26

### Added

- `meld --pin version=<range>` follows a source's semver release tags within a
  caret range (`^1.2`, `0.3`) or holds an exact version (`=1.2.3`). `sync` and
  `upgrade` move the source to the highest release in range. A release outside
  it is listed by `upgrade` and taken only on a `[y/N]` prompt or with
  `upgrade --allow-breaking`, which moves the range to the new major. A
  re-pointed release tag is not followed. A source names its
  tags with `[source].release-tags` (default `v{version}` or a bare
  `{version}`) and can exclude versions with `[source].yanked`. See
  `docs/src/pinning.md`.
- `[source].pin-version = "<range>"` declares the range a plain meld pins.
- Version resolution skips a release whose `min-mind-version` the binary does
  not meet. `upgrade` shows the release delta (`version 1.1.0 -> 1.2.0`),
  warns when a compatible release drops an installed item, changes its kind,
  or removes a `{{ns:}}` referent, and shows an annotated tag's message in the
  breaking-release prompt.
- `forget --dropped` removes installed items their source no longer offers, or
  whose source is no longer melded.
- `[sources].allow-version-ranges` lets a `pinned = true` policy accept a
  version range. An exact version (`version==1.2.3`) is always pinned.
  `[[sources.auto_meld]]` entries take `version = "<range>"`.
- A curator's `[[discover.sources]]` entry takes `pin-version`.
- `dump --ranges` writes a version-pinned source's range as `pin-version`
  instead of freezing it to its commit.
- `review` checks `release-tags`: `no-release-tags`, `non-semver-release-tag`,
  `apparent-break` since the highest stable release, and
  `release-tags-unchecked`.
- `init-source` declares `release-tags = "v{version}"` when the repo already
  has matching tags.
- `recall` suggests `meld --pin version=^<v>` for a source pinned to a release
  tag.
- `recall` shows a version-pinned source's release and range, and marks a
  breaking release available (with the command that takes it) or a resolved
  release that was since yanked. A source on a yanked release stays there
  until a newer release in its range appears.
- `--json` output gives each version-pinned source a `version` object
  (`recall --sources`, and a `sources` array on `sync` and `upgrade`).
  `upgrade --json` lists breaking releases in a `breaking` array.
- A plain meld that pins a release range says so on stderr.
- docs: "Publish versioned releases" for source maintainers.

### Changed

- A plain `meld` of a remote source that declares `release-tags` pins the
  caret of its highest stable release (`^1.4.2`) instead of following the
  default branch. A local path meld still stays linked to its working tree.
- The `UnpinnedSourceForbidden` message now reads "must be pinned to a tag,
  ref, or exact version".

### Fixed

- `meld --json` of a source that needs a newer `mind` no longer asks
  `continue melding ... anyway?` on a terminal. It fails as it does with no
  terminal; pass `--yes` to meld it anyway.

## [0.32.1] - 2026-10-22

### Changed

- Update dependencies to their latest compatible versions. For the HTTP client
  `evolve` uses: `ureq` 3.5.0 (TLS dependency security updates, a fix for
  protocol-relative redirects in `ureq-proto` 0.6.5, TLS handshake bounded by
  the connect timeout), `rustls-platform-verifier` 0.7.1, and `aws-lc-rs`
  1.18.2. Also `clap` 4.6.7, `cached` 4.0.3, `serde_json` 1.0.154,
  `thiserror` 2.0.21, and `pulldown-cmark` 0.13.5.

## [0.32.0] - 2026-10-21

### Added

- `mind upgrade --source <filter>` fetches and upgrades only the matching
  sources, leaving every other source unfetched. It takes the same filter as
  `sync [source]` and combines with an `[item]` argument.

### Security

- `rustls-webpki` updated to 0.103.16 and `webpki-roots` /
  `webpki-root-certs` to 1.0.10, clearing RUSTSEC-2026-0381,
  RUSTSEC-2026-0382, and RUSTSEC-2026-0383. All are transitive, backing the
  HTTP client `evolve` uses.

## [0.31.0] - 2026-10-20

### Added

- `mind init-source` sets `[source].min-mind-version` to the running version
  in the `mind.toml` it creates.

### Changed

- A source whose `min-mind-version` is newer than the running `mind` no longer
  fails every verb. `meld` warns that it may not work as expected and asks
  whether to continue (`--yes` continues; with no terminal and no `--yes` it is
  refused). Other verbs warn and carry on. Both point at `mind evolve`.
- A `mind.toml` that fails to parse and declares a newer `min-mind-version`
  now reports the version gap and `mind evolve` along with the parse error.
- `mind evolve` refuses to replace a Homebrew-managed binary (one resolved
  under a `Cellar` directory) and points at `brew upgrade mind`. `evolve
  --check` still reports, with the same pointer when an update is available.
- Update `dirs` to 7, `cached` to 4, `self_update` to 1.3, and `toml` to
  1.1.8.

### Removed

- The unused `sha2` dependency.

## [0.30.1] - 2026-10-17

### Added

- Hooks run with `MIND_PROFILES` (the source's enabled profiles) and
  `MIND_ITEM_PROFILES` (the profiles an item is installed for), so a hook can
  branch on the consumer's profile selection.

### Changed

- On an interactive `meld`, the install-profile picker is now asked before the
  source's install hooks run, so those hooks see the answer.

## [0.30.0] - 2026-10-17

### Added

- Install profiles: a source's `mind.toml` may declare `[profiles]`, named
  item sets a consumer selects like cargo features (spec/profiles.md,
  PROF-1..30). `meld --profile <name>`, `--no-default-profile`, and
  `--all-profiles` choose them at meld; without them the `default` profile is
  offered. `learn <source> --profile <name>` enables one on a melded source and
  `forget <source> --profile <name>` disables it and forgets the items only it
  wanted, keeping anything another item depends on. The enabled set is recorded
  on the source, `upgrade` installs items a profile gains and reports the ones
  it drops, curator entries take `profiles` and `default-profile`, `dump`
  round-trips the enabled set, and `review` reports undefined members, cycles,
  and empty profiles.
- The probe TUI's meld input takes the meld flags (`--pin branch=dev`,
  `--profile full`, ...) and runs the full meld flow, install offer included.
  The source dialog lists declared and enabled profiles with Enable and Disable
  actions that preview what installs or is forgotten (TUI-77, TUI-78).
- A seventh item kind, `resource`: each file or directory directly under
  `resources/` installs to `~/.mind/store/resource/<name>`, named by its full
  file name, and is never linked into an agent home. An item reaches it with
  `{{resources:name}}` (or `{{path:resource:name}}`). Under convention
  discovery a resource is offered only when an item in the same source
  references it; an authoritative `mind.toml` offers every resource it
  declares through `[[items]]` or `[discover].resources`. Nothing is read from
  a resource's content, and it cannot declare `link`, `bin`, or `build`
  (spec/resources.md, RES-1..14).
- `review` reports an `unreferenced-resource` advisory for each entry under
  `resources/` that no item references, and maps a hardcoded
  `~/.mind/store/resource/...` path to `{{resources:name}}` (RES-13, RES-14).
- `--kind resource` on `probe` and `recall`.
- The user guide is reorganized around tasks, with new pages for core
  concepts, recipes, team setup, scripting, and an FAQ, and the command
  reference rebuilt from the `--help` output.

### Changed

- Path tokens are dependencies. `{{tools:name}}`, `{{resources:name}}`, and
  `{{path:kind:name}}` now pull their referent into a partial `learn`, as
  `{{ns:}}` does, so a skill's tools and resources install with it instead of
  its expanded paths naming an empty store location (DEP-8). Learning an item
  that references a tool now shows the dependency tree and prompts; scripts
  need `--yes`, and `learn --json` without `--yes` refuses with
  `confirmation-required`. `forget` of a tool or resource that an installed
  item references now warns about that dependent and prompts (DEP-60), so a
  non-interactive `forget` of one needs `--force` or `--yes`.
- `resource` is now a reserved namespace prefix. A new meld with
  `[source].prefix = "resource"` or `meld -N resource` is refused with
  `ReservedPrefix`. A source already melded under it keeps working with a
  warning when the prefix came from `-N`, and fails its next scan when it came
  from the repo's `[source].prefix`; either way the remedy is `mind unmeld` and
  a re-meld under another prefix (RES-7, DSC-112).

### Security

- `rustls` updated to 0.23.46, clearing RUSTSEC-2026-0346, RUSTSEC-2026-0347,
  RUSTSEC-2026-0348, and RUSTSEC-2026-0349. `quinn-proto` updated to 0.11.19,
  clearing RUSTSEC-2026-0338, RUSTSEC-2026-0340, and RUSTSEC-2026-0343. Both
  are transitive: `rustls` backs the HTTP client `evolve` uses, and
  `quinn-proto` is in the lockfile but not compiled into `mind`.

## [0.29.0] - 2026-10-02

### Added

- A sixth item kind, `workflow`: a flat `workflows/<name>.js` discovered,
  installed, and linked like any other item, with its description read from the
  file's `export const meta` object (spec/workflows.md). A Claude plugin's
  `workflows/` directory maps to it the way its `commands/` does, on a directly
  melded plugin and on each in-repo entry of a marketplace catalog (WF-40..42).
- The harness keys a workflow by its `meta.name`, not its file name, so
  `meta.name: '{{ns:<name>}}'` expands at install to the name `mind` installed
  under. `review`, `learn`, and `recall <item>` report a `meta.name` that
  diverges from it, two workflows claiming one name, and a file the harness
  would skip (no readable `meta`, a missing or empty `name`/`description`, or a
  file over the harness's 524288-byte cap). All three are reports: none blocks
  an install, since `mind`'s `meta` reader is looser than the harness's and the
  size cap is the harness's (WF-24, WF-29, WF-30..32).
- A workflow past `mind`'s own metadata read cap reads as no readable `meta`,
  joining the unloadable case above instead of failing the whole source's scan.
  A workflow's metadata is its entire `.js` body, so one oversized file would
  otherwise take every other item of that source with it, for every verb that
  scans a catalog (WF-55).
- `upgrade` reports the workflows it applied even when a later item in the same
  batch fails, as `learn` already did. An applied item is live on disk and
  recorded, so the next `upgrade` finds it current and never looks at it again,
  and a divergence the upgrade introduced would otherwise be reported by no run
  (WF-24, WF-29, WF-30).
- `probe` appends `- <whenToUse>` to a workflow's description on every display
  surface, `--json` included, so a JSON consumer sees a description shaped
  differently for this kind; `recall` reads the manifest and shows the
  description alone (WF-51).
- `--max-metadata-size <SIZE>`, a global flag setting the ceiling on every
  metadata file read from a source (a `mind.toml`, an item's frontmatter, a
  plugin or marketplace manifest, a workflow's `meta`). It outranks
  `MIND_MAX_METADATA_SIZE`, which outranks the new `max-metadata-size` config
  key; absent all three the cap is the 8 MiB it has always been. Takes a byte
  count, a binary or decimal suffixed size, or `unlimited`. `config show`
  reports the cap in force (DSC-103..107, CLI-240, CLI-241).
- `{{ns:}}` tokens (and `{{path:}}`, `{{tools:}}`, `{{self}}`) now expand
  inside a workflow's `.js` body too, gated on the `workflow` kind rather than
  a markdown extension, since a workflow item IS one `.js` file whose content
  is agent prompts. An unresolvable token is a hard install failure, the same
  as in a markdown item (WF-25).
- `review --fix` never rewrites a `.js`: its rewrite gate stays on the
  markdown-extension test, so a workflow's `{{ns:}}` tokens are left
  unrewritten even though they now expand at install (NS-54).
- `review` reports a `workflow-content` advisory for EVERY workflow item,
  unconditionally, since `mind` neither reads nor validates a workflow's
  body; a source shipping workflows can no longer review with zero
  advisories, so a CI gate keyed on `review`'s advisory count needs updating
  (WF-53).
- Two new item-link error kinds in the `--json` error envelope:
  `link-kind-not-supported` (a linked path names a workflow's `.js`, which the
  blob/tree link form does not install) and `link-not-linkable-file` (a linked
  path is a `.js` file not under `workflows/`, so neither a workflow nor a
  supported link target) (LNK-20).

### Changed

- `workflow` is now a reserved namespace prefix. A source whose
  `[source].prefix` is `workflow`, or a `meld -N workflow` that worked in
  0.28.1, is now refused with `ReservedPrefix` (WF-52). The check runs on
  every `mind.toml` load, not only at meld time, and aborts the scan; a
  source already melded under `prefix = "workflow"` before this release
  therefore fails that check on its next scan too, breaking `recall`,
  `probe`, `learn`, `upgrade`, and `introspect` for it after upgrading `mind`.
  The remedy is `mind unmeld <source>`.

### Security

- `rustls` updated to 0.23.45, clearing RUSTSEC-2026-0285 (TLS 1.3 handshake
  messages accepted across encryption level boundaries). Transitive, via
  `ureq` and `rustls-platform-verifier`; a lockfile-only fix, same as the
  `lru` bump below (9fae4b0).
- An unmanaged lobe file whose name strips to `.`, `..`, or empty (e.g. a
  workflow literally named `...js`) is now skipped, with a warning, instead of
  being surfaced as a resolvable item: unresolved, it let `absorb`/`forget`
  build a destination, store, staging, or backup path that pointed at the
  PARENT directory holding every other item of that kind (UNM-9).
- A symlinked `SKILL.md` on the item-link path, and a symlinked `TOOL.md` in the
  convention and `[discover].tools` scans, are no longer followed: the skill
  link is refused and the tool is not offered, closing a file-existence and
  description read through the link (DSC-115).

### Fixed

- A `config.toml` that does not parse no longer fails every verb. The default
  metadata cap is used unless the file names `max-metadata-size`, in which case
  the parse error is still reported (DSC-104).
- `[discover].workflows` globs match only regular, non-symlink `.js` files, so a
  directory or a non-`.js` match is no longer catalogued as a workflow
  (DSC-114).
- The reserved-prefix warning (DSC-112) fires only for a reserved prefix, not
  for any other invalid alias.
- A workflow's empty or whitespace-only `description` or `whenToUse` reads as
  absent, and a `meta` string value joined by an expression (`'a' + 'b'`) reads
  as no value instead of its first literal (WF-63).

## [0.28.1] - 2026-09-08

### Fixed

- The forged-namespace warning (an unprefixed source whose bare item name
  contains `:`) no longer comes from the catalog scan, which ran on every
  read-only surface and re-ran on the `probe` TUI's ~1s poll tick, repeating the
  line into the alternate screen. `meld` and `learn` emit it at the point the
  user decides to trust the source, `review` reports it as a `forged-namespace`
  advisory, and `recall`/`probe`/`introspect` stay quiet (DSC-101).
- The scan's other degraded-state warnings (a linked source whose directory is
  gone, an item manifest that will not parse, an unsafe item name, a registry
  entry dropped by revalidation) are muted while the TUI owns the terminal and
  restored when it gives it back. Each reports a persistent condition, so on the
  poll tick it was redrawn into the alternate screen every second. Outside the
  TUI every one of them still prints (DSC-102).

## [0.28.0] - 2026-09-04

### Added

- Item links reach single files: a `blob` URL to any `.md` file other than a
  `SKILL.md` registers as a single-item source offering that one agent, rule, or
  command, so `learn`, `meld`, and a curator's `[discover].sources` can install
  an individual file item the way they already install a skill (LNK-20..23).
- `meld --kind` / `learn --kind` and a `[discover].sources` entry's `kind =`
  declare a linked file's item kind (CLI-239, DSC-100). Without one the kind
  comes from the containing directory (`agents/`, `rules/`, `commands/`), then
  from the file's own frontmatter `kind:`. An explicit kind is recorded on the
  instance (`item_kind` in `sources.json`, STO-81) and reused by later scans;
  the CLI flag accepts only `agent`, `rule`, or `command`.
- `dump` emits a file link as a `blob` URL, carrying `kind` when the instance
  recorded an explicit one (LNK-23).
- `mind curate` (alias `reconcile`): one pass over every melded curator that
  reports what they declare now and offers to apply it (curate.md CUR-1..21).
  It registers and installs entries added upstream, installs declared items a
  `sync` left uninstalled, re-pins a source whose curator directive changed,
  upgrades out-of-date curated sources, and reports entries a curator dropped.
  `--check` reports only, `--yes` applies without asking, `--prune` also
  applies the destructive `unlist` changes, `--no-sync` plans against the
  clones on disk. The confirmation prompt counts what the run would apply,
  `--prune` included, and names how many of those changes are destructive
  `unlist`s. `curate` only ever mutates a source it (or a curator) actually
  registered; `--adopt <identity>` brings a source melded before `curate`
  existed under a curator's ownership, one identity at a time and never
  implied by `--yes`. Adoption resolves ownership explicitly (CUR-20): it
  needs exactly one claiming curator, and the claim must resolve to the
  upstream the source is registered from, so an ambiguous or mismatched claim
  is refused rather than settled by registry order. A pin a curator declares
  may name only a branch, a tag, or a commit (CUR-21): `refs/pull/<n>/head`
  and other non-branch/tag namespaces are refused, since `curate` re-applies a
  curator's directive on every run. A per-source failure (an unreadable
  curator, an entry whose source will not parse, a bad pin directive, a failed
  scan) is reported and skipped rather than aborting the run, and never
  causes an `unlist`; the pre-plan fetch is scoped to curators and the sources
  they own rather than the whole registry.
- Sources registered from a curator's list record `curated_by` in
  `sources.json` (STO-82), the provenance `curate` reads to tell an unlisted
  source from a directly melded one, and to keep a curator from mutating a
  source it does not own (including one it lists in its own `mind.toml`).

## [0.27.1] - 2026-09-02

### Changed

- `evolve` reports a request GitHub refuses as its own error rather than as a
  download failure, and names the token remedy (STO-80). A rate limit (HTTP 429,
  or a 403 reporting a spent quota or a `Retry-After`) or an authorization
  failure is now `self-update-refused`, naming the status, the API endpoint, and
  the wait when the response supplied one (in units, `retry in 40m11s`), instead
  of `download-failed` naming the release page. With no
  `GH_TOKEN`/`GITHUB_TOKEN` set it adds that the
  request went out unauthenticated, that GitHub's anonymous 60/hour budget is
  counted per source IP and so is shared across a NAT'd or proxied egress, and
  how to supply a token (`GH_TOKEN=$(gh auth token) mind evolve`). With a token
  already set it does not tell you to set one: a rate limit says to retry once it
  resets, a rejected credential says to check the token.

## [0.27.0] - 2026-08-31

### Added

- Update hooks: a `[[hooks]]` entry with `event = "update"` runs at `upgrade` in
  place of re-running the install hooks, for a source and for an item
  (HOOK-120..126). A source or item that declares none keeps the existing
  behavior, so an install hook still re-runs when its source or item advances,
  and is expected to be idempotent; `init-source` now says so in its scaffold and
  shows the update event as the escape for a step that cannot be. `hooks run` and
  `hooks list` accept `--event update`, with the same pending/recorded semantics
  as the install event, recorded per event so an install and an update hook
  sharing a command are tracked separately. The hook consent disclosure now
  names the lifecycle event it is asking about (HOOK-20), so approving an
  update or an uninstall hook is no longer indistinguishable from approving an
  install hook.
- The `command` item kind (CMD-1..9): a `commands/<name>.md` file in a source is
  discovered, stored at `store/command/<name>`, and linked into each admitting
  lobe at `commands/<name>.md`, so a harness slash command installs and upgrades
  like any other item. A namespace gives `commands/<prefix>:<name>.md`, which is
  the spelling a harness's own command namespacing produces. `--kind command`,
  `command:<name>` refs, `kind = "command"` in `[[items]]`, and
  `[discover].commands` globs all work; the convention scan is flat. A grouped
  command name needs no nested directory: Claude Code reads
  `commands/frontend/component.md` as `/frontend:component`, and a flat
  `commands/frontend:component.md` (or a `mind` namespace) produces the same
  name. Note that Claude Code has merged custom commands into skills, so a
  `commands/` file and a same-named skill both produce `/<name>`; commands keep
  working, and a skill is the better shape for something new. The harness
  presets (gemini, codex, universal, windsurf) admit skills only and are
  unaffected. A hand-written command in a lobe now shows up as an unmanaged item
  in `recall`, and can be `absorb`ed. A lobe with no `kinds` filter receives all
  kinds, commands included, so a hand-added or `link-project` lobe starts
  receiving `commands/<name>.md` symlinks (CMD-7).
- A Claude plugin's `commands/<name>.md` maps to the `command` kind (MKT-18), on
  both plugin paths: a directly melded `.claude-plugin/plugin.json` and each
  in-repo entry of a `.claude-plugin/marketplace.json`. They are namespaced by
  the plugin name like the plugin's other items, and are no longer counted in
  the "not installed (no mind equivalent)" note, which now covers `hooks/`,
  `.mcp.json`, LSP, monitors, themes, and output styles.
- An item declares its own hooks, next to the item (HOOK-130..134). The scalar
  `install:` / `update:` / `uninstall:` frontmatter keys are read from any kind's
  meta file (`SKILL.md`, `TOOL.md`, an agent's or rule's `.md`), not only a
  tool's `TOOL.md`, and a skill or tool directory may carry a scoped `mind.toml`
  declaring the full `[[hooks]]` array. A root `[[items]]` entry that declares
  hooks still wins; the three sites never merge. `mind review` and `hooks list`
  report an item's hooks from its resolved list, so array-declared and
  item-declared hooks are disclosed alongside the scalar ones. The scalar
  `install:`/`update:`/`uninstall:` frontmatter keys were previously ignored on
  non-tool kinds, so an author who used `install:` there as plain documentation
  should rename the key; a consumer can check a source with `mind review`
  before melding.

### Changed

- A malformed `mind.toml` in a skill or tool directory now drops just that item
  with a warning naming the file, instead of failing the catalog scan for
  every melded source.
- A `[[items]]`-declared tool's `TOOL.md` `install:`/`uninstall:` scalars now
  execute as hooks where they previously populated display-only fields, so the
  next `upgrade` of such a source offers a consent-prompted command that has
  never run on that host.
- A hand-written `~/.claude/commands/*.md` file now shows up as an unmanaged
  item, visible to `mind forget` and `mind absorb`.
- Only a `command` may declare a `link` into `commands/`. The other kind
  directories stay interchangeable (TOOL-4), but `commands/` is the one whose
  contents the harness invokes, so a source declaring `kind = "rule"` with
  `link = "commands/deploy.md"` is now rejected (DSC-97).
- A plugin's `commands/` entries the flat scan does not map (a subdirectory, a
  non-`.md` file) are counted in the skipped-components note instead of being
  dropped silently (MKT-4).
- `mind.toml` parse errors are sanitized before display, so a hostile manifest
  cannot emit terminal escapes through the error path (DSC-95).

## [0.26.1] - 2026-08-30

### Fixed

- `evolve` verifies TLS against the machine's certificate store again (STO-78).
  0.26.0 moved the download onto rustls, whose default root set is Mozilla's
  bundled list and ignores the machine entirely, so `evolve` failed with
  `invalid peer certificate: UnknownIssuer` on any network where an intercepting
  proxy re-signs HTTPS with a company CA. The company CA is installed on the
  machine, which is what curl read before 0.26.0 and what `evolve` reads now: the
  system keychain on macOS, the certificate stores on Windows, and the
  OpenSSL-convention bundle on Linux, where `SSL_CERT_FILE` / `SSL_CERT_DIR`
  also apply. A host with no usable trust store (a scratch container) now fails
  where the bundled roots would have worked; `SSL_CERT_FILE` is the escape.
- A certificate-verification failure carries its own hint naming the trust store
  and `SSL_CERT_FILE`, instead of the bare transport error or the proxy hint,
  whose fix is a different setting (STO-79).
- Documentation caught up with the 0.26.0 transport change, which several pages
  still described in terms of curl and wget. The corrected claims that matter:
  `evolve` does not read `CURL_CA_BUNDLE` or `~/.curlrc`, it no longer exposes a
  `GH_TOKEN`/`GITHUB_TOKEN` on any subprocess command line (so the advice to
  prefer curl over wget on shared hosts is obsolete, and the exposure it warned
  about is gone), and the binary-update trust model now names `gh attestation
  verify` as the only origin check.

## [0.26.0] - 2026-08-28

### Changed

- `evolve` downloads, verifies, extracts, and swaps the binary through the
  `self_update` crate instead of shelling out to curl or wget and `tar`. Neither
  downloader has to be on `PATH` any more; TLS is rustls, so a static musl build
  no longer depends on the system OpenSSL layout. The verification chain is
  unchanged in what it enforces: the `SHA256SUMS` digest for the release asset
  (STO-47) and `gh attestation verify` over the downloaded archive (STO-66),
  both before extraction, and the swap stays atomic behind the global exclusive
  lock (STO-45, STO-46). GitHub's per-asset digest is now verified as well.
  Behavior differences worth knowing: an unwritable install path is reported
  before the download rather than after it, the API token is read as `GH_TOKEN`
  then `GITHUB_TOKEN` (the `gh` CLI's order, previously the reverse), and a
  token that cannot be encoded as an HTTP header fails the request instead of
  degrading to an unauthenticated one. `MIND_HTTP_TIMEOUT_SECS` still sets the
  request timeout. `resources/install.sh` is unchanged and still uses curl or
  wget, since it runs before `mind` exists.

## [0.25.0] - 2026-08-28

### Added

- `[source].ignore` and `[[items]].ignore` in `mind.toml`: glob patterns,
  relative to each item's own path, excluded from both the store copy and the
  content hash. An item's own list replaces the source's for that item. Version
  control directories (`.git`, `.hg`, `.svn`, `.bzr`) are excluded with or
  without a declaration; build output is not implied and must be listed. This
  makes an item whose path holds more than the item workable, such as a
  top-level `SKILL.md` declared with `path = "."`, which previously copied the
  repo's `.git/` into the store and reported the item as drifted after every
  commit in the source clone. An item installed before this that has a VCS
  directory in its tree reports as out of date once, and `upgrade` reinstalls it
  without that directory (IGN-1..21). Three new `--json` error `kind` codes
  join the CLI-181 envelope: `bad-ignore-pattern`, `ignores-own-anchor`, and
  `expands-ignored-file`.
- `meld <repo> --learn <NAME|GLOB>` installs only the items matching the pattern
  instead of offering the source's whole set. The flag is repeatable; a pattern
  matches an item's bare name as well as its effective (prefixed) name, and is
  scoped to the source being melded: a super-source's nested `install = true`
  sources still register, but none of their items install under `--learn`.
  Each match installs through the ordinary `learn` path, so its dependency
  closure comes with it. A pattern matching nothing in the source is an error
  naming that source, an unusable pattern is rejected before the clone, and the
  flag conflicts with `--register-only`. A re-meld honors it too (CLI-236).
- `recall <item>`, `recall <item> --json`, and `introspect` report a `requires:`
  entry that was dropped at install (LNK-19).

### Changed

- SOURCE BUILDS ONLY: the minimum supported Rust version is now 1.98 (it was
  1.88), so `cargo install --locked mind-cli` needs a toolchain at least that
  new. The install script and the Homebrew tap ship prebuilt binaries and are
  unaffected. `mind` ships as a binary, so this floor tracks recent stable and
  may rise again in any release; it is a build requirement, not a compatibility
  promise.
- Internal: the `probe` TUI's staleness memo is now backed by the `cached`
  crate, a new dependency. No change to what the TUI reports.
- Dependencies refreshed to their latest semver-compatible releases.
- Lifecycle hooks (install, uninstall, build) stream their output: stdout and
  stderr are inherited, so a build or package install is visible as it runs
  instead of appearing all at once when the command exits. The run is framed by
  `====== (hook: <name>) ======` and `====== (end hook: <name>) ======`. Two
  visible differences: the streams interleave rather than appearing under
  separate `hook-stdout`/`hook-stderr` blocks, and a hook's stderr now goes to
  mind's stderr instead of being replayed onto stdout, so redirecting one stream
  no longer moves the other's output with it. Under `--json` a hook's output
  stays off the result document, as before. A failing hook's error points at the
  frame without claiming output exists ("its output, if any, is in the frame
  above"): with the streams inherited mind never sees them, so it cannot tell a
  silent hook from a talkative one (HOOK-30, HOOK-32). In the `probe` TUI, a
  hook's stderr is captured alongside its stdout, so hook output cannot smear
  the browser's alternate screen.
- An item link's unsatisfiable intra-source references are reconciled instead of
  failing with a generic missing-reference error. A link instance offers exactly
  one skill, so a reference to a sibling can never resolve: a `requires:` entry
  is now dropped (with a warning and a durable record) and the skill installs,
  rather than being a hard `bad-reference`. A token stays a hard error, now
  `link-ref-unsatisfiable`, and this covers `{{tools:}}` and `{{path:}}` as well
  as `{{ns:}}`, including tokens in `expand:`-listed files. Both paths print a
  remedy that works as pasted: `mind unmeld <identity> --yes && mind meld <url>
  --learn 'skill:<skill>' --yes`, or, when a plain meld of the repo would not
  discover the skill on its own, the same command with `--add-root <dir>` added
  before `--learn`, where the directory is derived from the linked skill's path
  (LNK-18).

### Fixed

- Under `--json`, the saved real stdout descriptor is now close-on-exec, so a
  hook cannot write to it (fd 3) and forge the result document (HOOK-32).

### Security

- `lru` updated to 0.18.3, clearing RUSTSEC-2026-0253 (a use-after-free from
  missing panic safety in `LruCache::pop`). It reaches `mind` through
  `ratatui-core`, so it is compiled into every shipped binary; the released
  artifacts are rebuilt with it.

## [0.24.0] - 2026-08-17

### Changed

- Breaking for JSON consumers: `learn --json` of an item that pulls in
  dependencies beyond the explicit selection now refuses with
  `confirmation-required` unless `--yes` is also given, instead of installing
  the closure unprompted. A script driving `mind learn --json <item>` against an
  item with dependencies must add `--yes` (DEP-31).
- `meld --add-root` items on a single-plugin source now install under the
  plugin-name default prefix alongside the plugin's own items, instead of
  unprefixed; a marketplace source's per-entry namespaces still do not reach
  add-root items (DSC-86).
- Source-controlled item names render through sanitizing display accessors at
  every CLI and TUI print site, and an item key is a dedicated type without
  `Display`, so printing a raw key no longer compiles; identity and matching
  stay raw (DSC-95, TUI-75).
- `is_safe_item_name` rejects control, bidi, zero-width, and other invisible
  code points, and an `[[items]] link` target is confined to its kind
  directory, so a source cannot plant a file at the agent home root (DSC-96,
  DSC-97). The blocked-character set covers the Unicode format class, the tag
  block, and variation selectors (NS-73).
- `sync <source> --upgrade` scopes the upgrade pass and its install-hook
  re-runs to the matched sources; a scope spanning more than one source is
  disclosed before its hooks run, `--yes` included (CLI-232..235).
- The `probe` TUI applies upgrades without syncing first, applies exactly the
  key set the confirm modal listed, and memoizes the ~1s staleness poll
  against a stat fingerprint instead of re-hashing every item tree each tick
  (TUI-63, TUI-72..76).
- `evolve` offers a source-built dev binary its own base release, orders
  same-base prereleases by semver precedence, and validates the resolved
  target tag before building download URLs (CLI-140, STO-76, STO-77).
- `mind man` emits one roff page per visible subcommand after the top-level
  page, so the SUBCOMMANDS cross-references (`mind-meld(1)`, ...) resolve
  within the output (CLI-121).
- The recursive item-tree walks (staging copy, file registry, content hash)
  are depth-capped at 128 nested directories; a deeper tree errors instead of
  overflowing the stack (LIFE-52).

### Fixed

- `NO_COLOR=1 mind probe` keeps the TUI's Unicode markers and drops only
  color, as TUI-65 specifies; previously it drew the ASCII fallback glyphs.
- A `forget` whose uninstall hook fails and whose failure-path manifest save
  also fails now propagates the hook error and reports the save failure as a
  warning, instead of masking the root cause (LIFE-48).
- `install` records the source content hash before the store swap drops its
  backup, closing a window where a source read error left the new copy
  installed but unrecorded.
- A failed `absorb` unregisters a destination source it melded itself and
  names the residual destination commit in a warning (ABS-12).
- `recall --tree` no longer renders duplicate nodes when two melded sources
  offer the same unprefixed name and one copy is installed; graph membership
  matches the manifest entry's source as well as its key (DEP-61).
- An item-link URL with `.` path segments (`tree/main/./skills/foo`) parses to
  the same source instance as the plain form instead of registering a
  duplicate (LNK-17).
- Two items in one `upgrade` batch renaming onto the same key are refused
  before any item is applied, instead of the second install silently evicting
  the first (LIFE-46).
- The TUI poll rebuilds the tree only when the snapshot actually changed;
  previously a fresh generation counter forced a rebuild every tick (TUI-15).
- The dependency tree renders a diamond DAG once per subtree with a `(seen)`
  marker and a depth cap, instead of expanding exponentially before the
  install-consent prompt (DEP-64).
- A dangling symlink in an agent-home path is diagnosed with the link and its
  missing target instead of a bare `File exists` (HARN-22, HARN-23).
- `review` findings and error messages sanitize each source-derived field
  before composing the line, so a dangling escape sequence in one field cannot
  swallow the disclosure that follows it.

## [0.23.0] - 2026-08-05

### Added

- Selective lobe mode: `learn --local` and `meld --local` install an item into
  only the current project's lobe instead of the global fan-out set, when run
  inside a registered project lobe. From a directory not inside any registered
  lobe, `--local` is an error naming the fix rather than a silent fall-back
  (HARN-19, HARN-20, HARN-21).
- `sync [source]` fetches a single source instead of every melded source
  (CLI-231).
- `evolve --to <VERSION>` replaces `evolve --version`, which shadowed the global
  `--version`; the old flag stays as a hidden alias. `unmeld` gains `remove`/`rm`
  aliases, and `hooks run` gains a `--rerun` alias for `--force` (CLI-229,
  CLI-230, CLI-228).
- The `probe` TUI marks out-of-date items, lists the pending items in the
  upgrade confirmation, offers a `?` help overlay, honors `NO_COLOR`, and falls
  back to ASCII glyphs on a non-UTF-8 locale. `probe` under `--ascii` or a
  non-UTF-8 locale now shows the plain listing instead of launching the Unicode
  TUI (TUI-63, TUI-64, TUI-65, TUI-71).
- `meld`, `learn`, `forget`, and `unmeld` carry an EXAMPLES section in `--help`.
- The docs document the item downgrade recipe (`meld --pin <old-sha>` then
  `upgrade`).

### Changed

- `--dangerously-skip-install-hook-check` is renamed to
  `--dangerously-skip-hook-check` on `unmeld`/`forget`, where it gates uninstall
  hooks; the old spelling is kept as a hidden alias (CLI-227).
- Source-derived descriptions are sanitized at the point they are read from a
  catalog or `mind.toml`, so a crafted `description` can no longer inject ANSI or
  bidi control sequences into `probe`, `recall`, or `--json` output (DSC-94).
- The `min-mind-version` comparator preserves a nonzero pre-release patch: a
  `0.23.1-dev` binary is no longer read as `0.23.0` by the source gate, the
  policy gate, or `evolve`.
- `config lobes detect` output uses "agent home (lobe)" consistently.

### Fixed

- `--json` without `--yes` no longer bypasses a destructive confirmation on a
  TTY: `forget`, `forget --unmanaged`, `unmeld`, `upgrade`, and `evolve` now
  refuse with `confirmation-required` instead of acting unprompted. In
  particular `forget --unmanaged <ref> --json` no longer deletes the target
  file without consent (LIFE-45).
- `upgrade` renaming an item (for example after an upstream prefix change) no
  longer evicts a different source's item registered under the new name, and no
  longer removes the freshly created link when the old and new link paths
  coincide (LIFE-46, LIFE-47).
- `upgrade` and re-meld save the manifest and hook registry when a batch fails
  partway, so a retry does not re-run hook side effects or leave the manifest
  disagreeing with what is on disk (LIFE-48).
- `sync --upgrade` honors `--yes` (LIFE-49).
- `--local` lobe detection resolves a symlinked ancestor when the project lobe
  directory does not exist yet, so it no longer refuses on a temp directory
  reached through a symlink.
- The `IncompatibleVersion`, `StateTooNew`, and managed-policy remedies point at
  `mind evolve`, the binary self-update verb, not `mind upgrade`.
- `forget`'s per-source hints print in a deterministic order.
- `atomic_write` fsyncs before the rename, for crash-safety of `manifest.json`
  and `sources.json`.

### Security

- Release binaries embed a dependency SBOM (`cargo-auditable`), so
  `cargo audit bin mind` can scan a downloaded release against the RustSec
  advisory database.
- `anyhow` (a transitive dependency) is bumped to 1.0.104, clearing
  RUSTSEC-2026-0190 (unsoundness in `Error::downcast_mut`).

## [0.22.0] - 2026-07-30

### Fixed

- `mind review --fix` was deleting valid `{{ns:}}` tokens out of prose,
  producing bare names that no longer resolve under a prefixed meld. The
  hand-rolled scanners that decided whether a token sat in prose or code are
  replaced by a `pulldown-cmark` parse, shared by `--fix` and `init-source
  --template`'s wrapper, so code spans, fenced and indented blocks, list and
  blockquote containers, and backslash escapes are read as CommonMark defines
  them (NS-46, NS-47, NS-49, NS-50). Ten misclassifications are closed,
  including several the hand-rolled scanners never saw: a fence opened on a
  list-marker line, a code span crossing a thematic break or setext underline,
  a fence inside a blockquote, and a leading UTF-8 BOM displacing the first
  line's structure.
- `review --fix` no longer nests a `{{ns:}}` token inside one that spans a line
  break, which produced `{{ns:\n{{ns:name}} }}` and made the source fail to
  install (NS-51).
- `review --fix` no longer rewrites link syntax. A sibling name used as a
  reference label or a relative destination was wrapped, so the reference
  stopped resolving and rendered literally; destinations, titles, reference
  labels, and link reference definitions are now syntax, while a name in a
  link's visible text is still a prose reference and is still wrapped (NS-52).
- `meld` on an already-melded source whose linked working tree has since
  vanished no longer reports it as a healthy source with `0 item(s)` at exit
  0; it now names the gone working tree the same way `recall`/`probe`
  already did (CLI-212, CLI-213).
- `review`'s CLI-215 ambiguity note is now printed at most once per target.
  Taking the CLI-214 local-directory reading no longer also prints the
  CLI-215 note, which would tell the user to write `./<target>` to get the
  very reading `review` had just taken (CLI-216).
- A relative `[discover].sources` entry that only resolves inside a curator's
  own working tree, and inside a clone resolves to a sibling mind never
  created, no longer hard-fails the whole meld under the DSC-80 curator
  guard; it is skipped with a warning, and the absolute entry `dump` always
  emits for the same nested source still installs it (DSC-93).
- `resources/install.sh`'s `fetch_to` (the release-asset and `SHA256SUMS`
  downloader) now checks for `curl`/`wget` on `PATH` itself, instead of
  surfacing a misleading `download failed: <url>` when neither is present and
  `MIND_VERSION` skipped the earlier check that would have caught it (STO-74).
- `--force`'s `--help` text on `config lobes add`/`link-project` now names
  both effects it has: overwriting a snapshot target, and overriding the
  backfill guard on a foreign file at a lobe-add target. It previously named
  only the snapshot one.
- A local-path source is now recorded as an absolute path, so melding by a
  relative path and then working from another directory no longer breaks the
  source. An existing relative path is migrated to absolute on load when it
  still resolves to an existing directory (STO-72, STO-73).
- A source whose linked working tree is gone is now reported and skipped by
  the commands that list the catalog (`recall`, `probe`, `introspect`,
  `upgrade`) instead of failing the whole command. Naming such a source
  directly still errors (CLI-212, CLI-213).
- A relative local path in a curated mind.toml's `[discover].sources` now
  resolves against the directory that declares it, not the consumer's working
  directory (DSC-92).
- `review` now accepts any target naming an existing directory that does not
  first match a melded source, so a bare or two-segment relative path is
  reviewed locally instead of being treated as owner/repo and cloned
  (CLI-214, CLI-215).
- Registering a lobe now creates its directory and links the already-installed
  items into it, so `link-project` and `config lobes add --preset` no longer
  register a lobe that silently never receives anything (HARN-15, HARN-17).
- `introspect --fix` no longer reports a lobe it pruned in the same run as an
  outstanding issue (HARN-18).
- `hooks run` that could not run anything because it had no terminal now names
  the cause and an exact, copy-pasteable command (naming the `--event` it
  selected) to run it unattended, and exits non-zero instead of reporting
  success. This now covers an item target (`<source>#<item>`) the same as a
  source target (HOOK-106, HOOK-107, HOOK-108).
- Policy allowlist matching now compares the base `host/owner/repo` identity at
  every gate, so an instance admitted at meld time is no longer skipped by
  `sync`, `upgrade`, and install-hook gating under a locked allowlist.
  Previously no writable `allow` pattern could admit an item-link (`#<path>`) or
  alias (`@<prefix>`) instance after meld (POL-67).
- A source whose `owner` legitimately contains `@`, such as a local path under
  `proj@v2/`, is no longer refused by a locked allowlist entry that matches it
  verbatim (POL-68).
- `upgrade` now reports an installed item whose recorded source is no longer
  registered as exactly that, instead of claiming the managed policy's allowlist
  refused it. It is still not upgraded (POL-69).
- `mind evolve` no longer fails outright when the curl config file holding the
  GitHub token cannot be written; it proceeds unauthenticated (STO-62).
- `mind hooks run` / `hooks list` now resolve a target that exactly matches a
  registered source identity as that source, even when the identity contains
  `#` (an item-link instance's own identity), instead of parsing it as an item
  ref that matches nothing. An item-link instance's source-level hooks are now
  addressable by its own identity, not only via an over-broad glob (HOOK-105).
- `mind dump` now emits an `add-roots` key for a source melded with
  `--add-root`, and the emitted super-source threads it through nested melds,
  so re-melding a dump no longer silently drops items an added root
  contributed (DUMP-11).
- A deep `tree`/`blob` URL whose tail is not a valid item link (a `blob` URL
  not ending in `/SKILL.md`, a `tree` URL with no skill path) now reports a
  specific error naming the URL and the two expected link shapes, instead of
  the generic "not a valid repo spec" (LNK-14).
- Two `--add-root` roots that surface the same on-disk item through different
  scan passes now de-duplicate instead of erroring `DuplicateItem`; the error
  remains for a genuine same-name collision at distinct paths (DSC-87).
- `ssh://user@host/owner/repo` parses again. The identity host now strips a
  userinfo prefix (split on the last `@`) before validation; it was refused by
  the identity-part validation added earlier this cycle (STO-67).
- `install.sh` now falls back to the `gnu` Linux artifact when the `musl` asset
  is unavailable, so it still works against a release that predates the musl
  build legs (STO-71).
- `introspect` now reports a source it cannot scan as an issue and completes
  the run, instead of aborting; `upgrade` names such a source instead of
  reporting everything up to date (CLI-210, CLI-211).
- `dump` now reconstructs an item-link URL from the recorded
  `host`/`owner`/`repo`, instead of from the source's `url` (which an
  SSH-preferring config rewrites), so a dump taken with `ssh = true` re-melds
  instead of aborting the super-source meld (LNK-13).
- Each item-link instance now gets its own clone directory, so two links from
  one repo at different refs no longer clobber each other's checkout, and
  `unmeld` of one no longer breaks the other (STO-70).
- `mind hooks run <source>#<item> --event install` no longer errors on every
  repeat run once the hook already ran. An installed item now records which
  install hooks ran at which commit, the same way a source does, so a run
  against an item already up to date settles to exit 0 instead of returning
  `HooksNotRun` forever (HOOK-110).
- `HooksNotRun`'s remedy no longer echoes a multi-match selector as an
  unquoted shell glob (e.g. `hooks run --event install '*'` printing a
  command whose bare `*` expands against the caller's cwd if pasted). When
  several sources or items matched, the message now lists their resolved
  identities instead of synthesizing one fake command (HOOK-106).

### Added

- An item may opt specific non-markdown files into token expansion with an
  `expand:` frontmatter key: a whitespace-separated list of item-relative paths
  (the same scalar form `requires:` uses). Each listed file is expanded at
  install exactly as a markdown file is (`{{ns:}}`, `{{path:}}`, `{{tools:}}`,
  `{{self}}`), so a bundled script can reference a sibling tool or adjacent file
  without a language-specific self-locate. A path token in an expand-listed file
  renders as an absolute store path, not the `~` form markdown uses, since the
  file is program input. The key lives on the item, not in `mind.toml`'s
  inventory, so declaring it keeps convention discovery on and does not force a
  source to enumerate its other items. A bad entry (an absolute path, a `..`
  segment, or a file the item does not ship) fails the install as a
  `BadReference` during staging, and `review` reports the same as a hard
  `bad-expand` finding; an expand-listed file is no longer flagged `inert-token`,
  and an unresolved token in it is a hard `bad-reference` rather than dead-text
  advisory (NS-57, TOOL-20, CLI-226).
- `hook::is_tty` now honors a `$MIND_TTY` override (falsy: empty, `0`,
  `false`, `no`, `off`; anything else is truthy), read before inspecting
  stdin, so the interactive-consent branches are reachable from a headless
  test (HOOK-109).
- `SECURITY.md` (reporting channel, trust model), `CONTRIBUTING.md`,
  `CODE_OF_CONDUCT.md`, issue and pull-request templates, and a `dependabot.yml`
  covering both `cargo` and `github-actions`.
- Linux release artifacts for `x86_64-unknown-linux-musl` and
  `aarch64-unknown-linux-musl`. `install.sh` and `evolve` now prefer the musl
  build, which starts on distributions older than the build runner's glibc; the
  gnu artifacts remain for the Homebrew formula.
- Build provenance attestation on release artifacts, soft-verified by
  `install.sh` when `gh` is available.
- CI jobs for the declared MSRV (1.88) and for RustSec advisories.
- `--json` now answers every verb with one JSON document on stdout, except a
  closed exclusion list (`dump`, `completions`, `man`, `evolve`,
  `init-source`). `review` answers with a findings document and folds a hard
  finding into the error envelope's new optional `details` member; `hooks
  list` answers with a hooks document; `hooks run` answers a successful run
  with an existed/ran/skipped tally (CLI-218, CLI-219, CLI-220, CLI-221,
  CLI-222).
- `review` reports, as an advisory `inert-token` finding, any `{{...}}` token
  found in a non-markdown item file, whether or not it names a real referent.
  Previously it only flagged an unresolved token there; a token that WOULD
  resolve (e.g. `{{tools:name}}` naming a real sibling tool, in a bundled
  `.sh`) went unreported, even though it never expands outside markdown
  either and is left literal at install (CLI-223).

### Changed

- `{{ns:}}`, `{{path:}}`, `{{tools:}}`, and `{{self}}` tokens now expand only
  in a markdown file (`md`, `markdown`, `mdown`, `mkd`, case-insensitively),
  not every text file of an item. A token left in a non-markdown file (a
  script, data) is no longer expanded and is left exactly as written; an
  unresolvable `{{ns:}}` there no longer fails the install, since nothing
  there was ever expanded (NS-53, TOOL-19).
- `review --fix` no longer rewrites a non-markdown item file. It still
  reports a finding there (a hardcoded path, a misplaced token, an unguarded
  reference); it just leaves the file unrewritten (NS-54).
- `dump` now emits an item-link instance as a deep `tree` URL rebuilt from its
  recorded parts and pinned by `pin-ref`, instead of skipping it with a note. A
  skill installed from a pasted URL is reproduced by melding the dump, including
  an aliased instance and a `file://` link (LNK-13).
- `evolve` names the resolved target triple in its report and `--json` output
  before downloading, so the Linux gnu to musl artifact change is visible up
  front. The existing keys are unchanged; `target_triple` is added (STO-65).
- `meld --pin` on an already-melded source now re-pins it, rather than printing
  that the flag was ignored. It resolves the pin against the source's current
  one, re-checks-out the clone when the commit differs, and records the new pin
  and commit; a failure to resolve or clone leaves the source untouched. There
  was previously no command that re-pinned a source (CLI-209).
- `meld` refuses a repo spec whose `repo` part contains `@` or `#`, or whose
  `owner` contains `#`. A repo literally named `foo@bar` and the repo `foo`
  melded as `@bar` computed the same identity and the same clone directory, so
  the second was treated as a re-meld of the first and the two shared one clone.
  `@` stays legal in `owner`, where it collides with nothing (STO-64). The same
  rule applies to an item link's path (LNK-16).
- A curator's suppressed `add-roots` is now named in the DSC-60 warning, with a
  pointer to the un-gated consumer-side `meld --add-root` (DSC-88).
- A top-level `meld` that discovers zero items now says what it scanned and how
  to reach items elsewhere in the repo, naming the convention paths and
  `--root`/`--add-root`/`--flat-skills`, instead of reporting success with
  `(0 item(s))` (CLI-205).
- A re-meld now notes which of `--root`, `--add-root`, `--flat-skills`, `--pin`,
  and `--install-hook` it ignored and what to do instead. Those flags apply only
  at the meld that first registers a source, and were previously dropped
  silently (CLI-206).
- Bare `mind` prints help on stdout and exits 0, instead of a clap usage error
  on stderr with exit 2 (CLI-207).
- `learn <name>` hints at `mind learn --all <name>` when the query names a
  melded source rather than an item (CLI-208).
- The fork note names the pre-existing instances by their registered
  identities. It previously named the bare `host/owner/repo`, which is not
  necessarily a registered source and so was not a handle `unmeld` accepts
  (STO-63).
- `hooks run`/`hooks list` error on a target that matches both a registered
  source identity and an installed item, naming both disambiguated forms, rather
  than silently resolving to the source. `source:<target>` forces the source
  reading and `<source>#<kind>:<name>` forces the item reading (HOOK-105).
- A git auth failure now leads with the possibility that the repo does not
  exist, is private, or is misspelled, before the SSH and credential-helper
  remedies. GitHub answers an unauthenticated request for a missing repo with a
  credential prompt, so a typo'd repo was reported purely as an auth problem.
- `SourceNotFound` and `UnknownLobe` name the command that lists the valid
  values, matching `ItemNotFound`.
- `install.sh` reports an explicit error when the install directory is not
  writable, instead of exiting silently with no binary, and matches the
  checksum line exactly rather than by an unanchored pattern.
- The minimum supported Rust version is now 1.88 (was 1.85), to use let-chains.
  Building from source needs a 1.88+ toolchain; installing a released binary,
  the `install.sh` script, or Homebrew is unaffected.
- `spec/` is included in the published crate, so `cargo test` works against an
  unpacked `.crate`; `.claude` is excluded.
- `meld` prints an explicit note when a differing `--namespace` forks a new
  coexisting instance of an already-melded repo (STO-60). `learn <url> --pin`
  on an already-melded link prints a note that the pin was ignored instead of
  silently dropping it (CLI-203).

### Security

- `--json` output is now produced from a single reserved channel: `main`
  redirects the process's real stdout to stderr for the whole run and prints
  only the recorded result document (or the CLI-181 error envelope) at the
  very end, instead of relying on discipline at each call site. This closes
  several concrete leaks (an unconverted progress line printed ahead of the
  envelope on the install-hook, uninstall-hook, item-build-hook, and
  item-install-hook paths) and a distinct class (a nested verb call -- `sync`'s
  `auto_meld` install pass, `learn <url>`, `absorb` -- printing its own extra
  result object ahead of the caller's, so stdout under `--json` could carry
  more than one document). It also forecloses the general case: a source's
  install hook is arbitrary output chosen by its author, and previously any
  unrouted print anywhere in the call graph could reach `--json` stdout,
  including a well-formed forgery of the result envelope (CLI-217).
- `evolve` verifies the downloaded archive's build-provenance attestation with
  `gh attestation verify` when `gh` is on PATH, after the checksum check and
  before extraction. An absent `gh` or a tooling failure (no `attestation`
  subcommand, no network, auth required) proceeds; a genuine verification
  failure aborts and leaves the running binary in place. This is deliberately
  stricter than `install.sh`, which never blocks: `gh` reports a substituted
  artifact with the same "no attestations found" wording it uses for an artifact
  that was never attested, so treating that as benign would defeat the check for
  the case it exists to catch. No released version this can download predates
  attestation, since the download runs only when the target is newer than the
  running binary (STO-66).
- Metadata read from a source is now size-capped at 8 MiB: `mind.toml`, item
  frontmatter, and Claude plugin and marketplace manifests. An oversized file is
  refused naming the file and the limit, and is never fully read into memory.
  Item content (`{{ns:}}` expansion, the reference scan, `review`, the TUI
  preview, hashing) stays uncapped by decision (DSC-90, DSC-91).
- A repo spec is now refused when the `host`, `owner`, or `repo` it parses to is
  not a single safe path component (empty, `.`/`..`, containing `/` or a control
  character; `host` also rejects `@` and `#`). Those parts are joined into both
  the source identity and the clone path, and the SSH form splits only on the
  first `:`, so `git@../../elsewhere:owner/repo` resolved the clone path outside
  the sources tree, which `meld` deletes before cloning. A melded repo could
  reach this through a nested `[[discover.sources]]` entry, with no per-entry
  consent, and again on every `sync` (CLI-204). The `host` rule also refused
  the standard `ssh://user@host/owner/repo` spelling; the identity host now
  strips a userinfo prefix (split on the last `@`) before validation,
  restoring it, while the full authority is still used for the clone url
  (STO-67).
- Clone paths are now confined to the sources dir before any destructive or
  clone operation, and `Registry::load` revalidates identity parts, the
  identity alias, and pin values on load, dropping an offending entry with a
  warning rather than failing. A stale entry written by an older version could
  otherwise direct a delete outside `~/.mind` (STO-68, STO-69).
- Managed-policy allowlist matching derives the base identity structurally from
  the source's own fields rather than by scanning the identity for the first
  `#`/`@`. `owner` and `repo` may legitimately contain those characters, so a
  string scan admitted a repo named `blessed@evil` under a locked allowlist
  naming `blessed` (POL-68).
- `evolve` refuses a `GITHUB_TOKEN`/`GH_TOKEN` containing characters that would
  inject directives into the generated curl config file (STO-62).
- The TUI's stdout capture file is created exclusively in a 0700 temp directory
  with mode 0600, instead of being created and truncated at a predictable path
  in the shared temp dir, where a pre-planted symlink redirected the write
  (TUI-61).
- `evolve` now passes the `GITHUB_TOKEN`/`GH_TOKEN` bearer header to curl via
  a private 0600 config file instead of the command line, so it is no longer
  visible in the process table. The `wget` fallback still passes it on the
  command line; the shared-host exposure difference is now documented
  (STO-61).
- `review` finding messages are now passed through `strip_ansi` at
  construction, so an ANSI escape or Unicode bidi-override sequence embedded
  in source-controlled text (a token, a hardcoded path) is stripped from both
  the human `error [kind]: ...`/`advisory [kind]: ...` output and the
  `--json` document; previously neither was sanitized (CLI-224).
- Every printed remedy that splices a source- or user-influenced identity into
  a runnable `mind ...` command now shell-quotes that identity, not only the
  `MindError` variants an earlier pass reached: the re-meld ignored-flags and
  `--keep-items` notes, the curator add-root hint, the collision and non-TTY
  install hints, the `source_status` listing, the `probe`/`learn`/`config
  lobes remove` hints, and the `review` shadow note for a directory that also
  parses as a remote spec. A name carrying a quote, `$`, or backtick can no
  longer break out of a command a user pastes (CLI-225).
- `commands.rs` no longer carries its own `strip_ansi`, which stripped only
  bidi overrides and deleted control runs; every caller now routes through the
  shared `sanitize::strip_ansi`, which also strips directional marks
  (U+200E/U+200F/U+061C) and zero-width code points (U+200B/U+2060/U+FEFF) and
  collapses a control run to a space. A hostile plugin or marketplace
  description could previously carry those code points through the weaker copy
  onto stdout and into a `--json` document.

### Documentation

- Tooling guide: documented the `expand:` frontmatter key next to the
  markdown-only rule it relaxes, with the absolute-path rendering, the
  bad-entry failure, and the cross-source caveat; the source-layout page points
  at it from the token section (NS-57, TOOL-20).
- Authoring guide and commands reference: corrected `review`'s target
  precedence to "a target naming an existing directory is read as that local
  path unless it first matches a melded source's identity" (was stated as
  unconditional).
- Configuration guide: corrected lobe backfill to say only a managed lobe
  (not `--snapshot`) gets its directory created immediately, and that
  backfill covers already-installed items of the kinds the new lobe admits,
  not every installed item.
- Enterprise guide: added a `GITHUB_TOKEN`/`GH_TOKEN` visibility note for
  shared hosts, covering the curl-vs-wget token exposure difference (STO-61).
- Policy reference: documented that allow/lock matching runs against the base
  `host/owner/repo` identity, so an item-link or aliased instance inherits its
  repo's allow decision (POL-67).
- Commands reference and configuration guide: documented the `@<prefix>` and
  `#<path>` instance selectors for `unmeld`, `upgrade`, and `recall`, and the
  `meld --namespace` fork-a-new-instance behavior (STO-60).
- Configuration guide and `link-project --snapshot` help text: state the
  frozen-copy caveat that a snapshot is not updated by a later `mind learn`.
- Introduction: added Windsurf to the harness list, noting it is
  project-scoped.
- Spec: corrected STO-56 (`link_into_new_lobes` is intentionally not
  reachability-gated); added LNK-15, recording that a bare and an aliased
  link instance of the same path coexist; reworded the accepted-risks note to
  record that unbounded metadata reads are the norm for this class of tool.

### Migration notes

- A `{{...}}` token in a non-markdown item file (a script, data) no longer
  expands, and `review` now flags every one it finds there, resolvable or
  not (`inert-token`). Move the reference into markdown prose, have the script
  self-locate its own resources, or list the file in the item's `expand:`
  frontmatter to keep expanding its tokens (NS-57).

## [0.21.0] - 2026-07-23

### Added

- Per-instance source aliasing: melding the same repo again under a different
  `--namespace`/`--as` prefix now registers a separate `host/owner/repo@<prefix>`
  instance that coexists with the original, each with its own version pin,
  recorded commit, clone, and installed items. The prefix composes with an
  item-link path as `host/owner/repo#<path>@<prefix>`. So one repo can be melded
  several times under distinct prefixes and their items install side by side
  (STO-58, STO-59).
- `evolve` sends `GITHUB_TOKEN` (or `GH_TOKEN`) as a bearer header on its
  `api.github.com` release lookup, so a shared workplace egress IP no longer hits
  GitHub's unauthenticated 60/hour per-IP rate limit and its 403. The token is
  applied only to the API host, never to the artifact download (STO-57).

### Changed

- `meld <repo> --namespace <prefix>` on an already-melded repo now forks a new
  aliased instance instead of re-prefixing the existing source in place.
  Changing a melded source's prefix in place is now the TUI source-editor's job,
  and stays subject to the mutability lock (no change while items are installed;
  CLI-13, CLI-161, NS-30, TUI-53).

## [0.20.0] - 2026-07-17

### Changed

- Reworked `meld` version pinning into a single `--pin <value>` flag (value
  required). `--pin HEAD` freezes the current resolved tip to its commit;
  `--pin <tag|sha|branch>` resolves that ref and freezes it; `--pin branch=<name>`
  follows a branch and `--pin tag=<name>` follows a moving tag. With no `--pin`, a
  source follows the remote default branch. The old `--follow-branch` /
  `--pin-tag` / `--pin-ref` flags remain as hidden deprecated aliases mapping to
  `--pin branch=` / `--pin tag=` / `--pin <ref>` (CLI-200, CLI-201, CLI-202).

### Added

- `learn <url> --pin` freezes a deep-link's branch ref to its current commit when
  registering the single-item source, instead of tracking the branch.

## [0.19.0] - 2026-07-15

### Added

- Project-scoped lobes: a lobe may be any install-target directory, a global
  agent home or a project subdirectory. `mind config lobes add [<dir>] --preset
  <name>` now combines `--preset` with a base path (previously exclusive), and
  `--subdir <rel>` targets an arbitrary harness subdir under the base (skill-only).
  A registered project lobe is managed like any other, so a later `mind learn`
  fans new skills into it and `forget`/`upgrade`/`introspect` maintain its links.
  A lobe receives links only while its parent directory exists, so a moved or
  deleted project contributes nothing and is never recreated; `introspect --fix`
  prunes a vanished lobe from config and the manifest (HARN-10, HARN-13, STO-56).
- `mind link-project [<dir>]`: shorthand for `config lobes add` targeting a
  project, with `<dir>` defaulting to the current directory and `--preset` to
  `windsurf` (HARN-11, CLI-198).
- `--snapshot` on `config lobes add` / `link-project` writes a one-time frozen
  real-file copy of the installed skills into the target and registers no lobe
  (committable, no auto-propagation); `config lobes remove <path> --snapshot`
  detaches a managed target by converting its symlinks to frozen copies before
  unregistering. Under `--json` a snapshot emits a machine-readable result
  (`outcome` `snapshot`/`no-op` with `count` and frozen keys; `detached` with
  `count` on remove) (HARN-12, HARN-14, CLI-199).
- `windsurf` preset for the Windsurf editor. It is project-scoped: Windsurf reads
  skills only from a project's `.windsurf/skills/`, so `config lobes add --preset
  windsurf` (or `link-project`) targets a project directory, and `config lobes
  detect` recognizes an installed Windsurf via `~/.codeium/windsurf` and prints
  `link-project` guidance instead of adding a global lobe (HARN-4, HARN-5).

## [0.18.0] - 2026-07-15

### Added

- `meld --add-root <dir>` (repeatable): convention-scan roots that compose with
  the source's own discovery instead of replacing it. A `marketplace.json` /
  `plugin.json` or an authoritative `mind.toml` keeps defining its items and
  each added root is scanned in addition (both skill layouts at once, plus
  agents/rules/tools), so items the source does not declare become installable.
  Overlapping paths de-duplicate with the manifest entry winning its namespace
  (DSC-84..86, MKT-17, STO-55, CLI-197).
- Item links: `mind learn <url>` with a deep `tree`/`blob` URL to one skill
  (`https://host/owner/repo/tree/<ref>/<path>`, the `blob/.../SKILL.md` form,
  the GitLab `/-/` variants, or `file://` for a local repo) registers the repo
  as a single-item source instance with identity `host/owner/repo#<path>` and
  installs that skill in one step. The link bypasses the repo's declared
  inventory (a marketplace manifest or authoritative `mind.toml` does not gate
  it), the URL ref supplies the pin (branch follows, 40-hex commit pins), and
  several links into the same repo coexist alongside a plain meld of it.
  `meld <url>` registers through the standard flow; a `[discover].sources`
  entry may also be a link (spec/item-link.md, LNK-1..12).

## [0.17.0] - 2026-07-11

### Added

- `mind hooks run <target>` runs a source's or an item's hooks on demand, outside
  the meld/learn/forget/upgrade flows, reusing the same disclosure and consent
  machinery: run a hook you earlier skipped, re-run one whose effect was lost, or
  retry one that failed transiently. A source install run executes only pending
  install hooks by default (`--force` runs all); an item target (`owner/repo#item`)
  runs the item's install/uninstall hooks in place, and `--event build` rebuilds
  the item through the transactional install path so a failed rebuild leaves the
  existing copy untouched. `mind hooks list <target>` reports the hooks in effect
  -- each hook's event, required/optional flag, command, and the pending/last-ran
  state of recorded install hooks -- without running any (HOOK-100..104,
  CLI-194, CLI-195, CLI-196).

### Changed

- The hook consent disclosure now shows a version-control browse URL pinned to the
  disclosed commit alongside the on-disk clone path, so the exact code a hook will
  run can be read in the forge or locally before approving. The URL is derived with
  the same host rules as the compare URL (GitHub-shaped `https` remotes only; no
  URL for GitLab/Bitbucket hosts, SSH remotes, or local/`file://` sources) and is
  sanitized like the other consent fields (HOOK-24).

## [0.16.0] - 2026-07-09

### Added

- `review` `unshipped-tooling` advisory: flags anything that resolves in the
  author's working tree but is git-untracked, so it is absent from a clone and
  breaks on a remote meld though it works locally. It covers a tool's entrypoint
  script or its `TOOL.md` (CLI-190), any item's `{{self}}/...` or `{{path:...}}/...`
  bundled files (CLI-191), and an authoritative `mind.toml` that declares the
  source's inventory (CLI-193).
- `review` `ns-tool-reference` advisory: a `{{ns:name}}` whose only match is a
  store-only tool. A tool's bare name is not runnable, so this is the silent
  failure mode of a `{{tools:name}}` written as `{{ns:name}}`; the advisory points
  at `{{tools:name}}` / `{{path:tool:name}}` instead (CLI-192).

### Changed

- Bad-reference errors name their specific cause instead of the blanket "does not
  match any item": a `{{tools:name}}` naming a tool with no resolvable entrypoint
  (TOOL-17), a `{{path:ref}}` that is an under-qualified cross-kind ambiguity
  rather than a miss (TOOL-18), and an install-time `requires` entry that is
  malformed, cross-source, or ambiguous (DEP-7). The install-time message now
  matches the cause `review` reports.
- A malformed `plugin.json` / `marketplace.json` reports an error naming the
  actual file, instead of mislabeling it "mind.toml at ...".
- A `mind.toml` hook-event error names the offending item or section, not just
  the file.

## [0.15.0] - 2026-07-07

### Added

- Managed-policy `auto_meld` entries can install items during provisioning:
  `install = true` installs every item the source offers after it is provisioned,
  confirmed already registered, or re-pinned, so `mind sync` on a policy-managed
  machine yields a working agent home with no second command. Build hooks are
  skipped by default and opted in per entry with `run-build-hooks = true`;
  install hooks remain skipped in the non-TTY provisioning context (HOOK-22).
  Per-item failures soft-fail (warn, record, continue, non-zero exit) like other
  provisioning errors (POL-58, POL-59, POL-60).
- `mind sync` reconciles a policy `auto_meld` pin change: when a source is
  already registered but its recorded pin differs from the policy's declared pin,
  the recorded pin is updated and the fetch lands the new ref, reported as
  `re-pinned <name> <old> -> <new>`. A fleet pin bump in policy now reaches
  already-provisioned machines instead of applying only to fresh ones (POL-55).
- A `[sources] allow-local` policy knob (default `true`). With `allow-local =
  false` under `lock = true`, local-path and `file://` melds are refused
  regardless of allow patterns, closing the accidental-bypass where a
  `local/*/*` pattern admits anything a user can clone locally. The refusal names
  the reason and the policy file path (POL-56, POL-57).
- A policy may declare `min-mind-version = "X.Y.Z"`. A binary that understands
  the key but is older reports `managed policy requires mind >= X, running Y;
  upgrade mind` instead of an opaque unknown-field error, and the check runs
  before the strict parse so it wins over any newer key the old binary does not
  know (POL-61, POL-62, POL-63).

### Security

- `mind` warns when the system managed-policy file or its parent directory is
  writable by a non-root user, since a local user could otherwise alter enforced
  policy. The check is a warning, never a refusal (a misprovisioned fleet stays
  functional while the misconfiguration is visible), and is skipped for a
  `MIND_POLICY_FILE` path, which is user-trust by definition (POL-64, POL-65).
- A policy-disallowed `meld` is now refused before any clone. The allow/lock
  check runs on the parsed source identity ahead of the network fetch, so a
  source outside the allowlist produces no egress and no repo content lands on
  disk (the pinned-ref check still runs post-clone, since it needs
  `mind.toml`). Previously the full clone happened and was then deleted
  (POL-36).
- Git stderr echoed on a clone or `sync` failure, and curl/wget output echoed on
  a self-update failure, are stripped of ANSI escapes, control characters, and
  bidi overrides before printing. A hostile source or endpoint can no longer use
  those bytes to spoof or hide the displayed error (CLI-186, STO-54).

### Fixed

- Under `--json`, a `meld` clone failure now carries git's stderr as the cause
  in the error envelope instead of the placeholder `<no stderr>`; the
  human-mode trailer reads `(git output above)` rather than swallowing the cause
  that was just streamed (CLI-184, CLI-185).
- `MIND_HTTP_TIMEOUT_SECS=0` is clamped to the default 15s instead of being
  passed through as "no timeout", which had silently defeated the knob whose
  purpose is bounding a blackholing firewall (STO-52).
- Every `wget` invocation (self-update and `install.sh`) now passes `--tries=1`,
  so a blackholed endpoint no longer takes ~20x the intended timeout bound via
  wget's default 20 retries (STO-53).
- A failed policy `auto_meld` provisioning entry no longer persists a
  partially-registered source: `sync` snapshots and rolls back the in-memory
  source list around each entry, so a later save cannot record a partial entry
  (POL-35).
- The `evolve` proxy hint no longer suggests configuring git's `http.proxy`,
  which has no effect on the curl/wget subprocesses `evolve` uses; it now points
  at `HTTPS_PROXY`/`HTTP_PROXY` and the `~/.curlrc` `proxy-negotiate` escape
  hatch for NTLM/Kerberos proxies.

### Changed

- `learn <typo>` with sources melded no longer suggests `mind sync` in the base
  error; it points only at `mind probe`, since `sync` cannot conjure an item
  name that does not exist (CLI-179).
- The "no sources melded" message is now identical across `sync`, `recall`,
  `recall --sources`, and `probe`, always naming `mind meld <owner/repo>` as the
  next step (CLI-187).
- A `SourceNotAllowed` refusal now names the active policy file path, so a
  developer behind a locked policy can see what refused them (POL-37).
- `mind introspect --json` now includes a `"schema": 1` field alongside the
  existing `issues`, `sources`, and `items` fields, matching the envelope that
  `recall` and `probe` emit. The existing fields are unchanged, so scripts
  keying on them keep working (CLI-189).
- When a managed policy pins `[binary] self-update` below the running binary,
  `evolve` (and `evolve --check`) prints a warning that the running version
  differs from the policy pin, which is an upper bound and does not downgrade.
  The exit code is unchanged and `--json` output is unaffected, so
  `evolve --check --json`'s `outcome` field stays the hook for fleet skew
  monitoring (POL-66).

### Documentation

- Enterprise guide: corrected the release-download CDN host to
  `release-assets.githubusercontent.com` (recommending `*.githubusercontent.com`;
  the previously listed `objects.githubusercontent.com` blocked `evolve` and
  `install.sh` at the redirect); added a binary-update trust-model note
  (checksums verify integrity, not origin; a TLS-terminating proxy can
  substitute both, so the posture for untrusted egress is `self-update = false`
  plus IT-distributed binaries); corrected the proxy env-var guidance (curl
  ignores uppercase `HTTP_PROXY`, wget reads lowercase only) and added the
  `~/.curlrc` escape hatch, a `known_hosts` pre-seed step, a `recall --json` jq
  example, and a GHES non-standard-port note.
- Policy reference: documented the `[binary]` self-update table and its
  `POL-51..54` semantics; corrected the fail-closed claim (plain `recall` and
  `review --policy` remain usable against a malformed deployed policy); reworded
  the POL-11 note to "refused before any clone".
- Install guide: the Updating section warns that a 0.13.0 binary self-deadlocks
  on `evolve` and must be reinstalled.
- Commands reference: the `dump` section names the carried-through key as
  `namespace`, not the stale `as`; the `--json` section now documents
  `introspect`'s real shape (`issues` array with `sources` and `items` integer
  counts) separately from `recall`/`probe`, instead of implying `introspect`
  emits an `items` array.
- Policy reference: documented the `auto_meld` `install` and `run-build-hooks`
  entries, the `[sources] allow-local` knob with the local-path identity shape
  and mirror-directory guidance, `min-mind-version` and the deployment-ordering
  constraint (upgrade binaries before deploying a policy that uses new keys),
  the pin's upper-bound semantics for `evolve`, and a deployment section for the
  policy file's ownership and permissions. The enterprise guide's CI recipe now
  uses `install = true` so `mind sync` followed by `mind recall --json` is a
  complete provisioning step.

## [0.14.0] - 2026-07-06

### Added

- Managed policy can control `mind evolve` via a `[binary]` table:
  `self-update = false` disables self-update entirely (both `evolve` and `evolve
  --check` fail before any network call), `self-update = "X.Y.Z"` pins evolve to
  a version (resolved offline, a conflicting `--version` is rejected), and
  `true`/absent leaves it unrestricted (POL-51, POL-52, POL-53, POL-54).
- Under `--json`, a `MindError` is emitted to stdout as
  `{"schema":1,"error":{"kind":"...","message":"..."}}` instead of only plain
  text on stderr, so a script parsing stdout gets a machine-readable reason. The
  exit code is unchanged, `kind` is a stable per-variant slug, and clap usage
  errors (exit 2) stay plain text (CLI-181, CLI-182, CLI-183).
- Documentation: a "Restricted networks and enterprise" guide page (egress
  endpoints, proxy/CA/private-repo config, the self-update policy knob,
  air-gapped installs, a worked `policy.toml`, and a team/CI provisioning
  recipe), plus `--dangerously-skip-build-hook-check` and troubleshooting
  entries for proxy/CA/auth failures.

### Security

- Source-derived fields in the hook consent disclosure (command, identity, pin
  description, commit, clone path) are stripped of ANSI escapes, control
  characters, and bidi overrides before the prompt is shown, so a malicious
  source can no longer rewrite the warning line or reorder the displayed command
  on the surface where the user consents to run hook code (HOOK-91).
- `[discover]` skill globs now validate the parent directory name (the bare
  skill name) instead of the always-"SKILL" file stem, so a hostile skill
  directory name is rejected at discovery time as the `[[items]]` path already
  was (DSC-83).

### Fixed

- `mind evolve` no longer self-deadlocks on the real update path. `evolve` takes
  no outer command lock; it acquires the exclusive lock itself inside the
  download-and-swap step (STO-46, STO-48). The 0.13.0 classification took the
  lock on one fd and then blocked forever re-acquiring it on a second fd, so any
  `evolve` that reached the download hung. A 0.13.0 binary cannot self-update
  past this hang: reinstall via install.sh, Homebrew, or `cargo install` to get
  this fix.
- `upgrade` produces a `/compare/` link for any https remote, including GitHub
  Enterprise Server, instead of only github.com (CLI-176).
- `upgrade` no longer prints a 404-prone GitHub-shaped compare link for GitLab
  and Bitbucket remotes (hosts containing `gitlab` or `bitbucket`); the link is
  suppressed for those forges and unchanged for GitHub/GHES/Gitea (CLI-188).
- `evolve` network fetches now carry a connect timeout (default 15s, override
  via `MIND_HTTP_TIMEOUT_SECS`) and a generous max-time, so a blackholing
  firewall no longer hangs the update indefinitely; `install.sh` gets the same
  flags. The wget string-fetch path no longer suppresses stderr, so a failure
  reports a real reason, and proxy failures (HTTP 407) carry a
  `HTTPS_PROXY`/`git http.proxy` hint (STO-52).
- `sync` soft-fails individual policy `auto_meld` provisioning entries (warn,
  record, continue) instead of aborting the whole command, so already-melded
  sources still sync when an entry is unreachable; `sync` exits non-zero when
  any entry failed (POL-34, supersedes the POL-32 failure mode).
- A top-level `meld` that fails to clone now leads with git's stderr (the real
  cause) and hints at the SSH remote form, `ssh = true`, or a credential helper
  on an auth failure, and at `HTTPS_PROXY`/`git http.proxy` on an HTTP 407; the
  reconstructed clone command and internal store path move behind `--verbose`
  (CLI-177, CLI-178, CLI-180).
- `learn <typo>` with sources melded points at `mind probe <partial>` to search
  instead of `mind sync`, which cannot conjure a nonexistent item (CLI-179).
- The note printed when `meld` registers only over non-TTY stdin now says
  explicitly "registered only, nothing installed", so a CI run does not mistake
  the exit-0 success for an install.

## [0.13.0] - 2026-07-04

### Security

- The namespace prefix is validated as a single safe path component at every
  ingress (`[source]` declaration, marketplace entry name, `--namespace` flag
  and prompt), and `install()` re-checks the effective name before building
  store/staging/link paths. A hostile prefix like `../../x` can no longer write
  or later delete outside the store and lobes (NS-28, LIFE-44).
- `[discover]` glob patterns are rejected when absolute or `..`-bearing, and
  every match is canonicalized and confined to the source clone, closing an
  arbitrary-file-read into the store (DSC-81).
- `mind evolve` verifies the downloaded tarball against the release's
  `SHA256SUMS` asset before extraction (fails closed), stages the replacement
  binary under a unique non-clobbering name, and holds an exclusive lock across
  the swap (STO-45, STO-46, STO-47). `install.sh` performs the same checksum
  verification.
- All source-derived strings are stripped of ANSI escapes, control characters,
  and bidi overrides before entering the TUI model (TUI-60).
- Managed-policy `auto_meld` pin values (`tag`/`ref`/`follow_branch`) pass
  through git ref validation, rejecting values like `--upload-pack=...`
  (POL-33).

### Added

- Conventional verb aliases: `add` (meld), `install` (learn), `uninstall`
  (forget), `update` (sync), `search` (probe), `list` (recall), `doctor`
  (introspect), `self-update` (evolve). All visible in `--help` (CLI-172).
- `learn`/`upgrade`/`meld`/`sync --upgrade` accept
  `--dangerously-skip-build-hook-check` to run item build hooks
  non-interactively, making built items installable in CI (HOOK-74).
- `MIND_DEFAULT_LOBE` sets the default agent home; `CLAUDE_HOME` remains a
  documented legacy fallback (CLI-170).
- `sources.json` and `manifest.json` carry a `"version": 1` schema field
  (absent = 1 on read); a file written by a newer `mind` produces a clean
  error telling the user to upgrade (STO-50, STO-51).
- The exit-code contract is specified and tested: 0 success, 1 runtime error,
  2 usage error, others reserved (CLI-175).
- Release pipeline: a `SHA256SUMS` asset covering all tarballs, a macos-14 test
  job in CI and the release gate, a tag-vs-Cargo.toml version guard, a pinned
  release toolchain, and a daily canary workflow that melds `jaemk/mind` to
  catch flagship layout drift.
- `cargo install mind-cli` documented as a first-class install method (README,
  install guide, landing page) with a crates.io badge; Intel macOS installs
  this way (no Intel darwin binaries are published).

### Changed

- Breaking: the `-n` short flag now consistently means `--dry-run`.
  `--namespace` is `-N` on `meld`/`review`/`init-source`; `probe --no-tui` is
  long-only (CLI-163, CLI-164, TUI-54).
- `meld --link-only` is renamed `--register-only` and `unmeld --unlink-only`
  is renamed `--keep-items`; the old spellings keep working as hidden
  deprecated aliases (CLI-165, CLI-166).
- Breaking for JSON consumers: `probe --json` and `recall --json` emit
  `{"schema": 1, "items": [...]}` instead of a bare top-level array, and the
  mutating-verb JSON envelope gains `"schema": 1` (CLI-167, CLI-168).
- Breaking for scripts: `upgrade` now fetches each involved source before
  computing deltas (per-source failures are reported and skipped);
  `--no-sync` restores the old fetch-free behavior. `sync --upgrade` remains
  as deprecated sugar (CLI-169).
- `[source].namespace` is the canonical mind.toml key for the namespace
  prefix; `prefix` still parses as a deprecated alias and `init-source`
  rewrites it on update (DSC-82).
- config.toml `absorb-to` (kebab-case) is the canonical key; `absorb_to`
  still parses (CLI-171).
- Future kind words are reserved as namespaces: command, hook, mcp, plugin,
  prompt, mode, output-style (NS-29).
- Onboarding docs teach meld's install-by-default flow: `mind meld <repo>`
  previews the catalog and prompts to install everything; the granular
  register-then-learn path uses `--register-only`. The meld and unmeld help
  text states the install/uninstall defaults (CLI-173, CLI-174).
- `cargo publish` runs from the tagged commit instead of main.
- Cargo.toml carries publish metadata: `keywords`, `categories`, `readme`,
  `rust-version = "1.85"`, and excludes spec/ and docs/ from the crate.

### Removed

- Breaking: the `unmeld detach` and `config target` synonym aliases; both are
  usage errors now. `unlearn` and `status` remain (CLI-172).

### Fixed

- The six README deep links into the docs site 404'd; they now point under
  `/guide/` where the mdBook deploys.
- `ItemNotFound` suggests `mind meld <repo>` when no sources are melded
  instead of the unhelpful sync/probe hint; `UnknownPreset` lists the real
  presets (gemini, codex, universal); `LinkOccupied` names the `--force`
  remedy.
- Content hashing length-prefixes fields and type-tags symlinks so contrived
  (path, content) splits and file/symlink pairs cannot collide (LIFE-35).
  Every stored hash changes: each installed item reports drift once after
  upgrading; run `mind upgrade --yes` to re-record.
- The frontmatter reader strips a leading UTF-8 BOM, so BOM-prefixed items
  keep their descriptions (DSC-23).
- Stale terminology: the old item-upgrade sense of `evolve` replaced with
  `upgrade` across spec and docs; `as =` examples replaced with
  `namespace =`; the formula and about strings list all four item kinds.

### Migration notes

- Replace `meld -n <ns>` / `review -n <ns>` / `init-source -n <ns>` with `-N`
  or `--namespace`; replace `probe -n` with `probe --no-tui`.
- Replace `--link-only` with `--register-only` and `--unlink-only` with
  `--keep-items` (old spellings still work, hidden).
- JSON consumers of `probe --json` / `recall --json` must read the `items`
  field of the new envelope.
- Scripts relying on `upgrade` not fetching should pass `--no-sync`.
- Replace `unmeld detach` with `unmeld`; `config target` with `config lobes`.
- After upgrading, every installed item reports drift once (hash framing
  change); `mind upgrade --yes` re-records the new hashes.
- In mind.toml, prefer `[source].namespace` over `prefix`, and in
  config.toml `absorb-to` over `absorb_to`; the old keys still parse.

## [0.12.0] - 2026-07-02

### Added

- A repo can be both a Claude plugin marketplace and a `mind` curator. A bare
  `[discover].sources` list in a co-present `mind.toml` composes with a
  `.claude-plugin/marketplace.json` (or `plugin.json`) instead of suppressing it:
  the manifest defines the repo's own items and the curated chain layers on top
  (MKT-16). New `marketplace-curator` example.

### Changed

- An own-item source-discovery directive now suppresses only a co-present
  `.claude-plugin/` manifest's own-item layer, and the set of such directives is
  broadened. A `mind.toml` `[source].roots`/`flat-skills`, or a consumer `meld
  --root`/`--flat-skills` flag, suppresses the manifest and runs convention
  discovery instead (with a note), so `--root` is no longer a silent no-op on a
  manifest source (MKT-15).

## [0.11.0] - 2026-07-01

### Added

- Global `--verbose` (`-v`) flag, accepted before or after the verb like
  `--json`/`--yes`/`--ascii`. It enables extra advisory output and does not
  affect the color/Unicode capability gate (CLI-162).

### Changed

- The unguarded-reference warning emitted during `meld` (when a prefix is in
  effect) is now shown only under `--verbose`; the default meld is silent
  (CLI-14, NS-20, NS-22).

## [0.10.0] - 2026-07-01

### Added

- `init-source --marketplace` scaffolds a `.claude-plugin/marketplace.json`
  (via a new `scaffold` module); `--flat-skills` sets `flat-skills = true` in
  `mind.toml` and, combined with `--marketplace`, populates the plugin `skills`
  array from flat-skill discovery. Plugin-name precedence is `--namespace` >
  `[source].prefix` > directory name (INIT-10, INIT-11, INIT-12).
- Cross-source collision detection at `meld` for skills, rules, and tools: when
  a melded source would install an item that collides with an existing one, the
  non-interactive path errors with `SkillCollision` and suggests `--namespace
  <repo-name>`, and an interactive TTY prompts for a prefix (NS-43, NS-44,
  NS-45).
- `config lobes add`/`detect` backfills already-installed items into a
  newly-added lobe: `--yes` backfills automatically, an interactive TTY prompts,
  and a non-interactive run prints a note pointing at `introspect --fix`
  (HARN-7).
- `introspect --fix` repairs missing lobe coverage, creating links for items not
  yet linked into a configured lobe and updating the manifest (HARN-8).

### Changed

- The gemini and antigravity harness lobes are unified to `~/.gemini/config`,
  the skill directory both Gemini CLI and Antigravity read. The `gemini` preset
  now targets `.gemini/config` with `kinds = [skill]` (was `.gemini` with
  `[skill, agent]`); the redundant `antigravity` and `antigravity-cli` presets
  are removed (HARN-4, HARN-5).
- The `[discover].sources` entry key `as` is renamed `namespace` (`as` remains a
  backwards-compatible parse alias). `dump` emits `namespace`, `review` advises
  migrating, and `recall --sources` displays `namespace:<prefix>` instead of
  `as:<prefix>` (DSC-78).
- A `[discover].sources` entry whose clone fails for a non-auth reason (network
  error, not-found) now warns and skips rather than failing the whole meld; the
  primary source and successfully-cloned nested sources stay registered, and the
  skipped entry is recorded with `reason="clone_failure"`. The same skip applies
  during `sync` re-walk. The one hard-fail case is a pure curator (no items of
  its own) whose nested sources all fail, which errors with
  `CuratorAllNestedFailed` (DSC-79, DSC-80).

### Fixed

- Adding the first explicit lobe to an empty lobes config via `config lobes
  add`/`detect` now prepends `claude_home` to the saved list. Previously the
  implicit `~/.claude` default was silently dropped from `agent_homes()`, so new
  installs stopped reaching Claude and `introspect --fix` could not see the
  Claude home as a coverage target (HARN-9).
- In-repo marketplace entries with `source: "./"` no longer drop all but the
  first plugin; each plugin is scanned as its own catalog root. Plugin repos
  used as nested `[discover].sources` entries inherit the plugin `name` as their
  default namespace, and marketplace-as-nested-source preserves per-plugin
  namespacing (MKT-12, MKT-13, MKT-14).

## [0.9.0] - 2026-07-01

### Added

- Consume Claude Code plugin manifests as a discovery source. A melded repo with
  a `.claude-plugin/plugin.json` (a single plugin) or `.claude-plugin/marketplace.json`
  (a catalog) has its skills and agents mapped to `mind` items and installed
  through the usual store-and-symlink path; `mind` never writes Claude's plugin
  cache or `settings.json`. The plugin `name` is the default namespace prefix
  (agents stay bare per NS-40); unsupported components (`commands`, `hooks`,
  `.mcp.json`, ...) report a skipped count on meld. A marketplace is consumed as a
  curated super-source, one sub-source per listed plugin, in-repo or external.
  Manifests are held to the same path-safety and strict-parse guards as
  `mind.toml`, and `recall --sources` labels a source's manifest origin
  (`claude-plugin` / `claude-marketplace`) (MKT-1..11).
- `upgrade` accepts a glob in place of an exact item ref, mirroring `forget`; the
  kind prefix and source qualifier compose (`upgrade 'jk:*'`, `upgrade
  'skill:*'`, `upgrade 'owner/repo#*'`). A glob (or exact ref) that matches no
  installed item reports up-to-date rather than erroring (CLI-65).

### Changed

- The namespace separator is `:` instead of `-`: a prefixed item installs as
  `<prefix>:<name>`. `upgrade` migrates already-installed items from the old
  `<prefix>-<name>` form in place, without a namespace change.
- `meld --as` is renamed `--namespace` (short `-n`); `--as` stays as a deprecated
  alias. A source's namespace is locked once any of its items are installed:
  changing it requires forgetting those items first, rather than an in-place
  rename of installed items (NS-30, CLI-161).
- Agents are no longer namespaced by a source prefix. An agent links into each
  lobe under its bare frontmatter `name` (the harness keys agents by that name,
  not the filename), so a prefix reaches only its store path and manifest key.
  Two sources shipping a same-named agent now collide: `learn` refuses with an
  `AgentCollision` error and `meld` emits an advisory warning (NS-40, NS-41,
  NS-42).

## [0.8.0] - 2026-06-28

### Added

- A `[discover].sources` entry may carry `on-auth-failure`, an inline table with
  a required `action` (`"error"` or `"skip"`) and an optional `message`, to
  declare how a nested source's clone failure is handled when it is caused by an
  authentication failure. `"skip"` warns and continues, leaving the source
  unregistered; `"error"` exits non-zero with the standardized message. Auth
  failure is detected from git stderr credential-denial patterns; the same
  handling applies during `sync`, which re-walks `[discover].sources`. Without
  the directive an auth failure stays a generic git error. The policy governs
  only the entry's own clone; auth failures from transitive descendants
  propagate as hard errors (DSC-68, DSC-69, DSC-70).

### Changed

- When forgetting a single installed item that other installed items depend on,
  the TUI surfaces the dependent keys in the confirmation description before the
  user confirms, mirroring the CLI's DEP-60 warning (TUI-52).
- `strip_ansi` now uses the `strip-ansi-escapes` crate instead of a hand-rolled
  parser, and additionally drops bidi-override and separator control characters,
  hardening display of curator-controlled content against terminal injection.

## [0.7.0] - 2026-06-27

### Added

- `absorb <ref>` claims an unmanaged lobe item (a hand-written skill/agent/rule)
  into a version-controlled source: it moves the item out of the lobe, commits
  it, melds the source if needed, and learns it as a managed item. The
  destination resolves from `--to`, then `MIND_ABSORB_TO`, then the `absorb_to`
  config key, and falls back to a built-in `~/.mind/personal` (git-init on
  demand). The inverse of `forget --unmanaged`.
- `dump` writes a super-source `mind.toml` reproducing the current melded and
  installed state: each source is referenced by spec, pinned to its recorded
  commit, and stamped with an install directive (`install = true`/`false` or
  `install_items = [...]` for a subset). `--whole-sources` emits every source as
  `install = true`.
- `forget --unmanaged` scopes `forget` to unmanaged lobe items: a glob removes
  every match, an exact `kind:name` removes one, and no ref removes all
  unmanaged across lobes. Managed items are never matched.
- `requires:` frontmatter key declares explicit intra-source dependencies
  (whitespace-separated `kind:name`/bare names), unioned with the `{{ns:}}`
  derived edges. Unlike a token, it is metadata and is not rewritten into the
  item body.
- A dependency graph over installed items, surfaced across the verbs: `forget`
  warns when removal breaks a dependent's reference (no cascade); `recall --tree`
  renders the installed items as a dependency forest and `recall <item> --tree`
  scopes to one subtree; the non-interactive `probe` listing nests each item's
  transitive dependencies, with `probe --json` adding a flat `dependencies`
  adjacency field; the TUI expands an item to its dependency subtree and jumps to
  a dependency's canonical line on Enter.
- `recall --tree --json` emits the installed dependency forest as nested JSON
  (`{"key": ..., "dependencies": [...]}`, cycle back-edges as `{"key": ...,
  "cycle": true}`).
- A `[discover].sources` entry may set `install_items = ["kind:name", ...]` to
  install only a named subset of a nested source's items.
- A `[discover].sources` entry may carry `follow-branch`, `roots`, and
  `[[discover.sources.hooks]]` to support an un-onboarded nested source without
  forking it. The curator-supplied values apply only when the nested source
  ships no `mind.toml` of its own.
- Documentation pages for the interactive TUI, managed policy, tooling (the
  `tool` kind and path tokens), namespacing, dependencies, unmanaged items, and
  `init-source`, plus the global flags, the color/Unicode gate, exit-status
  semantics, the on-disk layout, and troubleshooting.

### Changed

- `recall` marks an installed-but-out-of-date item with a distinct left-edge
  marker (`↑` in yellow, ASCII `^`) instead of the installed `✓`/`+`, so the
  stale state is visible from the marker alone.
- A nested `[discover].sources` pin directive (`follow-branch`, `pin-tag`, or
  `pin-ref`) is authoritative: it overrides the nested source's own `[source]`
  pin, ranking just below a consumer meld flag.
- `absorb` is transactional: a commit, meld, or learn failure restores the
  original lobe entry and leaves the manifest unchanged. `absorb` and `forget`
  refuse a destructive confirmation in `--json` mode without `--yes` rather than
  proceeding silently.

### Security

- Pin and ref values are validated at parse time: a value beginning with `-` (or
  containing whitespace, `..`, or control characters) is rejected, and `git
  fetch` invocations use a `--` terminator. This prevents an untrusted cloned
  `mind.toml` pin or a `--follow-branch`/`--pin-tag`/`--pin-ref` flag from
  injecting git options.

## [0.6.2] - 2026-06-26

### Added

- A published documentation site at <https://jaemk.github.io/mind/>, with a guide
  (install, quickstart, commands, configuration, install hooks, troubleshooting),
  authoring docs, and an examples page mapping each consumer and maintainer use
  case to a runnable example.
- Example sources for the `tool` kind and path tokens, source lifecycle hooks,
  `[source].roots` subtree discovery, an authoritative `[[items]]` inventory, and
  a `[discover].sources` super-source, each verified by a test.
- The crate publishes to crates.io on release (`cargo install mind-cli` installs
  the `mind` binary), and carries `repository`, `homepage`, and `documentation`
  metadata.

### Changed

- The README is a concise landing page; the documentation site is the primary
  reference.

## [0.6.1] - 2026-06-25

### Changed

- Release tooling only: the GitHub release is created with the GitHub CLI and its
  notes are taken from this changelog. No change to the `mind` binary.

## [0.6.0] - 2026-06-25

### Added

- Item-level lifecycle hooks: an item may declare `[[items.hooks]]` (with `run`,
  `name`, `optional`, and `event` = `install`/`uninstall`), the same shape as a
  source's `[[hooks]]`. The scalar `install`/`uninstall` fields remain as
  shorthand. Item install hooks run after the source install hook and item
  uninstall hooks run before the source uninstall hook, so teardown is the
  reverse of install.
- `unmeld` accepts a glob or partial source name and removes every matching
  source, mirroring the glob selection in `learn`/`forget` (e.g.
  `unmeld '*agents'`).
- `probe` and `recall` accept a glob for `--source`.
- `-n` as a short form of `probe --no-tui`.

### Changed

- `recall` and the `probe` listing mark an installed item out of date exactly
  when `mind upgrade` would act on it: its source content changed, or its
  effective (namespaced) name changed. A source commit that advances without
  changing an item's content or name no longer marks it, and a hash failure now
  flags the item rather than reporting it up to date. The recall status view
  shows a renamed item as out of date instead of as removed upstream.
- `[source].install` is deprecated in favor of `[[hooks]]`. `mind review`
  reports the deprecated field and `init-source` scaffolds only `[[hooks]]`.
- `init-source` flags a bare sibling reference only when an effective prefix is
  in force; `review`'s hardcoded-path and bare-tool advisories note that a
  location populated by an install hook is safe.
- A malformed glob selector reports an invalid-pattern error instead of a
  no-source-found error.
- Renamed the crate package to `mind-cli`; the installed binary stays `mind`.
  Updated dependencies (`toml` 1, `ratatui` 0.30, `crossterm` 0.29, `dirs` 6,
  `clap_mangen` 0.3).

## [0.5.2] - 2026-06-25

### Added

- The frontmatter reader interprets folded (`>`, `>-`, `>+`) and literal (`|`,
  `|-`, `|+`) block scalars, so a multi-line `description:` renders in
  `recall`/`probe` instead of being dropped.

### Changed

- `recall` and the `probe` listing mark an installed item out of date when its
  current source content differs from the installed copy, not only when the
  source commit advanced. This surfaces drift for a melded local directory and a
  source checkout edited in place.

## [0.5.1] - 2026-06-25

### Fixed

- A `$MIND_POLICY_FILE` naming a file that does not exist no longer hard-errors
  every command with a not-found error; a missing env-pointed policy file is now
  treated as no policy (unmanaged), mirroring the system-path existence check.

## [0.5.0] - 2026-06-25

### Added

- A `[discover].sources` entry in a super-source's `mind.toml` may set
  `install = true` to recommend a nested source for install: melding the
  super-source offers that source's items for install (the same preview-and-prompt
  as the top-level source), instead of leaving them only registered and available.
- The interactive browser keeps the highlighted row within the middle two-thirds
  of the list, scrolling before it reaches the top or bottom edge.

### Changed

- `meld --install-super-sources` is renamed `meld --recursive` (`-r`). It installs
  every nested source in the curated chain, now beyond the per-source
  `install = true` defaults.
- In the interactive browser, Enter opens a details dialog for the focused source
  or item listing its valid actions (Install/Forget, or install-all/uninstall-all/
  unmeld for a source) instead of toggling expansion; expansion moves to Space and
  the Left/Right arrows.

## [0.4.1] - 2026-06-25

### Added

- `tool` item kind: a store-only installable that other items reference instead of
  linking into an agent home, with path-reference tokens (`{{self}}`,
  `{{tools:name}}`, `{{path:ref}}`) expanded at install like `{{ns:}}`, and an
  optional per-item `build` hook for compiled tooling. Path tokens render the store
  root with a leading `~` when it lies under the home directory.
- Per-item install/uninstall hooks: an item declares `install`/`uninstall` shell
  commands (in `mind.toml` `[[items]]` or a tool's `TOOL.md`) that run on install
  and removal, gated by a disclosed safety prompt;
  `--dangerously-skip-install-hook-check` runs them unattended.
- Lifecycle hooks: multiple named `[[hooks]]`, optional hooks, and uninstall hooks
  that run at `unmeld`. Local source repos can be melded by filesystem path.
- Unmanaged lobe items: skills, agents, and rules present in an agent home that
  mind did not install are listed in `recall`/`probe` and removable via `forget`
  with a distinct not-managed-by-mind warning, including an "Unmanaged" group in
  the interactive browser.
- Curated super-sources: a source's `[discover].sources` registers a chain of
  other sources; `meld --install-super-sources` installs their items, a post-meld
  hint points to `probe`, and `sync` re-walks the chain to pick up newly listed
  nested sources.
- `review` flags path-token and tooling issues (unresolved tokens, hardcoded
  install paths, bare tool references, misplaced `{{ns:}}`, and helpers duplicated
  across items), and `--fix` rewrites the confidently-mappable ones; `init-source`
  reports the duplicate-tooling advisories too.
- `learn --all` installs every item of a source (sugar for `<source>#*`).
- Global `--json`, `--yes`, and `--ascii` flags, with color and Unicode glyph
  output gated on terminal capability and an ASCII fallback.
- `status` as an alias for `recall`.
- An mdBook documentation site (`make docs` builds and serves it locally).
- A multi-item `forget` confirms before removing.

### Changed

- `recall` with no argument is a status view of every melded source with its items
  and per-item install state; `recall --sources` narrows to the source list.
- `unmeld` uninstalls the source's installed items by default; `--unlink-only`
  keeps them.
- The `upgrade` "apply these upgrades?" prompt defaults to yes (a bare Enter
  applies; EOF still declines).
- `review`'s duplicate-tooling and own-resource advisories are non-prescriptive:
  sharing a helper as a `tool` and keeping the per-item copy are presented as
  equally valid, and a hardcoded own-resource path is noted to work but assume a
  fixed install location.

## [0.3.1] - 2026-06-22

### Fixed

- `meld --as <prefix>` on an already-melded source was ignored, leaving its items
  at their plain names. A re-meld with `--as` now updates the source's prefix and
  renames its installed items (and re-expands intra-source `{{ns:}}` references) to
  the new effective names; `--as ''` removes the prefix.

## [0.3.0] - 2026-06-22

### Added

- `learn --force` (`-f`) and `meld --force` overwrite a link target that already
  exists and is not managed by mind (a user's file, directory, or foreign link).
  Without `--force`, hitting such a conflict prompts on a TTY to overwrite that
  target and otherwise refuses, as before. The overwrite stays transactional:
  it is decided before staging, so a refusal changes nothing.

## [0.2.0] - 2026-06-22

### Added

- `meld` installs the source's items by default: it previews them and prompts,
  installing the whole source (the interactive form of `learn '<source>#*'`).
  `--link-only` registers without installing; `--yes` installs without
  prompting. Re-melding an already-melded source installs any missing items, or
  prints each item's install state and the commit it was installed from.
- `meld` with no repo argument melds the current directory, so running it inside
  a source repo registers and installs that source.
- `init-source`: a maintainer command that scaffolds a `mind.toml`, reports the
  references among a source's items, and (with `--template`) rewrites bare
  sibling references into `{{ns:}}` tokens so the source stays resolvable under a
  prefix.
- Namespacing: a source `prefix`, `{{ns:}}` reference tokens that expand to the
  effective (prefixed) name on install, and an unguarded-reference warning. When
  a source declares `[source].prefix`, an interactive `meld` previews the
  resulting names and asks whether to use that prefix, a different one, or none.
- Install hooks: a source declares `[source].install` in `mind.toml`, or a user
  supplies `meld --install-hook <cmd>`, to build the tooling its items rely on.
  Because the hook is arbitrary code, `mind` discloses it and prompts with three
  choices (run / skip but still install / abort). A non-TTY run skips it;
  `--dangerously-skip-install-hook-check` runs it unattended. `upgrade` (and
  `sync --upgrade`) re-run a hook when the source advances, and `mind review`
  surfaces a declared hook before melding.
- `evolve` updates the `mind` binary itself in place, resolving the same release
  artifact as the install script (no external crate). `--check` reports whether
  an update is available without changing anything; `--version <v>` targets an
  exact release.
- Enterprise managed policy: an admin-controlled file at a fixed system path
  restricts a client to a trusted-source allowlist, can require pinned sources,
  provisions an auto-meld base set, and locks the agent homes. Validate one with
  `mind review --policy <path>`. A worked example ships in `examples/policy/`.
- Within-source dependency resolution: selecting a subset of a source's items
  with `learn` also pulls in the source siblings those items reference (the
  `{{ns:}}` closure), printing a dependency tree and installing in dependency
  order. `--dry-run` previews it; `--yes` skips the prompt.
- Interactive TUI: `probe` with no flags opens a browser (Installed/Available
  tree, search, item preview) with full parity to the CLI verbs (install,
  remove, meld, unmeld, sync, upgrade). Installing on a source or group installs
  everything under it without naming each item. It is responsive to the terminal
  size with Unicode styling, and a double Ctrl-C force-exits from any mode. Falls
  back to the listing when piped or with `--no-tui`/`--json`.
- `review` validates a source for publishing (its `mind.toml`, item kinds,
  `{{ns:}}` references, and pin directive) without installing anything; with no
  target it validates the current directory. `review` and `init-source` share
  one finding-output format.
- SSH remotes: meld a `git@host:owner/repo` spec, or set `ssh = true` in the
  config so the `owner/repo` shorthand clones over SSH.
- Version pinning: `meld --follow-branch`/`--pin-tag`/`--pin-ref` and a
  `[source]` pin directive, recorded per source and honored by `sync`.
- Scan roots for monorepo/subtree sources: `[source].roots` and a repeatable
  `meld --root <dir>`.
- Curated super-source: `[discover].sources` melds nested sources recursively;
  `[discover]` supports per-kind include/exclude globs.
- Multiple agent homes ("lobes"): `config show` and `config lobes add/list/remove`;
  `learn` links into every configured home.
- `--json` output for `recall`, `probe`, and `introspect`; shell completions
  (`mind completions <shell>`) and a man page (`mind man`).
- `curl | sh` install script (with explicit https) and a Homebrew tap.
- Concurrency safety: a global advisory lock (`fd-lock`) and atomic registry and
  config writes via `Paths::atomic_write`.
- Smaller additions: `learn` glob selection and `--dry-run`, `forget` glob,
  `unmeld --forget`, `introspect --fix`, `sync --upgrade`, `probe`/`recall`
  `--kind`/`--source` filters, `probe` matching description text,
  `min-mind-version` enforcement, partial-`learn` persistence, and the
  `unlearn`/`detach` aliases.

### Changed

- Renamed the item-upgrade verb `evolve` to `upgrade` (and the `sync --evolve`
  flag to `sync --upgrade`), freeing `evolve` for binary self-update.
- Re-melding an already-melded source is no longer an error: it installs missing
  items or reports the source's item status instead.

### Fixed

- `evolve` detected `curl`/`wget` by spawning `command -v`, a shell builtin with
  no executable, so it always reported "need curl or wget on PATH" even with curl
  installed. The check now runs in a shell.

## [0.1.0] - 2026-06-17

### Added

- Initial release: the core verbs (`meld`, `unmeld`, `learn`, `forget`, `sync`,
  `evolve`, `recall`, `probe`, `introspect`), convention and `mind.toml`
  discovery, frontmatter descriptions, transactional install/upgrade/uninstall
  with a file registry, and a tag-driven release pipeline with a Homebrew tap.

[Unreleased]: https://github.com/jaemk/mind/compare/v0.61.0...HEAD
[0.61.0]: https://github.com/jaemk/mind/compare/v0.60.0...v0.61.0
[0.60.0]: https://github.com/jaemk/mind/compare/v0.59.0...v0.60.0
[0.59.0]: https://github.com/jaemk/mind/compare/v0.58.0...v0.59.0
[0.58.0]: https://github.com/jaemk/mind/compare/v0.57.0...v0.58.0
[0.57.0]: https://github.com/jaemk/mind/compare/v0.56.0...v0.57.0
[0.56.0]: https://github.com/jaemk/mind/compare/v0.55.3...v0.56.0
[0.55.3]: https://github.com/jaemk/mind/compare/v0.55.2...v0.55.3
[0.55.2]: https://github.com/jaemk/mind/compare/v0.55.1...v0.55.2
[0.55.1]: https://github.com/jaemk/mind/compare/v0.55.0...v0.55.1
[0.55.0]: https://github.com/jaemk/mind/compare/v0.54.0...v0.55.0
[0.54.0]: https://github.com/jaemk/mind/compare/v0.53.1...v0.54.0
[0.53.1]: https://github.com/jaemk/mind/compare/v0.53.0...v0.53.1
[0.53.0]: https://github.com/jaemk/mind/compare/v0.52.0...v0.53.0
[0.52.0]: https://github.com/jaemk/mind/compare/v0.51.0...v0.52.0
[0.51.0]: https://github.com/jaemk/mind/compare/v0.50.0...v0.51.0
[0.50.0]: https://github.com/jaemk/mind/compare/v0.49.0...v0.50.0
[0.49.0]: https://github.com/jaemk/mind/compare/v0.48.0...v0.49.0
[0.48.0]: https://github.com/jaemk/mind/compare/v0.47.0...v0.48.0
[0.47.0]: https://github.com/jaemk/mind/compare/v0.46.0...v0.47.0
[0.46.0]: https://github.com/jaemk/mind/compare/v0.45.0...v0.46.0
[0.45.0]: https://github.com/jaemk/mind/compare/v0.44.0...v0.45.0
[0.44.0]: https://github.com/jaemk/mind/compare/v0.43.0...v0.44.0
[0.43.0]: https://github.com/jaemk/mind/compare/v0.42.0...v0.43.0
[0.42.0]: https://github.com/jaemk/mind/compare/v0.41.0...v0.42.0
[0.41.0]: https://github.com/jaemk/mind/compare/v0.40.0...v0.41.0
[0.40.0]: https://github.com/jaemk/mind/compare/v0.39.1...v0.40.0
[0.39.1]: https://github.com/jaemk/mind/compare/v0.39.0...v0.39.1
[0.39.0]: https://github.com/jaemk/mind/compare/v0.38.0...v0.39.0
[0.38.0]: https://github.com/jaemk/mind/compare/v0.37.0...v0.38.0
[0.37.0]: https://github.com/jaemk/mind/compare/v0.36.1...v0.37.0
[0.36.1]: https://github.com/jaemk/mind/compare/v0.36.0...v0.36.1
[0.36.0]: https://github.com/jaemk/mind/compare/v0.35.1...v0.36.0
[0.35.1]: https://github.com/jaemk/mind/compare/v0.35.0...v0.35.1
[0.35.0]: https://github.com/jaemk/mind/compare/v0.34.0...v0.35.0
[0.34.0]: https://github.com/jaemk/mind/compare/v0.33.0...v0.34.0
[0.33.0]: https://github.com/jaemk/mind/compare/v0.32.1...v0.33.0
[0.32.1]: https://github.com/jaemk/mind/compare/v0.32.0...v0.32.1
[0.32.0]: https://github.com/jaemk/mind/compare/v0.31.0...v0.32.0
[0.31.0]: https://github.com/jaemk/mind/compare/v0.30.1...v0.31.0
[0.30.1]: https://github.com/jaemk/mind/compare/v0.30.0...v0.30.1
[0.30.0]: https://github.com/jaemk/mind/compare/v0.29.0...v0.30.0
[0.29.0]: https://github.com/jaemk/mind/compare/v0.28.1...v0.29.0
[0.28.1]: https://github.com/jaemk/mind/compare/v0.28.0...v0.28.1
[0.28.0]: https://github.com/jaemk/mind/compare/v0.27.1...v0.28.0
[0.27.1]: https://github.com/jaemk/mind/compare/v0.27.0...v0.27.1
[0.27.0]: https://github.com/jaemk/mind/compare/v0.26.1...v0.27.0
[0.26.1]: https://github.com/jaemk/mind/compare/v0.26.0...v0.26.1
[0.26.0]: https://github.com/jaemk/mind/compare/v0.25.0...v0.26.0
[0.25.0]: https://github.com/jaemk/mind/compare/v0.24.0...v0.25.0
[0.24.0]: https://github.com/jaemk/mind/compare/v0.23.0...v0.24.0
[0.23.0]: https://github.com/jaemk/mind/compare/v0.22.0...v0.23.0
[0.22.0]: https://github.com/jaemk/mind/compare/v0.21.0...v0.22.0
[0.21.0]: https://github.com/jaemk/mind/compare/v0.20.0...v0.21.0
[0.20.0]: https://github.com/jaemk/mind/compare/v0.19.0...v0.20.0
[0.19.0]: https://github.com/jaemk/mind/compare/v0.18.0...v0.19.0
[0.18.0]: https://github.com/jaemk/mind/compare/v0.17.0...v0.18.0
[0.17.0]: https://github.com/jaemk/mind/compare/v0.16.0...v0.17.0
[0.16.0]: https://github.com/jaemk/mind/compare/v0.15.0...v0.16.0
[0.15.0]: https://github.com/jaemk/mind/compare/v0.14.0...v0.15.0
[0.14.0]: https://github.com/jaemk/mind/compare/v0.13.0...v0.14.0
[0.13.0]: https://github.com/jaemk/mind/compare/v0.12.0...v0.13.0
[0.12.0]: https://github.com/jaemk/mind/compare/v0.11.0...v0.12.0
[0.11.0]: https://github.com/jaemk/mind/compare/v0.10.0...v0.11.0
[0.10.0]: https://github.com/jaemk/mind/compare/v0.9.0...v0.10.0
[0.9.0]: https://github.com/jaemk/mind/compare/v0.8.0...v0.9.0
[0.8.0]: https://github.com/jaemk/mind/compare/v0.7.0...v0.8.0
[0.7.0]: https://github.com/jaemk/mind/compare/v0.6.2...v0.7.0
[0.6.2]: https://github.com/jaemk/mind/compare/v0.6.1...v0.6.2
[0.6.1]: https://github.com/jaemk/mind/compare/v0.6.0...v0.6.1
[0.6.0]: https://github.com/jaemk/mind/compare/v0.5.2...v0.6.0
[0.5.2]: https://github.com/jaemk/mind/compare/v0.5.1...v0.5.2
[0.5.1]: https://github.com/jaemk/mind/compare/v0.5.0...v0.5.1
[0.5.0]: https://github.com/jaemk/mind/compare/v0.4.1...v0.5.0
[0.4.1]: https://github.com/jaemk/mind/compare/v0.3.1...v0.4.1
[0.3.1]: https://github.com/jaemk/mind/compare/v0.3.0...v0.3.1
[0.3.0]: https://github.com/jaemk/mind/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/jaemk/mind/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/jaemk/mind/releases/tag/v0.1.0
