# Scripts and CI

Every verb runs without a terminal. This page covers prompts, hooks, JSON
output, and exit codes for scripts and CI jobs.

```
mind meld git@github.example.com:platform/agent-config --yes
mind recall --json
```

## Prompts

Pass `--yes` (`-y`) to answer every confirmation. Without it, a command that
would ask on a terminal fails (`confirmation-required` under `--json`) when
stdin is not a terminal, rather than hanging.

`meld` needs `--yes` to install, or `--register-only` to register the source
and install nothing. With neither, a new source is not registered.

`--yes` does not suppress the notice that names every source a multi-source
`upgrade` or `sync --upgrade` will run hooks for.

## Hooks

Install, update, uninstall, build, and items hooks are skipped without a
terminal, with a note. `--accept-hooks` runs them unattended on every verb that
runs hooks (`meld`, `learn`, `forget`, `prune`, `unmeld`, `upgrade`, `sync
--upgrade`, `curate`, `hooks run`). Bare, it accepts every hook; with a list,
only those events:

```sh
mind upgrade --yes --accept-hooks                   # every hook
mind upgrade --yes --accept-hooks=install,update    # not build hooks
mind forget scan --accept-hooks=uninstall
```

The events are `install`, `update`, `uninstall`, `build`, and `items`. Any hook
whose event is not listed is skipped as usual. This runs code from the source
without asking, so use it only for sources you trust. See
[Run setup with hooks](install-hooks.md).

