# Managed policy

A managed policy file lets an administrator constrain `mind` machine-wide. It
restricts the client to a trusted set of sources and locks related settings,
modeled on Claude Code's managed settings: a file at a fixed system path takes
precedence over user configuration and the user cannot override it.

This is a compliance guardrail, not a security sandbox. `mind` runs with the
user's own privileges, so a user can still place agent files under an agent home
by hand without invoking `mind`; the policy cannot prevent that. What it provides
is a policy the user cannot edit (enforced by file permissions), refusal of
disallowed operations through `mind`, and auditability.

## The policy file

`mind` reads a managed policy file on every invocation from a fixed per-OS system
path:

| OS | Path |
|----|------|
| Linux | `/etc/mind/policy.toml` |
| macOS | `/Library/Application Support/mind/policy.toml` |

On Windows, `mind` runs under WSL: deploy the policy to `/etc/mind/policy.toml`
inside the distribution.

The path is owned by an administrator and world-readable but not user-writable.
It is not relocatable by `MIND_HOME` or other user environment.

`MIND_POLICY_FILE` overrides the path only when no file exists at the system path
(for tests and non-managed use). When the system file exists it is authoritative
and `MIND_POLICY_FILE` is ignored. The env path is honored only when the file it
names exists; a set-but-missing `MIND_POLICY_FILE` is treated as no policy, not a
hard error.

When a policy is in effect it is authoritative over user configuration
(`~/.mind/config.toml`) and the user's registry: a user cannot widen what the
policy restricts.

With no policy file present, `mind` is unmanaged and behaves exactly as it does
without this feature. Every control below is opt-in and absent unless the policy
sets it, so the feature is inert by default.

A policy file that does not parse, has unknown keys, or violates an internal rule
is a hard error on every command that loads it (fail closed), naming the problem;
`mind` does not silently fall back to unmanaged. The one exception is
`mind recall`, which stays usable during a botched rollout. It warns and leaves
out the unmanaged items, since the policy decides which lobes to look in.
`mind review --policy <file>` bypasses the system policy path and can diagnose a
broken deployed policy without needing to fix it first. Validate a new policy
with `mind review --policy` before deploying it.

## Schema

```toml
[sources]
# Allowlist matched against a source's host/owner/repo identity. `*` matches
# within one path segment.
allow = ["github.com/acme/*", "github.example.com/platform/*"]

# Refuse to meld any source whose identity is not in `allow`. Without lock, the
# allowlist is advisory (a non-matching meld warns but proceeds).
lock = true

# Forbid local-path and file:// melds under lock regardless of allow patterns.
# Default is true (local-path melds are evaluated against allow like any source).
allow-local = false

# Forbid the cleartext transports http:// and git:// for every source, with or
# without lock. Default is true (allowed).
allow-insecure-transport = false

# Every meld must resolve to a tag, a ref, or an exact release version
# (`version==1.2.3`); floating branches and version ranges are refused. When
# pinned, every auto-meld entry below must declare one of those.
pinned = true

# Also count a release version range (`version=^1.2`) as pinned. Default false.
allow-version-ranges = true

# Cap the level `mind auto-update run` takes for every source: "off",
# "compatible", or "breaking". Absent: no cap.
auto-update = "compatible"

# Sources mind provisions automatically (melds if not already present), during
# `sync`. `repo` is a repo spec as `meld` accepts (owner/repo, a URL, git@, or a
# path); its derived host/owner/repo identity must satisfy `allow` under lock.
#
# `install = true` (default false): after provisioning, install every item the
# source offers headlessly (equivalent to `learn '<source>#*' --yes`).
# `run-build-hooks = true` (default false): also run item build hooks during the
# headless install; equivalent to --accept-hooks=build. Only
# meaningful when `install = true`.
[[sources.auto-meld]]
repo = "acme/agent-baseline"
tag = "v1.4.0"
install = true

[[sources.auto-meld]]
repo = "https://github.example.com/platform/security-rules"
ref = "9f3a1c2e7b1d0a4c5e6f8a9b0c1d2e3f40516273"
install = true

# A release version range (see "Pin a source to a version"). One of tag, ref,
# follow-branch, or version per entry.
[[sources.auto-meld]]
repo = "acme/skills"
version = "^2"

[lobes]
# Lock the agent homes: `config lobes` edits and $MIND_AGENT_HOMES are refused,
# and the effective homes are exactly `targets`. With lock off, `targets` is a
# base set the user's configured lobes are unioned onto.
lock = true
targets = ["~/.claude"]

[hooks]
# Sources whose hooks run without the prompt, in the same form as `allow`.
accept = ["github.com/acme/*"]

# Skip every hook of any other source. Default false: the user is asked.
lock = true

# Refuse --accept-hooks on every command. Default true (allowed).
allow-accept-hooks = false

[binary]
# Control `mind evolve` (binary self-update). Absent or true: unrestricted.
# false: evolve and evolve --check fail before any network call.
# A version string: evolve resolves to that version offline; --to with a
# different value is refused; an invalid string fails policy parse.
self-update = false     # or true, or "0.14.0"
```

