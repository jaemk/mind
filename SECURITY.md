# Security policy

## Reporting a vulnerability

Report vulnerabilities privately through GitHub: on
[github.com/jaemk/mind](https://github.com/jaemk/mind), open the "Security"
tab and use "Report a vulnerability" (GitHub private vulnerability reporting).
Do not open a public issue for a security report, and do not include a working
exploit in a public issue.

Include the `mind` version (`mind --version`), OS, the source repo or spec that
triggers the issue if applicable, and reproduction steps.

## Trust model

`mind` melds arbitrary git repos, executes shell hooks a source declares, and
self-updates its own binary. Understand what each of those means before you
meld a source you do not control:

- **Melding a source is a trust decision.** A melded repo's `mind.toml` and
  item files are read during discovery, and its declared install/build hooks
  are shell commands `mind` can run. `mind` prompts for explicit consent
  before running a hook (skippable only with an explicit
  `--accept-hooks`); there is no sandbox around a hook once
  consent is given. Only meld and consent to hooks from sources you trust,
  the same way you would before running their code directly.
- **A workflow's body is code `mind` neither reads nor gates.** A workflow
  (`workflows/<name>.js`) is JavaScript that the harness, not `mind`,
  evaluates to drive subagents. `mind` parses only the `export const meta`
  object literal out of it (WF-4/WF-5); the rest of the file is never read or
  validated. Installing a workflow links that file into every admitting agent
  home with no consent prompt distinct from any other item -- unlike a hook,
  there is no `--accept-hooks` gate to decline. `review`'s unconditional
  `workflow-content` finding is the disclosure mechanism for this, not a gate.
- **Managed policy is the enterprise control.** An organization can lock a
  `mind` client to a trusted-source allowlist, require every source to be
  pinned, and control self-update, via a managed policy file the user cannot
  edit. See [docs/src/enterprise.md](docs/src/enterprise.md) and
  [spec/policy.md](spec/policy.md) for the full mechanism and schema.
- **Two paths to the network.** Sources are cloned and fetched by `git`
  subprocesses with explicit, unit-tested argument vectors. `mind evolve` makes
  its own HTTPS requests, to GitHub only (the `self_update` crate, with `ureq`
  and `rustls`), and nothing else in `mind` uses that client. It replaces the
  binary only after the archive matches the release's `SHA256SUMS` and carries
  a signature by a key built into `mind`: `release.pub`, or
  `release-backup.pub`, whose private half is kept offline (`STO-88` in
  [spec/storage.md](spec/storage.md)).
- **Discovery metadata reads are size-capped.** `mind.toml`, item frontmatter
  (`SKILL.md`/`TOOL.md`, agent, rule, and `commands/<name>.md` files), a
  workflow's `.js` body (`workflows/<name>.js` -- there is no frontmatter to
  separate out, so the whole file is read as the capped metadata read, per the
  `--max-metadata-size` help text), and Claude plugin and marketplace
  manifests are capped at 8 MiB. An oversized file is refused, naming the file
  and the limit, and is never fully read into memory: the reader takes at most
  cap-plus-one bytes, so the cost of an oversized file is bounded by the cap
  rather than by the file itself. Recorded as `DSC-91` in
  [spec/discovery.md](spec/discovery.md).

  The workflow kind is a deliberate exception to the "refused" guarantee
  above: an over-cap workflow `.js` is read as having no metadata and the scan
  continues past it rather than refusing, per `WF-55` in
  [spec/workflows.md](spec/workflows.md).

  The 8 MiB is a default: `--max-metadata-size` (or `MIND_MAX_METADATA_SIZE`, or
  the `max-metadata-size` config key) sets it per invocation, and accepts
  `unlimited`. Lowering it tightens the bound; `unlimited` removes it, which
  puts metadata reads back under the accepted risk below. The bounded-read
  guarantee holds at every other setting. Recorded as `DSC-103`..`DSC-107`.
- **Item content text reads are capped at 16 MiB per file** (`DSC-125`): token
  expansion, the reference scans, `review`, and the TUI preview skip a larger
  file. Content hashing and copying, and TOML nesting depth, have no limit. A
  source could ship an oversized file or a deeply nested table to make `mind`
  spend time or disk while installing it. This is self-inflicted (you chose to
  meld that source) and bounded to the current invocation; the reasoning is
  recorded as `DSC-90` in
  [spec/discovery.md](spec/discovery.md#accepted-risks). Reports on this are
  welcome but will likely be closed as accepted risk. The workflow kind's
  content read is also the capped metadata read above (a workflow has no
  separate frontmatter to read).

## Supported versions

Only the latest released version is supported with security fixes.
