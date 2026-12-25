# Hooks example

A source repo that declares `[[hooks]]` in `mind.toml`, so `mind` builds the
tooling its skill relies on at meld, migrates it at upgrade, and tears it down
at unmeld.

## What it shows

* Source-level lifecycle hooks: `event = "install"` hooks run on `meld`,
  `event = "uninstall"` hooks run on `unmeld`, and `event = "update"` hooks run
  on `mind upgrade` once the source has already been melded and moves to a new
  commit -- never at `meld` (HOOK-120, HOOK-121). A source declaring an update
  hook has it supersede the install hooks at `upgrade`; a source with no update
  hook keeps re-running its install hooks as before (HOOK-122).
* The disclosure-and-prompt safety model: before any hook runs, `mind` lists it
  in the meld's plan with its command and asks the user to approve it. A source
  can run arbitrary code, so nothing executes without consent.
* Optional vs required: when hooks are reviewed one at a time (`r` at the
  plan), a required hook prompts run/skip/abort (declining can abort the meld);
  an optional hook (`optional = true`) prompts run/skip only, so declining never
  blocks the meld.
* Non-TTY behavior: with no terminal to prompt on, hooks are skipped rather than
  run blind, unless you pass `--accept-hooks` to run them
  unattended.

Convention discovery stays on: there is no `[[items]]` or `[discover]`, so the
skill is found by convention at `skills/probe/SKILL.md`.

## Layout

```
mind.toml                 [source] description + four [[hooks]] (convention scanning stays on)
bin/build.sh              install hook: writes marker files (the helper tooling)
bin/clean.sh              uninstall hook: removes those marker files
bin/migrate.sh            update hook: writes a migration marker file
skills/probe/SKILL.md     convention skill that relies on the tooling the install hook builds
```

`mind.toml` declares a required install hook (`bash ./bin/build.sh`), an optional
install hook (`bash ./bin/build.sh --cache`), an uninstall hook
(`bash ./bin/clean.sh`), and an update hook (`bash ./bin/migrate.sh`). Each
`run` points at a real shipped script, so an approving user succeeds.

## Try it

This directory is part of the `mind` repo, not its own git repo, so copy it out
and init a repo before melding:

```
cp -r examples/hooks /tmp/hooks-demo
cd /tmp/hooks-demo && git init -q && git add -A && git commit -qm init
```

Run `mind review /tmp/hooks-demo` to see the declared hooks before melding.

When you meld interactively, `mind` lists every hook in one plan with the items
it will install and asks once (`[Y/s/r/n]`: run all, skip all, review each, or
cancel). Choosing `r` prompts each hook on its own. For each required hook you
will then see:

```
====== hook: build helper tooling ======
  Hook:      build helper tooling (required)
  Event:     install
  Source:    local/tmp/hooks-demo
  Pin:       default branch
  Commit:    <commit>
  Clone:     /tmp/hooks-demo
  Command:   bash ./bin/build.sh

  WARNING: this executes arbitrary code from the source with your privileges.
  [Y] run the hook   [n] skip it   [a] abort - install nothing
Run this hook? [Y/n/a] (default Y):
```

An optional hook (`warm an optional cache`) shows `[Y/n]` with no abort option,
since skipping it never blocks the meld.

```
# Interactive: one plan, then (on `r`) a prompt for each hook in turn.
mind meld /tmp/hooks-demo

# Unattended (e.g. CI / non-TTY): run the install hooks without prompting.
mind meld /tmp/hooks-demo --accept-hooks
```

After the install hooks run, confirm they executed by checking the marker files:

```
ls /tmp/hooks-demo/bin/.built
ls /tmp/hooks-demo/bin/.cache
```

Both files are created by `bin/build.sh` (`.cache` only when the optional hook
ran). If a marker is absent, that hook was skipped.

To tear down:

```
mind forget skill:probe
mind unmeld hooks-demo
rm -rf /tmp/hooks-demo
```

`mind unmeld hooks-demo` runs the uninstall hook (`bash ./bin/clean.sh`), which
removes both marker files before the clone and registry entry are dropped.

### Update hook

The update hook is a third, distinct event. `mind hooks list hooks-demo` lists
it alongside the install and uninstall hooks with its own `[update]` tag, but
melding this repo never runs it (HOOK-121):

```
mind meld /tmp/hooks-demo
ls /tmp/hooks-demo/bin/.migrated   # not created by meld
```

It runs only on `mind upgrade`, once the source has moved to a new commit,
and it replaces the install-hook re-run rather than running alongside it
(HOOK-122):

```
cd /tmp/hooks-demo && git commit -qm "new commit" --allow-empty && cd -
mind upgrade
ls /tmp/hooks-demo/bin/.migrated   # created by the update hook
```

## Verified

`tests/cli/hooks.rs::example_hooks_lists_declared_hooks` melds this directory and
asserts the declared hooks, so the example stays correct as the code changes.
`tests/cli/examples_commands.rs` melds it and asserts the update hook is
listed by `hooks list` and does not run at `meld`.

## See also

`../../spec/install-hooks.md` - normative rules for the hook feature. IDs
demonstrated here: HOOK-20 (disclosure header and prompt), HOOK-21 (skip
behavior), HOOK-22 (non-TTY skips hooks), HOOK-23
(`--accept-hooks`), HOOK-50 (`[[hooks]]` array),
HOOK-51 (hook fields: `run`, `name`, `optional`, `event`), HOOK-52 (optional
two-way `[Y/n]` prompt), HOOK-54 (uninstall hooks at `unmeld`), HOOK-120
(the `update` event), HOOK-121 (update hooks run at `upgrade`, never at
`meld`), HOOK-122 (update hooks supersede the install re-run), HOOK-123
(update as the escape from idempotence).