The scalar `[sources]` keys precede the `[[sources.auto-meld]]` tables, per TOML
ordering. Source identity is `host/owner/repo`.

`auto-meld` and `follow-branch` are also accepted as `auto_meld` and
`follow_branch`. `mind` 0.60 and older read only the underscored spellings, so
keep those while such a binary still reads the policy.

### Trusted-source allowlist

`[sources].allow` is a list of patterns matched against a source's
`host/owner/repo` identity, where `*` matches within a path segment, so
`github.com/acme/*` matches every repo under `acme`. When GHES runs on
a non-standard port, the identity includes the port
(e.g. `github.example.com:8443/owner/repo`); patterns must include the port to
match, for example `github.example.com:8443/platform/*`.

**Local-path identity.** A `meld` of an absolute path, a `./`/`../` relative
path, or a `file://` URL gets identity `local/<parent-dir>/<repo>` where
`<parent-dir>` is the last path component above the repo directory. For example,
`/srv/mirrors/agent-baseline` gets identity `local/mirrors/agent-baseline`. To
allow a mirror directory under lock, add a pattern like `local/mirrors/*` to
`allow`.

**Item-link and alias instances.** An item-link instance's identity carries a
`#<path>` suffix (`host/owner/repo#skills/foo`), and an `@<prefix>` alias
instance's identity carries an `@<prefix>` suffix (`host/owner/repo@jk`).
Allow/lock matching strips both suffixes before comparing, so it always runs
against the bare `host/owner/repo` identity. A link or alias instance
therefore inherits its repo's allow decision, and an `allow` pattern never
needs to name a `#path` or `@prefix` suffix.

`[sources].lock` is the enforcement switch:

- With `lock = true`, `meld` refuses any repo whose identity does not match
  `allow` (`source-not-allowed`) before any clone or egress. `learn`,
  `sync`, and `upgrade` operate only on allow-matching sources. A registered
  source that is no longer allowed is reported and skipped, not updated or
  installed from. With `--json` the result lists it in `skipped`. `hooks run`
  refuses it, except for its uninstall hooks.
- With `lock` absent or false, `allow` is advisory: a non-matching `meld` is
  warned about but not refused, and the verbs above are not restricted.

### Local-path control (`allow-local`)

```toml
[sources]
allow-local = false   # default: true
```

`allow-local = false` forbids all local-path and `file://` melds when `lock =
true`, regardless of what `allow` patterns match. The error names
`allow-local = false` as the reason, distinct from the generic pattern-miss
message. With `lock` absent or false, `allow-local` has no effect.

`allow-local = true` (the default) preserves existing behavior: local-path and
`file://` melds are evaluated against `allow` like any other source under lock.

