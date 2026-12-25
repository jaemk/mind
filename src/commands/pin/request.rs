//! Pin flag parsing and descriptions.

use super::*;

/// A consumer's pin intent from the `meld` CLI flags (CLI-17, CLI-200, CLI-201),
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

/// The [`PinRequest`] of a `meld --pin` flag (CLI-17). Each ref is validated
/// with [`crate::git::validate_ref_value`], so a leading-dash value is rejected
/// with `InvalidRef` before it can reach any git subprocess (DSC-66).
pub fn parse_pin_flag(pin: Option<String>) -> Result<PinRequest> {
    pin.map_or(Ok(PinRequest::None), parse_pin_value)
}

/// Parse the required `--pin` value into a [`PinRequest`] (CLI-200, CLI-201).
/// `HEAD` freezes the resolved tip to its commit; `branch=<name>` / `tag=<name>`
/// follow a branch / moving tag; anything else is a ref (tag/sha/branch) that is
/// resolved and frozen. A value carrying an unrecognized `key=` form is a
/// `BadPinSpec` usage error so a mistyped key (e.g. `brnach=x`) is not silently
/// treated as a ref name.
fn parse_pin_value(value: String) -> Result<PinRequest> {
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

/// The `--pin` value that asks for `pin`, or `None` for the default branch.
pub(crate) fn pin_flag_value(pin: &Pin) -> Option<String> {
    match pin {
        Pin::DefaultBranch => None,
        Pin::FollowBranch(b) => Some(format!("branch={b}")),
        Pin::Tag(t) => Some(format!("tag={t}")),
        Pin::Ref(r) => Some(r.clone()),
        Pin::Version(v) => Some(format!("version={}", v.range)),
    }
}

/// Resolve a consumer `--pin` request against the lower-precedence base point
/// (CLI-17, CLI-200, CLI-201): what a bare `--pin HEAD` freezes. `meld_recursive`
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

/// Is a recorded pin the one a link URL's ref, or a marketplace plugin's,
/// names? The parse reads every ref but a commit as a branch; the meld records a
/// tag when that is what it names.
// spec: LNK-3 LNK-24 MKT-25
pub(crate) fn same_link_ref(recorded: &Pin, url_ref: &Pin) -> bool {
    match (recorded, url_ref) {
        (Pin::FollowBranch(a) | Pin::Tag(a), Pin::FollowBranch(b)) => a == b,
        (Pin::Ref(a), Pin::Ref(b)) => a.eq_ignore_ascii_case(b),
        _ => false,
    }
}

/// The pin such a parsed ref stands for, asking the remote whether a name is a
/// branch or a tag.
// spec: LNK-3 MKT-25
pub(crate) fn resolve_link_ref(url: &str, url_ref: Pin) -> Result<Pin> {
    match url_ref {
        Pin::FollowBranch(name) => crate::git::branch_or_tag(url, &name),
        pin => Ok(pin),
    }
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
