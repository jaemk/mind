# Stability

From 1.0, `mind` follows semantic versioning. This page lists what a minor or
patch release does not break, and what it may change.

## Covered

A breaking change to any of these takes a new major version:

- **Commands and flags.** A documented command, visible alias, flag, or
  environment variable keeps its name and meaning.
- **`mind.toml`.** A file that a release accepts is accepted by later releases
  of the same major, with the same meaning.
- **`config.toml` and the managed policy file.** The same rule.
- **`--json` output.** Fields are added, not removed or repurposed. A document
  whose shape has to break changes its `schema` number. The `kind` slugs of
  errors, and of `review` and `introspect` findings, are not renamed.
- **Exit codes**, as listed in [Scripts and CI](scripting.md#exit-status).
- **Hook environment variables**, as listed in
  [Run setup with hooks](install-hooks.md#hook-environment).
- **State under `~/.mind`.** A newer `mind` reads and upgrades the state an
  older one of the same major wrote.

## Not covered

- Text output: wording, colors, glyphs, and layout. Scripts should use `--json`.
- The layout of `~/.mind`. Items are reached through the links in each lobe.
- Going back. An older `mind` may refuse state a newer one wrote. It says so and
  names the schema version.
- New keys. A `mind.toml` that uses a key added in a later release needs
  `min-mind-version` so older versions name the cause.
- New `review` and `introspect` findings.
- Hidden flags.
- The minimum Rust version for building from source, which may rise in a minor
  release.

## Deprecation

A deprecated spelling keeps working for the rest of the major version and is
removed only in the next one.