**When to use `allow-local = false`.** Admitting local paths under a lock
delegates control to whoever can write that directory: a user who can clone any
repo locally and meld it from a path matching `local/*/*` bypasses the network
restriction. `allow-local = false` closes that gap for machines where the lock
is meant to enforce source origin, not just pattern matching. Combine it with
filesystem permissions on any mirror directory that employees can read but not
write to.

### Cleartext transports (`allow-insecure-transport`)

```toml
[sources]
allow-insecure-transport = false   # default: true
```

`allow` matches a source's identity, not how it is fetched, so
`http://github.com/acme/agents` matches the same `github.com/acme/*` pattern as
the `https://` URL. `allow-insecure-transport = false` refuses `http://` and
`git://` for every source, whether or not `lock` is set:

- `meld` of such a spec fails before any clone (`insecure-transport-forbidden`).
- Every git command `mind` runs is limited to https, ssh, and local paths
  (`GIT_ALLOW_PROTOCOL`), including submodules and http redirects, so a
  cleartext source registered earlier fails to sync instead of fetching.

Leave it at the default when some sources are served over plain http (an
internal git server without TLS). Note that a remote rewritten with
`url.<base>.insteadOf` to another transport or remote helper is refused too.

### Require pinned

With `[sources].pinned = true`, every `meld` must resolve to a tag, a ref, or an
exact release version (`--pin tag=<name>`, `--pin <ref>`,
`--pin version==1.2.3`, or a `[source]` directive that resolves to a tag or
ref). A floating branch (`--pin branch=<name>` or the default branch) is refused
(`unpinned-source-forbidden`), and so is a version range unless
`allow-version-ranges = true`.

Note that a `tag=<name>` pin is accepted but is still a *moving* ref: `sync`
re-points it if the upstream tag is moved. Only `--pin <ref>` (which freezes a
resolved commit) is truly immutable, so `pinned = true` alone does not guarantee a
source is frozen to one commit.

With `pinned = true`, every `[sources].auto-meld` entry must declare a `tag`, a
`ref`, or an exact `version` (`"=1.2.3"`), or a version range under
`allow-version-ranges`. A policy whose `auto-meld` contains an unpinned entry or
a `follow-branch` entry is invalid and is reported by `mind review --policy`.

### Auto-meld (org provisioning)

`[sources].auto-meld` is a list of tables, each with `repo` (a repo spec as
`meld` accepts: `owner/repo`, a URL, `git@...`, or a path) and an optional pin:
`tag`, `ref`, `follow-branch`, or `version`. `mind` provisions these by melding any that are
not already melded. It is a base set, not an exclusive one: with `lock`
off the user may meld additional sources beyond it; when locked, only
allow-matching sources are permitted.

Every `auto-meld` entry must satisfy `allow` when `lock` is true, matched on the
`host/owner/repo` identity derived from its `repo` spec. An entry outside the
allowlist, or whose `repo` does not parse, is an invalid policy.

Auto-meld provisioning runs during `sync`, using each entry's declared pin. It is
idempotent: an entry already melded at the declared pin is left unchanged.
Provisioning runs only for a full `mind sync` with no selector; a
scoped `mind sync <source>` skips it entirely, with no message, so a runbook
that only ever runs a scoped sync never converges on the policy's base set.

**Item install.** By default, provisioning registers the source only; no items
are installed. Set `install = true` on an entry to also install every item the
source offers, headlessly, after successful provisioning. This is
equivalent to running `mind learn '<source>#*' --yes` for that source.

Build hooks for items installed via the `install = true` pass are skipped by
default, as in any non-interactive run. Set `run-build-hooks = true` on the same entry
to run them, equivalent to `--accept-hooks=build`. Only
set this for sources you control or have audited, since build hooks are arbitrary
code.

Install hooks are skipped too, and no key on the entry runs them. To run all of a
source's hooks, list it in [`[hooks].accept`](#hooks).

A failed item install is soft-failed (warn, record, continue);
other items and sources still process, and `sync` exits non-zero if any item
failed.

### Auto-update cap

