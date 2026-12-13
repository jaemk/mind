//! Version and release-tag validation.

use super::*;

/// Returns `true` if `s` is a dotted numeric version string acceptable as a
/// version pin or `min-mind-version` value (e.g. "1", "0.7", "2.3.1").
/// Each dot-separated component must be a non-empty run of ASCII digits.
pub fn is_plausible_version(s: &str) -> bool {
    !s.is_empty()
        && s.split('.')
            .all(|c| !c.is_empty() && c.bytes().all(|b| b.is_ascii_digit()))
}

/// Returns `true` if `s` is safe to interpolate as a single URL path segment
/// naming a resolved `evolve` release tag (STO-76): a dotted numeric version
/// (as accepted by [`is_plausible_version`]) optionally followed by a
/// semver-shaped prerelease suffix (`-...`) and/or build-metadata suffix
/// (`+...`), e.g. `"1.2.3"`, `"1.2.3-rc1"`, `"1.2.3-rc.2"`, `"1.2.3+build.5"`.
///
/// This is a DIFFERENT question from [`is_plausible_version`], which answers
/// "is this a valid `min-mind-version` / policy version pin" and correctly
/// excludes a prerelease suffix there (meaningless for those fields). Reusing
/// that validator for a resolved `evolve` target refuses a legitimate
/// `evolve --to 1.2.3-rc1` outright -- testing a prerelease before promoting
/// it is a legitimate thing to want, and since GitHub's `releases/latest`
/// excludes prereleases, an explicit `--to` is the only way to reach one. This
/// validator accepts that shape while still rejecting anything that could
/// escape or split a URL path segment: `/`, `\`, whitespace, control
/// characters, and -- critically -- a run of two or more consecutive `.`
/// characters ANYWHERE in the string, including inside the suffix (e.g.
/// `1.0.0-../..`), which would otherwise smuggle a `..` traversal segment into
/// the release-asset or `SHA256SUMS` URL once curl normalizes it.
///
/// The `-`/`+` suffixes are validated the same way as the base version: split
/// on `.`, every component must be non-empty. A `..` produces an empty
/// component between the two dots, so it is rejected there exactly as it is
/// in the base version, and any character outside `[0-9A-Za-z-]` (in
/// particular `/` and `\`) fails the per-component check regardless of `.`
/// placement.
///
/// Grammar (informally, an IDENTIFIER LIST, not a bare character class): the
/// base is `\d+(\.\d+)*`; each optional suffix is `ident(\.ident)*` with
/// `ident = [0-9A-Za-z-]+` (one or more of that charset, so EVERY
/// dot-separated identifier must itself be non-empty). This is deliberately
/// NOT the same shape as `(-[0-9A-Za-z.-]+)?` (a single run of the charset
/// including `.`): that looser reading would also "accept" a suffix built
/// entirely of dots (e.g. `..`, `-[dot][dot]`), since `.` is itself a member
/// of the charset -- it says nothing about a component between two dots
/// being non-empty. The identifier-list form is what the implementation
/// above actually enforces (`is_valid_semver_identifiers` splits on `.` and
/// rejects any empty piece), and it is what excludes STO-76's traversal
/// payload smuggled inside a suffix (e.g. `1.0.0-../..`).
pub fn is_plausible_release_tag(s: &str) -> bool {
    let (rest, build) = match s.split_once('+') {
        Some((rest, build)) => (rest, Some(build)),
        None => (s, None),
    };
    let (base, prerelease) = match rest.split_once('-') {
        Some((base, pre)) => (base, Some(pre)),
        None => (rest, None),
    };
    if !is_plausible_version(base) {
        return false;
    }
    if let Some(pre) = prerelease
        && !is_valid_semver_identifiers(pre)
    {
        return false;
    }
    if let Some(build) = build
        && !is_valid_semver_identifiers(build)
    {
        return false;
    }
    true
}

