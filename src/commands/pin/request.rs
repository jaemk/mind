//! Pin flag parsing and descriptions.

use super::*;

/// A consumer's pin intent from the `meld` CLI flags (CLI-17, CLI-200..202),
/// before it is resolved against the source. Kept distinct from [`Pin`] because a
/// freeze (`--pin`) resolves to a concrete commit only after the checkout.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum PinRequest {
    /// No consumer pin flag; the lower-precedence layers decide (DSC-41, LNK-3).
    #[default]
    None,
    /// Freeze to an immutable commit (CLI-200). `Some(ref)` (`--pin <ref>`)
    /// resolves and freezes that branch/tag/commit; `None` (`--pin HEAD`) freezes
    /// the floating tip the lower layers selected.
    Freeze(Option<String>),
    /// Track a moving point (CLI-201, from `--pin branch=`/`--pin tag=`): a
    /// `FollowBranch` or `Tag`, or `DefaultBranch` via a lower-precedence layer.
    Follow(Pin),
}

/// Parse the pin CLI flags into a single [`PinRequest`] (CLI-17, CLI-200..202).
/// Accepts the current `--pin` flag plus the deprecated
/// `--follow-branch`/`--pin-tag`/`--pin-ref` aliases; more than one set flag is a
/// `ConflictingPin` error. The flags are kept independent at the clap layer so
/// this structured error is what the user sees, rather than a clap usage string.
///
/// Each supplied ref value is validated with [`crate::git::validate_ref_value`] so
/// a leading-dash value is rejected with `InvalidRef` before it can reach any git
/// subprocess (DSC-66).
pub fn parse_pin_flags(
    pin: Option<String>,
    follow_branch: Option<String>,
    pin_tag: Option<String>,
    pin_ref: Option<String>,
) -> Result<PinRequest> {
    // Collect the set flags as (flag-name, request) so at-most-one is enforced
    // uniformly across `--pin` and the deprecated aliases (CLI-202).
    let mut set: Vec<(&str, PinRequest)> = Vec::new();
    if let Some(v) = pin {
        set.push(("--pin", parse_pin_value(v)?));
    }
    if let Some(b) = follow_branch {
        crate::git::validate_ref_value(&b)?;
        set.push(("--follow-branch", PinRequest::Follow(Pin::FollowBranch(b))));
    }
    if let Some(t) = pin_tag {
        crate::git::validate_ref_value(&t)?;
        set.push(("--pin-tag", PinRequest::Follow(Pin::Tag(t))));
    }
    if let Some(r) = pin_ref {
        crate::git::validate_ref_value(&r)?;
        set.push(("--pin-ref", PinRequest::Freeze(Some(r))));
    }
    if set.len() > 1 {
        return Err(MindError::ConflictingPin {
            first: set[0].0.to_string(),
            second: set[1].0.to_string(),
        });
    }
    Ok(set.into_iter().next().map_or(PinRequest::None, |(_, r)| r))
}

/// Parse the required `--pin` value into a [`PinRequest`] (CLI-200, CLI-201).
/// `HEAD` freezes the resolved tip to its commit; `branch=<name>` / `tag=<name>`
/// follow a branch / moving tag; anything else is a ref (tag/sha/branch) that is
/// resolved and frozen. A value carrying an unrecognized `key=` form is a
/// `BadPinSpec` usage error so a mistyped key (e.g. `brnach=x`) is not silently
/// treated as a ref name.
pub(super) fn parse_pin_value(value: String) -> Result<PinRequest> {
    if value == "HEAD" {
        return Ok(PinRequest::Freeze(None));
    }
    if let Some(name) = value.strip_prefix("branch=") {
        crate::git::validate_ref_value(name)?;
        return Ok(PinRequest::Follow(Pin::FollowBranch(name.to_string())));
    }
    if let Some(name) = value.strip_prefix("tag=") {
        crate::git::validate_ref_value(name)?;
        return Ok(PinRequest::Follow(Pin::Tag(name.to_string())));
    }
    // spec: VER-20 VER-22 -- a range that does not parse is a usage error,
    // never a tag name.
    if let Some(range) = value.strip_prefix("version=") {
        return match crate::version::Range::parse(range) {
            Some(r) => Ok(PinRequest::Follow(Pin::Version(
                crate::source::VersionPin::unresolved(&r),
            ))),
            None => Err(MindError::BadPinSpec { value }),
        };
    }
    if value.contains('=') {
        return Err(MindError::BadPinSpec { value });
    }
    crate::git::validate_ref_value(&value)?;
    Ok(PinRequest::Freeze(Some(value)))
}

