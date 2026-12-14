//! Findings from `mind.toml` itself.

use super::*;

/// The finding kind for a `mind.toml` that failed to load.
///
/// spec: PROF-30 -- a `[profiles]` violation (PROF-2..4) is its own finding
/// kind; `validate_table` prefixes every such message.
pub(super) fn mindfile_error_kind(e: &MindError) -> &'static str {
    match e {
        MindError::MindToml { msg, .. } if msg.starts_with("[profiles]: ") => "invalid-profile",
        _ => "toml-parse-error",
    }
}

/// The hard finding for a failed catalog scan: an unknown item kind has its
/// own kind (CLI-132), anything else is a generic scan error.
pub(super) fn scan_error_finding(e: &MindError) -> (&'static str, String) {
    match e {
        MindError::MindToml { msg, .. } if msg.contains("unknown item kind") => {
            ("unknown-kind", format!("mind.toml error: {msg}"))
        }
        _ => ("scan-error", format!("scan error: {e}")),
    }
}

/// Check 2: two `[source]` pin directives are a hard error (CLI-132); an exact
/// `pin-version` is advisory (VER-53).
pub(super) fn pin_findings(mf: &MindToml, toml_path: &Path, f: &mut Findings) {
    if let Err(e) = mf.source.pin_directive(toml_path) {
        f.hard("conflicting-pin", format!("{e}"));
    }
    // spec: VER-53 -- an exact pin-version still works, as its caret, but
    // likely is not what the maintainer meant.
    if mf.source.pin_version_is_exact()
        && let Some(v) = mf.source.pin_version.as_deref()
    {
        let v = strip_ansi(v);
        let caret = v.trim_start_matches('=');
        f.advisory(
            "exact-pin-version",
            format!(
                "[source].pin-version \"{v}\" reads as \"^{caret}\": a source recommends a range, and a consumer holds one release with `--pin version=={caret}`"
            ),
        );
    }
}

/// Check 6: disclose every declared source hook (install + uninstall,
/// required + optional) so a consumer sees, before melding, that the source
/// will ask to run code (HOOK-40, HOOK-58), and flag the deprecated
/// `[source].install` (HOOK-90).
///
/// `resolved_hooks` folds legacy `[source].install` (HOOK-50) in as the first
/// required install hook. Returns `false` when the hook list itself is invalid:
/// that is reported as a hard `toml-parse-error` and ends the run.
pub(super) fn source_hook_findings(mf: &MindToml, toml_path: &Path, f: &mut Findings) -> bool {
    let hooks = match mf.resolved_hooks(toml_path) {
        Ok(hooks) => hooks,
        Err(e) => {
            f.hard("toml-parse-error", format!("mind.toml error: {e}"));
            return false;
        }
    };
    for hook in &hooks {
        // CLI-224: sanitize each source-derived field BEFORE composing, so a
        // dangling escape in one field cannot eat its neighbors.
        let label = strip_ansi(hook.label());
        // spec: HOOK-199
        let run = crate::sanitize::show_command(&hook.run, "\\n");
        f.advisory(
            "install-hook",
            format!(
                "source declares {} {} hook '{}': {}",
                required_or_optional(hook.optional),
                hook.event.as_str(),
                label,
                run,
            ),
        );
    }
    // spec: HOOK-90 -- [source].install is deprecated in favor of [[hooks]].
    if let Some(raw) = &mf.source.install {
        let cmd = raw.trim();
        if !cmd.is_empty() {
            // spec: CLI-224 -- sanitize before composing.
            let cmd = strip_ansi(cmd);
            f.advisory(
                "deprecated-field",
                format!(
                    "[source].install is deprecated; use a [[hooks]] entry instead: \
                     run = \"{cmd}\", event = \"install\""
                ),
            );
        }
    }
    true
}

/// `a required` / `an optional`, for "declares {} install hook".
pub(super) fn required_or_optional(optional: bool) -> &'static str {
    if optional {
        "an optional"
    } else {
        "a required"
    }
}

/// Check 6b: a `[[discover.sources]]` entry using the deprecated `as` key
/// without the canonical `namespace` (advisory).
///
/// spec: DSC-78
pub(super) fn deprecated_alias_findings(mf: &MindToml, f: &mut Findings) {
    let Some(d) = mf.discover.as_ref() else {
        return;
    };
    for entry in &d.sources {
        if entry.alias.is_some() && entry.namespace.is_none() {
            // spec: CLI-224 -- sanitize before composing.
            let source = strip_ansi(&entry.source);
            f.advisory(
                "deprecated-field",
                format!(
                    "[discover.sources] entry for '{}': use 'namespace = ...' instead of \
                     the deprecated 'as = ...' key",
                    source
                ),
            );
        }
    }
}

/// Check 3a: convention resources nothing references (advisory).
///
/// spec: RES-14 -- the scan drops these silently (RES-3). The path is shown
/// relative to the source, so an `--add-root` entry reads as
/// `<root>/resources/<name>`.
pub(super) fn unreferenced_resource_findings(
    unreferenced: &[CatalogItem],
    source_dir: &Path,
    f: &mut Findings,
) {
    for item in unreferenced {
        let name = item.display_name();
        let rel = item.path.strip_prefix(source_dir).unwrap_or(&item.path);
        f.advisory(
            "unreferenced-resource",
            format!(
                "{} is not referenced by any item, so it is not offered; an item reaches it by \
                 writing {{{{resources:{name}}}}}",
                rel.display()
            ),
        );
    }
}

/// Check 3b: profile members against the catalog (PROF-30). An exact member
/// naming an item the source does not offer is hard (PROF-5); a glob matching
/// nothing and a profile expanding to nothing are advisory.
pub(super) fn profile_findings(
    table: &crate::profile::ProfileTable,
    items: &[CatalogItem],
    source_name: &str,
    f: &mut Findings,
) {
    let lint = crate::profile::lint(table, items, source_name);
    for (profile, member) in &lint.missing_exact {
        f.hard(
            "bad-profile-member",
            format!(
                "profile '{profile}': member '{}' names an item the source does not offer",
                strip_ansi(member)
            ),
        );
    }
    for (profile, member) in &lint.empty_globs {
        f.advisory(
            "empty-profile-member",
            format!(
                "profile '{profile}': member '{}' matches no item the source offers",
                strip_ansi(member)
            ),
        );
    }
    for profile in &lint.empty_profiles {
        f.advisory(
            "empty-profile",
            format!("profile '{profile}' expands to no items"),
        );
    }
}