`[sources].auto-update` caps the level at which `mind auto-update run` updates
any source, whatever the consumer granted. `"off"` stops every run and makes
`mind config auto-update on` an error; `"compatible"` never takes a breaking
release. An invalid value fails policy parse. A source an
`[[sources.auto-meld]]` entry pins never takes a breaking release
automatically, with or without the key, since `sync` restores the entry's
range. Only a version range pin
auto-updates, so under `pinned = true` it also needs `allow-version-ranges`.
See [Auto-update](updating.md#auto-update).

### Lobe lock

With `[lobes].lock = true`, the effective agent homes are exactly
`[lobes].targets`; `config lobes add` / `config lobes remove` are refused and the
user's `lobes` (from `~/.mind/config.toml`) and `MIND_AGENT_HOMES` are ignored.
With `targets` absent under a lock, the lock pins `~/.claude`, also when
`MIND_DEFAULT_LOBE`, `CLAUDE_HOME`, or `CLAUDE_CONFIG_DIR` names another
directory.

With `[lobes].lock` absent or false, `[lobes].targets` is a base set the user
extends: the effective agent homes are `targets` unioned with the user's
configured `lobes`.

`mind config lobes list` and `mind config show` mark the policy's lobes with
`(managed policy)`. With `--json`, `policy_lobes` lists them and `lobes_locked`
says whether they are the only ones; `lobes` is what `config.toml` says.

### Hooks

A [hook](install-hooks.md) is a shell command from a source, so by default `mind`
asks before it runs one and skips it when there is no terminal. The `[hooks]`
table settles that for the whole machine:

```toml
[hooks]
accept = ["github.com/acme/*"]   # run these sources' hooks without asking
lock = true                      # and no others
allow-accept-hooks = false       # refuse --accept-hooks
```

- `accept` takes patterns like `[sources].allow`. A matching source's hooks run
  without the prompt on every event, its items' and build hooks included, also
  in an `auto-meld` install and in `mind auto-update run`.
- `lock = true` skips the hooks of every other source, whatever the user passes.
  The item still installs or is removed, so a tool with a build hook installs
  unbuilt. `mind` prints a note for each skipped hook, and `hooks history` shows
  it as `forbidden`. `hooks run` is refused (`hooks-forbidden`). With no `accept`
  list no hook runs at all.
- `allow-accept-hooks = false` refuses `--accept-hooks` on every command
  (`accept-hooks-forbidden`). The user can still say yes at the prompt, so
  combine it with `lock` to leave no choice.

A hook that a [curator](curating.md) declares for a source it lists needs
both the source and the curator in `accept`. The user's own `--install-hook`
command follows the source it is for. `mind hooks list <source>` shows which
hooks the policy accepts or forbids.

Note that `accept` trusts what the source ships next, not only what it ships
now. Combine it with `pinned = true`, or `review --policy` reports
`unpinned-accepted-hooks`. As with `allow`, a pattern such as `local/*/*` matches
any repo the user has on disk.

`[hooks]` needs `mind` 0.59.0. An older one refuses the whole file, so see
[Schema evolution](#schema-evolution-and-deployment-ordering) before you deploy it.

### Binary self-update

`[binary].self-update` controls `mind evolve` (and its `self-update` alias). A
missing `[binary]` table or missing key leaves `evolve` unrestricted.

- `self-update = false`: both `mind evolve` and `mind evolve --check` fail before
  any network call with a policy error. The disable applies to `--check` as well
  so the binary does not nag about available updates.
- `self-update = "X.Y.Z"`: `evolve` resolves to that exact version offline (no
  `api.github.com` call), behaving as if `--to X.Y.Z` were passed. The pin
  is validated as a dotted-numeric version at policy-parse time (fail
  closed); a leading `v` is stripped before validation. If `--to V` is also
  passed and V differs from the pin, the command fails with a policy error naming
  the conflict. `evolve --check` reports against the pinned version and respects
  the no-downgrade logic.
- `self-update = true`: identical to the absent key; `evolve` is unrestricted.
  Exists so a policy can explicitly re-enable updates in a layered deployment.

The pin is an upper bound for `evolve`, not a fleet version enforcement.
When IT distributes a binary newer than the pin (e.g. pin `0.14.0`, running binary
`0.15.0`), `evolve` and `evolve --check` print a human-readable warning and exit 0,
rather than downgrading:

```
warning: running 0.15.0 differs from the managed policy pin 0.14.0; the policy
pin is an upper bound and does not downgrade
```

The `--json` path emits no warning text on stdout; the structured `outcome` field
(`not-downgrading`) is the machine-readable hook for fleet skew monitoring. See
[IT-managed binaries](enterprise.md#it-managed-binaries-no-self-update) in the
enterprise guide for deployment guidance and the trust model for binary updates.

## Schema evolution and deployment ordering

A policy file may only use keys the oldest deployed binary understands. Adding a
new policy key (such as `[binary]` in 0.14.0) to a policy file while some fleet
machines still run an older binary causes every `mind` command on those machines
to fail with an "unknown field" error (the policy fails closed).

**Upgrade binaries before deploying a policy that uses new keys.**

Starting with 0.15.0, a policy may declare `min-mind-version` at the top level:

```toml
min-mind-version = "0.15.0"

[sources]
lock = true
```

`mind` checks this key before the strict field-validation parse. When a
binary older than `min-mind-version` loads the policy, it reports:

```
error: invalid managed policy at /etc/mind/policy.toml:
managed policy requires mind >= 0.15.0, running 0.14.0; run `mind evolve`
```

instead of an opaque "unknown field" error. The gate only helps binaries
built after 0.15.0; the ordering constraint still applies to older binaries. An
invalid `min-mind-version` value (not a dotted-numeric string) is a hard parse
error. Validate any policy with
`mind review --policy <path>` before deploying it.

## Deploying the policy file

The policy file should be owned by root and not writable by non-root users.
Correct deployment on Linux:

```sh
sudo mkdir -p /etc/mind
sudo cp policy.toml /etc/mind/policy.toml
sudo chown root:root /etc/mind/policy.toml
sudo chmod 644 /etc/mind/policy.toml
sudo chown root:root /etc/mind
sudo chmod 755 /etc/mind
```

For macOS (`/Library/Application Support/mind/`):

```sh
sudo mkdir -p "/Library/Application Support/mind"
sudo cp policy.toml "/Library/Application Support/mind/policy.toml"
sudo chown root:wheel "/Library/Application Support/mind/policy.toml"
sudo chmod 644 "/Library/Application Support/mind/policy.toml"
sudo chown root:wheel "/Library/Application Support/mind"
sudo chmod 755 "/Library/Application Support/mind"
```

An Ansible task:

```yaml
- name: deploy mind policy
  copy:
    src: policy.toml
    dest: /etc/mind/policy.toml
    owner: root
    group: root
    mode: "0644"
- name: secure policy directory
  file:
    path: /etc/mind
    owner: root
    group: root
    mode: "0755"
```

When `mind` loads the system policy file, it warns to stderr if the file or its
parent directory is group/world-writable or not root-owned. The warning
is not a refusal: the policy still loads and enforces, so a misprovisioned fleet
stays functional while the misconfiguration is visible. Example:

```
warning: managed policy /etc/mind/policy.toml is group/world-writable; a local
user could alter enforced policy. chown root and chmod 644.
```

The check is skipped when the policy was located via `$MIND_POLICY_FILE`
(a path the user controls).

## Validation

`mind review --policy <path>` statically validates a managed policy file without
cloning: it parses the TOML, rejects unknown keys, checks that `allow` patterns
are well formed and `auto-meld` repo specs parse, enforces that every `auto-meld`
entry is pinned when `pinned = true`, and that every `auto-meld` entry
satisfies `allow` when locked. It reports hard errors and advisories, and
exits 4 on a hard error and 1 when the file cannot be read.

## Example

A worked example is at
[examples/policy](https://github.com/jaemk/mind/tree/main/examples/policy).
