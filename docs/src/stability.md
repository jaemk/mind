# Stability

From 1.0, `mind` follows semantic versioning. This page lists what a minor or
patch release does not break, and what it may change.

## Covered

A breaking change to any of these takes a new major version:

- **Commands and flags.** A documented command, visible alias, flag, flag value
  (such as a `--preset` name), or environment variable keeps its name and
  meaning.
- **Source layout.** The directories scanned by convention, the documented
  frontmatter keys, and the `{{...}}` reference tokens keep their meaning (see
  [Source layout and item kinds](source-layout.md)).
- **`mind.toml`.** A file that a release accepts is accepted by later releases
  of the same major, with the same meaning, except for unsafe input (see
  below) and a `namespace` equal to the name of an item kind added later, which
  is refused.
- **`config.toml` and the managed policy file.** A file that a release accepts
  is accepted by later releases of the same major, with the same meaning.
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
- The layout of `~/.mind`, apart from `config.toml`. Items are reached through
  the links in each lobe.
- Going back. An older `mind` may refuse state a newer one wrote, naming the
  schema version, or drop fields it does not know.
- New keys. A `mind.toml` that uses a key added in a later release needs
  `min-mind-version` so older versions name the cause.
- New item kinds, `--json` fields, and `kind` or `outcome` values.
- New `review` and `introspect` findings. A new hard finding can fail a
  `review` that passed before.
- Input a security fix has to refuse, such as an unsafe path or name.
- The minimum Rust version for building from source, which may rise in a minor
  release.

## Deprecation

A deprecated spelling keeps working for the rest of the major version and is
removed only in the next one.
