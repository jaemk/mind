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

/// The hard finding for each entry of the source's marketplace that is invalid,
/// so that its plugin is not offered. Returns whether there is one.
// spec: CLI-295 MKT-29
pub(super) fn marketplace_entry_findings(
    source_dir: &Path,
    mindfile: Option<&MindToml>,
    f: &mut Findings,
) -> bool {
    use crate::discovery::plugin_manifest::{
        PluginSource, find_marketplace_manifest, load_marketplace_manifest,
    };
    // spec: MKT-2
    if mindfile.is_some_and(|m| m.is_authoritative()) {
        return false;
    }
    let Some(path) = find_marketplace_manifest(source_dir) else {
        return false;
    };
    let entries = match load_marketplace_manifest(&path) {
        Ok(manifest) => manifest.into_entries(),
        // The scan reads none under a scan layout (MKT-15), and `meld` does.
        Err(e) => {
            let (kind, msg) = scan_error_finding(&e);
            f.hard(kind, msg);
            return false;
        }
    };
    let mut any = false;
    for entry in entries {
        if let PluginSource::Invalid { why } = entry.source {
            any = true;
            f.hard(
                "item-not-offered",
                format!(
                    "the marketplace entry '{}' is invalid: {}",
                    strip_ansi(&entry.name),
                    strip_ansi(&why)
                ),
            );
        }
    }
    any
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
/// will ask to run code (HOOK-40, HOOK-58).
///
/// Returns `false` when the hook list itself is invalid: that is reported as a
/// hard `toml-parse-error` and ends the run.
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

/// Each `[discover]` include pattern that matches no item (advisory).
///
/// spec: CLI-295
pub(super) fn empty_glob_findings(
    source_dir: &Path,
    discover: &crate::discovery::mindfile::Discover,
    f: &mut Findings,
) {
    for (kind, pattern) in crate::discovery::catalog::empty_globs(source_dir, discover) {
        let matches = match kind {
            ItemKind::Skill => "a skill glob matches SKILL.md files, e.g. skills/*/SKILL.md",
            ItemKind::Agent => "an agent glob matches files, e.g. agents/*.md",
            ItemKind::Rule => "a rule glob matches files, e.g. rules/*.md",
            ItemKind::Command => "a command glob matches files, e.g. commands/*.md",
            ItemKind::Workflow => "a workflow glob matches .js files, e.g. workflows/*.js",
            ItemKind::Tool => "a tool glob matches directories, e.g. tools/*",
            ItemKind::Resource => "a resource glob matches files and directories",
        };
        f.advisory(
            "empty-glob",
            format!(
                "[discover].{} pattern '{}' matches no item ({matches})",
                kind.dir(),
                strip_ansi(&pattern)
            ),
        );
    }
}

/// A source that offers nothing: no items, no sources of its own to list, and
/// no plugin manifest, whose components may be of kinds `mind` skips (MKT-4).
///
/// spec: CLI-288
pub(super) fn no_items_finding(scan: &Scan, f: &mut Findings) {
    let lists_sources = scan
        .mindfile
        .and_then(|m| m.discover.as_ref())
        .is_some_and(|d| !d.sources.is_empty());
    if !scan.items.is_empty()
        || lists_sources
        || crate::discovery::plugin_manifest::has_manifest(scan.source_dir)
    {
        return;
    }
    let why = if scan.mindfile.is_some_and(MindToml::is_authoritative) {
        "the [[items]] and [discover] of its mind.toml match nothing".to_string()
    } else {
        format!(
            "none found at {}; for another layout, set roots or flat-skills under [source], or \
             list the items with [discover], in mind.toml",
            crate::discovery::catalog::CONVENTION_PATHS
        )
    };
    f.advisory("no-items", format!("the source offers no items: {why}"));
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