On managed machines an administrator can accept or forbid a source's hooks, and
turn `--accept-hooks` off, in the [managed policy](policy.md#hooks).

Under `--json`, a run that considered any hook adds a `hooks` array to its
document, one result per hook in the order they were considered. A failed run
adds it to the error envelope, with the failing hook last:

```json
{"schema": 1, "error": {"kind": "hook-failed", "message": "..."},
 "hooks": [{"at": "2026-10-28T14:03:09Z", "run": "20261028T140301Z-4242",
            "verb": "meld", "event": "install", "label": "setup",
            "source": "github.com/owner/repo", "command": "make setup",
            "commit": "<sha>", "outcome": "failed", "exit_code": 2,
            "signal": null, "duration_ms": 840, "log": null}]}
```

`outcome` is `ok`, `failed`, `skipped`, `declined`, `aborted`, `forbidden`, or
`interrupted`. An item hook also carries `item` (`kind:name`), and a
consumer's `--install-hook` or `--uninstall-hook` override carries
`replaced`, the declared commands it ran in place of. `exit_code`, `signal`,
and `duration_ms` are `null` for a hook that did not run. Pass `--hook-log` to
save each hook's output; `log` then names the file. The same records are kept
in `~/.mind/hooks/history.jsonl` for `mind hooks history`. See
[Hook results and logs](install-hooks.md#hook-results-and-logs).

A run that stops on a failed hook exits 3, and one stopped by a Ctrl-C during a
hook exits 130, so a script can tell them from other errors without `--json`.

To keep logs only for hooks that fail, which suits CI:

```sh
mind upgrade --yes --accept-hooks --hook-log-keep failed
mind hooks history --since 1d --failed --show
```

## JSON output

`--json` is a global flag, accepted before or after the verb. Every verb answers
it with exactly one JSON document on stdout, except:

- `dump`, which always writes TOML.
- `completions` and `man`, which print a script or a roff page.
- `init-source`, which has no result document.

Every document is an object with `"schema": 1`. The number changes only when a
field is removed or changes meaning. New fields can appear without a change, so
ignore the ones you do not know. The words a script compares (`action`,
`outcome`, `reason`, and `kind` values) are hyphenated, e.g. `up-to-date`; field
names use underscores.

Shapes:

- `recall` (also with `--sources` or `--tree`) and `probe`:
  `{"schema": 1, "items": [...]}`. For plain `recall`, each entry is a source
  with its own `items`. An installed item that `upgrade` would change has
  `"outdated": true`, and `installed_as` with the `kind:name` to give to
  `forget` when that is not its new name. A source with `"melded": false` groups the items that
  `unmeld --keep-items` left installed, and its `url` is null. One that could
  not be scanned (e.g. its `mind.toml` does not parse) carries
  `"error": {"kind": "...", "message": "..."}` and lists only its installed
  items. `probe` and `recall --tree` put those in a top-level `errors` array,
  each with its `source`. The exit status is still 0.
- `recall <item>`: the item's fields beside `schema`. With `--tree`:
  `{"schema": 1, "key": "<kind:name>", "dependencies": [...]}`.
- `config show`, `config lobes list`, and `config lobes detect`: the settings or
  lobes beside `schema`. A lobe is an object with its `path` and `kinds`, null
  for all kinds. (`policy_lobes` is a list of paths.)
- `evolve`: `{"schema": 1, "action": "evolve", "target": "<version>",
  "target_triple": "<triple>", "outcome": "..."}`.
- `introspect`: `{"schema": 1, "issues": [...], "sources": N, "items": N}`, plus
  `repaired`, a line for each thing `--fix` repaired (absent when none).
- Every changing verb (`meld`, `learn`, `forget`, `prune`, `sync`, `upgrade`,
  `unmeld`, `absorb`, `link-project`, `config lobes add` and `remove`) returns
  an object with `"schema": 1` and at least `action`, `target`, and `outcome`.
  (`link-project` has action `lobe-add` or `lobe-remove`.) `target` is the ref,
  filter, or path given, or `*` for a run over everything (`mind sync`,
  `mind upgrade`). `meld`, `unmeld` of one source, and `learn --profile` have the
  source's full name instead, e.g. `github.com/owner/repo`. See
  [Outcomes](#outcomes) for the values of `outcome`. `forget`,
  `prune`, `upgrade`, and `sync --upgrade` list the keys they removed in
  `removed` (absent when none). `learn`, `sync`, and `upgrade` list the sources they
  left alone in `skipped`, as `{"source": "...", "reason": "<slug>"}`, with an
  `item` when it is one item and not the whole source, e.g.
  `source-not-allowed` for one the managed policy does not allow. `unmeld` with a glob that
  matched several sources has the glob as its `target`, and a `sources` array of
  `{"source": "...", "outcome": "...", "count": N}`.
- `review`: `{"schema": 1, "action": "review", "outcome": "clean|advisory|failed",
  "hard": [...], "advisory": [...], "fixed": [...]}`, each finding being
  `{"kind": "<slug>", "message": "<text>"}`.
- `hooks list`: each matched source's or item's hooks, each with its `last`
  result when there is one. `hooks run`: a tally,
  `{"schema": 1, "action": "hooks-run", "target": "...", "event": "...",
  "existed": N, "ran": N, "skipped": N}`.
- `hooks history`: `{"schema": 1, "action": "hooks-history", "records": [...]}`;
  with `--show`, each record that has a log also carries `output`, its text
  (`null` when the file is gone).
- Any verb that considered a hook: a `hooks` array of results (see
  [Hooks](#hooks)).
- `curate`: one document whose `outcome` is `clean`, `pending`, or `applied`.
- `auto-update run`: `{"schema": 1, "action": "auto-update-run", "target": "*",
  "outcome": "ok|partial|skipped", "moved": [...], "pruned": [...], "held":
  [...], "failed": [...], "breaking": [...]}`.

`config auto-update on|off` returns the changing-verb object with the action
`config-auto-update`, and `count` set to the number of `settings.json` files
changed.

`learn --json` refuses with `confirmation-required` when the dependency closure
adds items you did not name, unless `--yes` is given, since there is no prompt
to answer.

### Outcomes

`outcome` by `action`. With `--dry-run`, `learn`, `forget`, `prune`, `unmeld`,
and `upgrade` have `dry-run` instead.

| action | outcomes |
|--------|----------|
| `meld` | `melded`, `already-melded`, `aborted` (at a hook prompt, nothing registered) |
| `learn` | `installed`, `up-to-date`, `no-op` (the managed policy allows none of the items) |
| `forget` | `removed`, `no-op`, `disabled` (`--profile`) |
| `prune` | `removed`, `no-op` |
| `unmeld` | `removed`, `unlinked` (`--keep-items`), `aborted` (at a hook prompt, source kept) |
| `sync` | `synced`, `no-op` (nothing melded) |
| `upgrade` | `upgraded`, `renamed`, `pruned` (it only removed items), `up-to-date`, `incomplete` (nothing to upgrade, but a source could not be checked) |
| `absorb` | `absorbed` |
| `lobe-add` | `added`, `snapshot` (`--snapshot`), `no-op` |
| `lobe-remove` | `removed`, `detached` (`--snapshot`), `unlinked` (`--unlink`) |
| `evolve` | `updated`, `up-to-date`, `available` (`--check`), `not-downgrading` |
| `curate` | `clean`, `pending`, `applied` |
| `auto-update-run` | `ok`, `partial`, `skipped` |
| `config-auto-update` | `ok`, `no-op` |

### Errors

Under `--json`, an error is a JSON envelope on stdout instead of text on
stderr:

```json
{"schema": 1, "error": {"kind": "item-not-found", "message": "..."}}
```

`kind` is a stable kebab-case slug (`item-not-found`, `source-not-found`, `git`,
`digest-mismatch`, ...) a script can branch on. An optional `details` member
carries more. A failed `review --json` puts its findings document there. A
`meld --json` that could not install some of the sources a curator lists puts its
result there, with the `outcome` `failed`, what it did install in `installed`, and
the others in `failed`, as `{"source": "...", "kind": "...", "message": "..."}`.
Command-line usage errors (exit 2) stay plain text.

## Exit status

| exit | meaning |
|------|---------|
| 0 | success, including "nothing to do" and `curate` with pending changes |
| 1 | any other runtime error |
| 2 | a command-line usage error |
| 3 | a hook failed (`hook-failed`) |
| 4 | `review` reported a hard finding (`review-failed`) |
| 130 | a Ctrl-C interrupted a hook (`hook-interrupted`) |

Specific cases:

- `sync` exits 1 if any source failed to fetch, after saving the ones that
  succeeded.
- `review` exits 4 on a hard finding, 0 on advisory findings only, and 1 when
  it could not check the target, e.g. a clone that failed.
- `introspect` exits 0 with issues too. Check that `issues` is empty in its
  `--json`.
- An item or source filter that matches nothing exits 1 on `forget`, `prune`,
  `sync`, and `upgrade`.

## Output format

Color and Unicode glyphs are used only when stdout is a terminal, the locale is
UTF-8, `NO_COLOR` is unset, and neither `--json` nor `--ascii` is given. Any
one of those failing gives plain ASCII with no escapes. The ASCII forms carry
the same information (`+` installed, `-` available, `!` warning, `x` error).

The progress spinner is separate: it goes to stderr, and only when stderr is a
terminal, `TERM` is not `dumb`, and `CI` is unset (or `0`/`false`). A script
that runs `mind` under a pseudo-terminal (`script`, `expect`, a pty library)
outside CI gets the spinner's escapes on stderr; pass `--no-progress` or set
`MIND_PROGRESS=never` to keep them out. Stdout is the same either way.

Other global flags: `--verbose` (`-v`) adds advisory output such as
unguarded-reference warnings, and `--max-metadata-size <SIZE>` sets the
metadata size cap for one run (see
[Configuration](configuration.md#metadata-size-cap)).

## A CI job

```
ssh-keyscan -H github.example.com >> ~/.ssh/known_hosts   # first SSH connection only
mind meld git@github.example.com:platform/agent-config --yes
mind recall --json | jq '.items[].items[] | select(.installed | not)'
```

The last line lists items that are offered but not installed; fail the job if
it prints anything you expected. For a whole-team setup, see
[Share a setup with your team](team-setup.md); for a managed fleet,
[Managed policy](policy.md#auto-meld-org-provisioning).
