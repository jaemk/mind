//! Version pin resolution and JSON.

use super::*;

/// Resolve a version pin's range against the remote's release tags under
/// `template` (VER-40), skipping `yanked` versions (VER-46) and warning about
/// a version whose duplicate tags disagree (VER-11).
pub(in crate::commands) fn resolve_version(
    source_name: &str,
    url: &str,
    pin: &crate::source::VersionPin,
    template: &crate::version::Template,
    yanked: &[crate::version::Version],
) -> Result<crate::version::Resolution> {
    let range = pin.parsed_range().ok_or_else(|| MindError::BadPinSpec {
        value: format!("version={}", pin.range),
    })?;
    let tags = git::ls_remote_tags(url)?;
    let res = crate::version::resolve(template, &tags, &range, yanked);
    for (a, b) in &res.ambiguous {
        // spec: PRG-5 -- runs inside a counted sync step.
        crate::progress::suspend(|| {
            eprintln!(
                "warning: {}: tags {} and {} name the same version at different commits; skipping that version",
                strip_ansi(source_name),
                strip_ansi(a),
                strip_ansi(b)
            )
        });
    }
    Ok(res)
}

/// A version pin filled in from a resolution: the selected release and the
/// highest one seen (VER-30).
pub(in crate::commands) fn filled_version_pin(
    pin: &crate::source::VersionPin,
    selected: &crate::version::Release,
    res: &crate::version::Resolution,
) -> crate::source::VersionPin {
    crate::source::VersionPin {
        range: pin.range.clone(),
        resolved: Some(selected.version.to_string()),
        tag: Some(selected.tag.clone()),
        highest: res.highest.as_ref().map(|r| r.version.to_string()),
        highest_tag: res.highest.as_ref().map(|r| r.tag.clone()),
        // Resolution never selects a yanked version (VER-46).
        yanked: false,
        recommended: pin.recommended.clone(),
        auto_update: pin.auto_update,
    }
}

/// A version-pinned source's release state in `--json` output (VER-91).
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub(in crate::commands) struct VersionJson {
    pub(in crate::commands) range: String,
    pub(in crate::commands) resolved: Option<String>,
    pub(in crate::commands) tag: Option<String>,
    pub(in crate::commands) highest_available: Option<String>,
    pub(in crate::commands) breaking_available: bool,
    pub(in crate::commands) yanked: bool,
    /// The default branch's `pin-version` at the last resolution (VER-142).
    pub(in crate::commands) recommended: Option<String>,
}

/// `pin`'s [`VersionJson`], `None` for any other pin kind. The tag is
/// source-controlled, so it is sanitized (DSC-95).
pub(in crate::commands) fn version_json(pin: &Pin) -> Option<VersionJson> {
    let Pin::Version(vp) = pin else {
        return None;
    };
    Some(VersionJson {
        range: vp.range.clone(),
        resolved: vp.resolved.clone(),
        tag: vp.tag.as_deref().map(strip_ansi),
        highest_available: vp.highest.clone(),
        breaking_available: breaking_release(pin).is_some(),
        yanked: vp.yanked,
        recommended: vp.recommended.clone(),
    })
}

/// One source's [`VersionJson`] in a `sync` or `upgrade` result (VER-91).
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub(in crate::commands) struct SourceVersionJson {
    pub(in crate::commands) source: String,
    pub(in crate::commands) version: VersionJson,
}

/// The [`SourceVersionJson`] of every version-pinned source `in_scope` admits.
pub(in crate::commands) fn source_versions(
    registry: &Registry,
    in_scope: &dyn Fn(&str) -> bool,
) -> Vec<SourceVersionJson> {
    registry
        .sources
        .iter()
        .filter(|s| in_scope(&s.name))
        .filter_map(|s| {
            version_json(&s.pin).map(|version| SourceVersionJson {
                source: strip_ansi(&s.name),
                version,
            })
        })
        .collect()
}

/// A breaking release `upgrade` settled (VER-61..63, VER-91): taken, or
/// listed and left.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub(in crate::commands) struct BreakingMoveJson {
    pub(in crate::commands) source: String,
    pub(in crate::commands) from: String,
    pub(in crate::commands) to: String,
    pub(in crate::commands) applied: bool,
    /// The source's recommended range admits `to` (VER-141).
    pub(in crate::commands) recommended: bool,
}

/// `recall`'s release lines for a version-pinned source (VER-90): a breaking
/// release outside its range, and a resolved release since yanked.
pub(in crate::commands) fn version_marks(source: &crate::source::Source) -> Vec<String> {
    let Pin::Version(vp) = &source.pin else {
        return Vec::new();
    };
    let shown = strip_ansi(&source.name);
    let mut lines = Vec::new();
    if let Some((_, to)) = breaking_release(&source.pin) {
        // spec: VER-141
        let nudge = recommended_for_breaking(&source.pin)
            .map(|r| format!(" ({shown} recommends {r})"))
            .unwrap_or_default();
        lines.push(format!(
            "note: {shown}: breaking release {to} available{nudge}; take it with `mind upgrade --allow-breaking --source {}`",
            crate::sanitize::shell_quote(&shown)
        ));
    }
    if vp.yanked
        && let Some(resolved) = &vp.resolved
    {
        lines.push(format!(
            "warning: {shown}: release {resolved} is yanked; sync moves on when a newer release in {} is tagged",
            vp.range
        ));
    }
    // spec: AUP-10 -- the declaration never changes a grant; say so once the
    // maintainer asks for more than the consumer granted.
    if let (Some(declared), Some(granted)) = (vp.auto_update, source.auto_update)
        && granted != crate::auto_update::Level::Off
        && declared > granted
    {
        lines.push(format!(
            "note: {shown} asks to update automatically, including breaking releases; allow it with `mind meld {} --auto-update=breaking`",
            crate::sanitize::shell_quote(&shown)
        ));
    }
    lines
}

/// What a source is pinned to, for `recall`'s source header, after its commit:
/// ` release 1.4.2 (^1.4.2)` (VER-90), ` tag v1.0`, ` branch main`, or
/// ` pinned` for the commit itself (CLI-278). Empty when it follows the default
/// branch.
// spec: VER-90 CLI-278
pub(in crate::commands) fn pin_token(pin: &Pin) -> String {
    match pin {
        Pin::DefaultBranch => String::new(),
        // A curator or a source can choose the name (DSC-95).
        Pin::FollowBranch(b) => format!(" branch {}", strip_ansi(b)),
        Pin::Tag(t) => format!(" tag {}", strip_ansi(t)),
        Pin::Ref(_) => " pinned".to_string(),
        Pin::Version(vp) => match &vp.resolved {
            Some(resolved) => format!(" release {resolved} ({})", vp.range),
            None => format!(" release ({})", vp.range),
        },
    }
}