/// Resolve a consumer `--pin` request against the lower-precedence base point
/// (CLI-17, CLI-200..202): what a bare `--pin HEAD` freezes. `meld_recursive`
/// passes the curator/link/directive-resolved base (Step 2); `repin_source`
/// (CLI-209) passes the source's currently recorded pin, so a re-meld's
/// `--pin HEAD` freezes whatever the source is pinned/following today.
/// `checkout_pin` is what gets checked out; `freeze` is whether the resolved
/// commit is then persisted as an immutable `ref` pin instead of `checkout_pin`
/// itself.
pub(in crate::commands) fn resolve_checkout_pin(
    consumer_pin: PinRequest,
    base_pin: Pin,
) -> (Pin, bool) {
    match consumer_pin {
        PinRequest::None => (base_pin, false),
        PinRequest::Follow(p) => (p, false),
        PinRequest::Freeze(Some(r)) => (Pin::Ref(r), true),
        PinRequest::Freeze(None) => (base_pin, true),
    }
}

/// A short human description of a `Pin` for the hook disclosure (HOOK-20).
/// Shared by `meld_recursive` and `upgrade` so both render the pin the same way.
pub(crate) fn pin_description(pin: &Pin) -> String {
    match pin {
        Pin::DefaultBranch => "default branch".to_string(),
        Pin::FollowBranch(b) => format!("branch {b}"),
        Pin::Tag(t) => format!("tag {t}"),
        Pin::Ref(r) => format!("ref {r}"),
        Pin::Version(v) => match &v.resolved {
            Some(resolved) => format!("version {} ({resolved})", v.range),
            None => format!("version {}", v.range),
        },
    }
}

/// `recall`'s suggestion for a source following a release tag (VER-82): when
/// `source` has a `tag` pin and the tag is a release under the
/// `release-tags` its checkout declares, the `meld --pin version=` command
/// that follows compatible releases instead. Read from the clone on disk, since
/// `recall` does not fetch.
pub(in crate::commands) fn version_pin_hint(
    paths: &Paths,
    source: &crate::source::Source,
) -> Option<String> {
    let Pin::Tag(tag) = &source.pin else {
        return None;
    };
    let dir = clone_dir_checked(paths, source).ok()?;
    let mindfile = MindToml::load(&dir).ok()??;
    let template = mindfile
        .source
        .release_template(&dir.join("mind.toml"))
        .ok()??;
    let version = template.match_tag(tag)?;
    // spec: VER-82 -- built as a `Range`, not by formatting the version, so a
    // tag's build metadata (`v1.2.3+b`), which a range refuses (VER-20), is
    // dropped and the suggested command parses.
    let range = crate::version::Range::caret_of(&version);
    Some(format!(
        "hint: {} follows release tag {}; to take compatible releases, run `mind meld {} --pin version={range}`",
        strip_ansi(&source.name),
        strip_ansi(tag),
        crate::sanitize::shell_quote(&strip_ansi(&source.name))
    ))
}

/// Does a recorded pin match the pin a curator or policy declares? A version
/// pin is declared by its range alone; the resolution recorded beside it is
/// not drift (VER-101, VER-110).
pub(crate) fn same_declared_pin(recorded: &Pin, declared: &Pin) -> bool {
    match (recorded, declared) {
        (Pin::Version(a), Pin::Version(b)) => a.range == b.range,
        (a, b) => a == b,
    }
}