/// Whether `s` is a valid dot-separated run of semver identifiers: every
/// component (as split by `.`) must be non-empty and consist solely of ASCII
/// alphanumerics and `-`. An empty component (from a leading/trailing/doubled
/// `.`, as in `..`) is rejected, and so is any other character -- in
/// particular `/`, `\`, whitespace, and control characters -- wherever it
/// appears, even inside a single dot-free component. Used by
/// [`is_plausible_release_tag`] to validate the prerelease and build-metadata
/// suffixes.
pub(super) fn is_valid_semver_identifiers(s: &str) -> bool {
    !s.is_empty()
        && s.split('.')
            .all(|c| !c.is_empty() && c.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
}

/// Validate that `val` is a well-formed dotted numeric version string, as
/// required for `min-mind-version` (DSC-40). A valid string is non-empty, and
/// every dot-separated component is itself non-empty and consists solely of
/// ASCII decimal digits (e.g. `"1"`, `"0.7"`, `"2.3.1"`). Returns a
/// `MindToml` error naming `field` and the bad value when validation fails.
///
/// This validator applies to the *field value* in `mind.toml`. The running
/// binary's version string (from the build environment) may carry a
/// pre-release segment (e.g. `0.2.0-rc1`); such a segment is stripped from
/// the whole string (not per dotted component) before parsing in
/// [`version_at_least`], so `0.2.0-rc1` compares as `0.2.0`, not `0`.
pub(super) fn validate_version_string(val: &str, field: &str, path: &Path) -> Result<()> {
    let bad = |reason: &str| {
        Err(MindError::MindToml {
            path: sanitized_path(path),
            msg: format!(
                "field '{field}' must be a dotted numeric version \
                 (e.g. \"1\", \"0.7\", \"2.3.1\"); got {val:?} ({reason})"
            ),
        })
    };
    if val.is_empty() {
        return bad("empty string");
    }
    for component in val.split('.') {
        if component.is_empty() {
            return bad("empty component");
        }
        if !component.bytes().all(|b| b.is_ascii_digit()) {
            return bad(&format!(
                "component {component:?} is not a non-negative integer"
            ));
        }
    }
    Ok(())
}

/// Whether `running` satisfies `>= required`, comparing dotted numeric version
/// components (a missing component counts as 0, so `0.2` == `0.2.0`). A
/// trailing prerelease (`-suffix`) or build (`+suffix`) tag is stripped from
/// the WHOLE string, before splitting on `.`, so `0.22.1-dev` compares as
/// `0.22.1`, not `0.22.0`; a component with no leading digits at all still
/// compares as 0.
///
/// The strip happens once, on the whole string, rather than per dotted
/// component: stripping per-component would mis-parse a dotted prerelease
/// like `1.0.0-rc.2` as `[1, 0, 0, 2]` (the `.2` surviving as a spurious
/// fourth component), which reads as numerically ABOVE the plain `1.0.0` it
/// should tie with. Whole-string stripping instead parses `1.0.0-rc.2` as
/// `[1, 0, 0]`, tying with `1.0.0` in both directions, which is what lets
/// `commands::evolve::decision` treat a dotted prerelease as offering the same-numbered
/// release rather than silently reporting up to date.
pub fn version_at_least(running: &str, required: &str) -> bool {
    let parse = |v: &str| -> Vec<u64> {
        let end = v.find(['-', '+']).unwrap_or(v.len());
        v[..end]
            .split('.')
            .map(|c| c.trim().parse::<u64>().unwrap_or(0))
            .collect()
    };
    let r = parse(running);
    let req = parse(required);
    for i in 0..r.len().max(req.len()) {
        let a = r.get(i).copied().unwrap_or(0);
        let b = req.get(i).copied().unwrap_or(0);
        if a != b {
            return a > b;
        }
    }
    true
}

/// The running binary's version without its pre-release or build suffix
/// (`0.31.0-dev` -> `0.31.0`), the form `init-source` writes as a fresh
/// `min-mind-version` (INIT-13) and the validator accepts (DSC-40).
pub fn running_release_version() -> &'static str {
    let v = env!("CARGO_PKG_VERSION");
    &v[..v.find(['-', '+']).unwrap_or(v.len())]
}

/// The `[source].min-mind-version` a source declares when the running binary
/// is older than it, else `None` (DSC-40).
pub fn unmet_min_version(mindfile: Option<&MindToml>) -> Option<&str> {
    mindfile
        .and_then(|m| m.source.min_mind_version.as_deref())
        .filter(|required| !version_at_least(env!("CARGO_PKG_VERSION"), required))
}

/// Pull a plausible `[source].min-mind-version` out of a `mind.toml` the
/// strict parse rejected (DSC-117). Lenient on purpose: the file may use keys
/// or tables this binary predates, which is the case worth explaining.
pub(super) fn probe_min_version(text: &str) -> Option<String> {
    let table: toml::Table = toml::from_str(text).ok()?;
    let v = table.get("source")?.get("min-mind-version")?.as_str()?;
    is_plausible_version(v).then(|| v.to_string())
}

/// The `[source].min-mind-version` declared by `text`, when the running binary
/// does not meet it (VER-41). Read leniently, since a release's file may use
/// keys this binary predates.
pub fn unmet_min_version_in_text(text: &str) -> Option<String> {
    probe_min_version(text)
        .filter(|required| !version_at_least(env!("CARGO_PKG_VERSION"), required))
}
