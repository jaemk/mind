//! The individual `review` checks. [`run_checks`] runs them in a fixed order;
//! each one reads the parsed `mind.toml` or the scanned catalog and appends to
//! [`Findings`].
//!
//! spec: CLI-131, CLI-132, CLI-133, CLI-135, CLI-136, CLI-137, CLI-138,
//! CLI-237, CLI-238

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::{Finding, ReviewResult, build_source};
use crate::discovery::catalog::{CatalogItem, item_files, scan_source_reporting};
use crate::discovery::mindfile::MindToml;
use crate::error::{MindError, Result};
use crate::kind::ItemKind;
use crate::namespace::{NsContext, PathCtx, PathSibling};
use crate::paths::Paths;
use crate::sanitize::strip_ansi;

/// The hard and advisory findings collected by one run.
#[derive(Default)]
pub(super) struct Findings {
    pub(super) hard: Vec<Finding>,
    pub(super) advisory: Vec<Finding>,
}

impl Findings {
    fn hard(&mut self, kind: &'static str, message: impl Into<String>) {
        self.hard.push(Finding::hard(kind, message));
    }

    fn advisory(&mut self, kind: &'static str, message: impl Into<String>) {
        self.advisory.push(Finding::advisory(kind, message));
    }

    fn into_result(self, fixed: Vec<String>) -> ReviewResult {
        ReviewResult {
            hard: self.hard,
            advisory: self.advisory,
            fixed,
        }
    }
}

/// What the catalog checks read: the scanned items and the namespace state
/// they are validated against.
pub(super) struct Scan<'a> {
    pub(super) source_dir: &'a Path,
    pub(super) mindfile: Option<&'a MindToml>,
    pub(super) items: &'a [CatalogItem],
    /// The items of the reviewed source, for sibling lookups.
    pub(super) own: Vec<&'a CatalogItem>,
    /// Bare sibling names, for `{{ns:}}` resolution.
    pub(super) siblings: HashSet<String>,
    /// spec: NS-42 -- the names a `{{ns:}}` expands bare even under a prefix.
    pub(super) bare_names: HashSet<String>,
    pub(super) prefix: Option<String>,
    /// Every item as a path-token referent.
    pub(super) path_siblings: Vec<PathSibling>,
    /// `true` only for a local working-tree target (the git-tracking checks
    /// and `--fix` apply there alone).
    pub(super) is_local: bool,
}

impl<'a> Scan<'a> {
    pub(super) fn new(
        source_dir: &'a Path,
        mindfile: Option<&'a MindToml>,
        items: &'a [CatalogItem],
        source_name: &str,
        prefix: Option<String>,
        is_local: bool,
    ) -> Self {
        Scan {
            source_dir,
            mindfile,
            items,
            own: items.iter().filter(|it| it.source == source_name).collect(),
            siblings: siblings_of_source(items, source_name),
            bare_names: bare_names_of_source(items, source_name),
            prefix,
            path_siblings: items.iter().map(CatalogItem::as_path_sibling).collect(),
            is_local,
        }
    }

    /// The path-token context for `item`. The store root is a placeholder:
    /// review only asks whether a token resolves, never where it installs.
    fn path_ctx<'b>(&'b self, item: &'b CatalogItem) -> PathCtx<'b> {
        PathCtx {
            store_root: Path::new("/"),
            home: None,
            prefix: &self.prefix,
            self_kind: item.kind,
            self_name: &item.name,
            siblings: &self.path_siblings,
        }
    }
}

/// Run all checks against the source directory. Returns collected findings.
///
/// spec: CLI-131, CLI-132, CLI-133, CLI-135, CLI-136, CLI-137, CLI-138,
/// CLI-237, CLI-238
pub(super) fn run_checks(
    _paths: &Paths,
    source_dir: &Path,
    alias: Option<String>,
    fix: bool,
    is_local: bool,
) -> Result<ReviewResult> {
    let mut f = Findings::default();

    // Check 1: a malformed or schema-violating mind.toml is a hard error
    // (CLI-132) and ends the run.
    let mindfile = match MindToml::load(source_dir) {
        Ok(mf) => mf,
        Err(e) => {
            f.hard(mindfile_error_kind(&e), format!("mind.toml error: {e}"));
            return Ok(f.into_result(Vec::new()));
        }
    };

    if let Some(mf) = &mindfile {
        let toml_path = source_dir.join("mind.toml");
        pin_findings(mf, &toml_path, &mut f);
        // Hoisted ahead of every early-returning scan check, so the hook
        // disclosure fires on every path where mind.toml parsed (HOOK-40).
        if !source_hook_findings(mf, &toml_path, &mut f) {
            return Ok(f.into_result(Vec::new()));
        }
        deprecated_alias_findings(mf, &mut f);
    }

    // Check 3: version gate and catalog scan. `scan_source_reporting` takes
    // the reviewed dir directly, bypassing `clone_dir()` resolution.
    let source = build_source(source_dir, &mindfile, alias);
    if let Some(required) = crate::discovery::mindfile::unmet_min_version(mindfile.as_ref()) {
        // The scan only warns on the version (DSC-40); the hard finding is
        // raised here and the scan's own warning is suppressed.
        crate::discovery::catalog::first_version_warning(&source.name);
        f.hard(
            "incompatible-version",
            format!(
                "source '{}' requires mind >= {required}; this is mind {}",
                source.name,
                env!("CARGO_PKG_VERSION")
            ),
        );
        return Ok(f.into_result(Vec::new()));
    }
    let mut items: Vec<CatalogItem> = Vec::new();
    let unreferenced = match scan_source_reporting(source_dir, &source, &mut items) {
        Ok(dropped) => dropped,
        Err(e) => {
            let (kind, msg) = scan_error_finding(&e);
            f.hard(kind, msg);
            return Ok(f.into_result(Vec::new()));
        }
    };

    let prefix = source
        .alias
        .clone()
        .or_else(|| mindfile.as_ref().and_then(|m| m.source.prefix.clone()));
    let scan = Scan::new(
        source_dir,
        mindfile.as_ref(),
        &items,
        &source.name,
        prefix,
        is_local,
    );

    unreferenced_resource_findings(&unreferenced, source_dir, &mut f);
    if let Some(table) = scan.mindfile.and_then(|mf| mf.profiles.as_ref()) {
        profile_findings(table, &items, &source.name, &mut f);
    }
    description_findings(&items, &mut f);
    custom_link_findings(&items, &mut f);
    item_hook_findings(&items, &mut f);
    command_content_findings(&items, &mut f);
    workflow_content_findings(&items, &mut f);
    ns_token_findings(&scan, &mut f);
    requires_findings(&scan, &mut f);
    unguarded_reference_findings(&scan, &mut f);
    forged_namespace_findings(&items, &mut f);
    for item in &items {
        item_file_findings(&scan, item, &mut f);
    }
    // Check 12: helper scripts duplicated across items (advisory, CLI-144).
    f.advisory.extend(duplicate_tooling_findings(&items));
    if scan.is_local {
        untracked_tool_findings(&scan, &mut f);
        untracked_reference_findings(&scan, &mut f);
    }
    ns_tool_reference_findings(&scan, &mut f);
    if scan.is_local {
        untracked_mindfile_findings(&scan, &mut f);
    }
    workflow_findings(&scan, &mut f);

    let fixed = if fix {
        apply_fix(&scan, &mut f)?
    } else {
        Vec::new()
    };
    Ok(f.into_result(fixed))
}

/// The finding kind for a `mind.toml` that failed to load.
///
/// spec: PROF-30 -- a `[profiles]` violation (PROF-2..4) is its own finding
/// kind; `validate_table` prefixes every such message.
fn mindfile_error_kind(e: &MindError) -> &'static str {
    match e {
        MindError::MindToml { msg, .. } if msg.starts_with("[profiles]: ") => "invalid-profile",
        _ => "toml-parse-error",
    }
}

/// The hard finding for a failed catalog scan: an unknown item kind has its
/// own kind (CLI-132), anything else is a generic scan error.
fn scan_error_finding(e: &MindError) -> (&'static str, String) {
    match e {
        MindError::MindToml { msg, .. } if msg.contains("unknown item kind") => {
            ("unknown-kind", format!("mind.toml error: {msg}"))
        }
        _ => ("scan-error", format!("scan error: {e}")),
    }
}

/// Check 2: two `[source]` pin directives are a hard error (CLI-132); an exact
/// `pin-version` is advisory (VER-53).
fn pin_findings(mf: &MindToml, toml_path: &Path, f: &mut Findings) {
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
fn source_hook_findings(mf: &MindToml, toml_path: &Path, f: &mut Findings) -> bool {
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
                "source declares a {} {} hook '{}': {}",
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

fn required_or_optional(optional: bool) -> &'static str {
    if optional { "optional" } else { "required" }
}

/// Check 6b: a `[[discover.sources]]` entry using the deprecated `as` key
/// without the canonical `namespace` (advisory).
///
/// spec: DSC-78
fn deprecated_alias_findings(mf: &MindToml, f: &mut Findings) {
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
fn unreferenced_resource_findings(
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
fn profile_findings(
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

/// Check 4: missing descriptions (advisory, CLI-132).
///
/// spec: WF-54 RES-5 -- a workflow (described by `meta`, WF-4, and reported by
/// Check 17 as `workflow-unloadable`) and a resource (no frontmatter) are
/// exempt: the message would point at a site the kind does not have.
fn description_findings(items: &[CatalogItem], f: &mut Findings) {
    for item in items {
        if matches!(item.kind, ItemKind::Workflow | ItemKind::Resource) {
            continue;
        }
        if item.description.is_none() {
            f.advisory(
                "missing-description",
                format!(
                    "{}: no description in frontmatter or mind.toml",
                    item.key().as_str()
                ),
            );
        }
    }
}

/// Check 8a: disclose every item with a custom `[[items]] link` target
/// (advisory). The scan already refused a link outside a kind directory, so
/// this is disclosure, not a safety check.
///
/// spec: DSC-97
fn custom_link_findings(items: &[CatalogItem], f: &mut Findings) {
    for item in items {
        if let Some(link) = &item.link_rel {
            // spec: CLI-224 -- `is_safe_link_rel` checks path shape only, so
            // sanitize before composing.
            let link = strip_ansi(link);
            f.advisory(
                "custom-link",
                format!(
                    "{}: links to a custom target '{link}' instead of the default location",
                    item.key().as_str()
                ),
            );
        }
    }
}

/// Check 8: disclose each item lifecycle hook (advisory), read from the item's
/// RESOLVED hook list so every declaring site is covered (HOOK-134).
///
/// spec: HOOK-85 HOOK-134 CLI-238
fn item_hook_findings(items: &[CatalogItem], f: &mut Findings) {
    for item in items {
        for hook in &item.hooks {
            let event = hook.event.as_str();
            let req_str = required_or_optional(hook.optional);
            // spec: CLI-224 HOOK-199 -- escaped rather than stripped.
            let cmd = crate::sanitize::show_command(&hook.run, "\\n");
            f.advisory(
                "item-hook",
                format!(
                    "{}: declares a {req_str} {event} hook '{cmd}'",
                    item.key().as_str()
                ),
            );
        }
    }
}

/// Check 8b: disclose a command's `allowed-tools` frontmatter and `!` bash
/// directives (advisory), the payload the harness runs with no mind hook
/// (CMD-3). Disclosure, not a gate.
///
/// The file is attacker-controlled, so it is read through the size cap
/// (DSC-91); an over-cap file is a hard finding.
///
/// spec: CLI-237, DSC-91
fn command_content_findings(items: &[CatalogItem], f: &mut Findings) {
    for item in items {
        if item.kind != ItemKind::Command {
            continue;
        }
        let content = match crate::discovery::frontmatter::text_capped(&item.path) {
            Ok(c) => c,
            Err(err @ MindError::MetadataTooLarge { .. }) => {
                f.hard("metadata-too-large", format!("{err}"));
                continue;
            }
            Err(_) => continue,
        };
        let allowed_tools = crate::discovery::frontmatter::field(&content, "allowed-tools");
        let has_bash_directive = content.contains("!`");
        if allowed_tools.is_none() && !has_bash_directive {
            continue;
        }
        let mut parts: Vec<String> = Vec::new();
        if let Some(tools) = &allowed_tools {
            // spec: CLI-224 -- sanitize before composing.
            parts.push(format!("declares allowed-tools: {}", strip_ansi(tools)));
        }
        if has_bash_directive {
            parts.push("contains a `!` bash-execution directive".to_string());
        }
        f.advisory(
            "command-content",
            format!(
                "{}: {} -- this runs as the harness executes it; mind neither reads nor \
                 validates a command's frontmatter or body (spec/commands.md CMD-3)",
                item.key().as_str(),
                parts.join(" and "),
            ),
        );
    }
}

/// Check 8c: disclose every workflow (advisory). A workflow is JavaScript the
/// harness evaluates (WF-1, WF-5); mind reads only its `meta`, so the
/// disclosure is unconditional and the file is not opened here (WF-55).
///
/// spec: WF-53, WF-55, CLI-237
fn workflow_content_findings(items: &[CatalogItem], f: &mut Findings) {
    for item in items {
        if item.kind != ItemKind::Workflow {
            continue;
        }
        f.advisory(
            "workflow-content",
            format!(
                "{}: this is JavaScript the harness evaluates to drive subagents -- mind \
                 neither reads nor validates a workflow's body (spec/workflows.md WF-53)",
                item.key().as_str()
            ),
        );
    }
}

/// Check 5: `{{ns:}}` tokens that resolve to no sibling. Hard in a file install
/// expands (markdown, a workflow's `.js`, an `expand:`-listed file), advisory
/// elsewhere, where the token is dead text.
///
/// spec: CLI-132 NS-57 CLI-226 WF-25
fn ns_token_findings(scan: &Scan, f: &mut Findings) {
    // Review validates resolution, not the expansion form, so the bare-name
    // set is empty here.
    let no_bare = HashSet::<String>::new();
    for item in scan.items {
        for file in review_item_files(item) {
            let Ok(content) = crate::limits::read_text_capped(&file) else {
                continue;
            };
            let expands = crate::namespace::item_expands_tokens(item, &item.path, &file);
            let Err(bad_ref) =
                crate::namespace::expand(&content, &scan.prefix, &scan.siblings, &no_bare)
            else {
                continue;
            };
            // spec: CLI-224 -- the raw referent as typed in prose.
            let bad_ref = strip_ansi(&bad_ref);
            if expands {
                f.hard(
                    "bad-reference",
                    format!(
                        "{}: {{{{ns:{}}}}} does not resolve to any sibling in this source",
                        item.key().as_str(),
                        bad_ref
                    ),
                );
            } else {
                f.advisory(
                    "bad-reference",
                    format!(
                        "{}: {{{{ns:{}}}}} does not resolve to any sibling in this source, but \
                         it will not expand here anyway -- tokens expand in markdown only, so \
                         this is dead text, not a defect that would break an install",
                        item.key().as_str(),
                        bad_ref
                    ),
                );
            }
        }
    }
}

/// Check 5b: `requires` entries that are invalid, cross sources (DEP-5), match
/// no sibling, or match several without a kind (hard; the install-time
/// BadReference, DEP-6).
///
/// spec: DEP-6 CLI-131 CLI-132
fn requires_findings(scan: &Scan, f: &mut Findings) {
    for item in scan.items {
        for entry in &item.requires {
            // spec: CLI-224 -- sanitize the display copy; matching uses the raw
            // entry.
            let entry_display = strip_ansi(entry);
            let key = item.key();
            let key = key.as_str();
            let Ok(r) = crate::resolve::parse_item_ref(entry) else {
                f.hard(
                    "bad-reference",
                    format!("{key}: requires: {entry_display} is not a valid item ref"),
                );
                continue;
            };
            if r.source.is_some() {
                f.hard(
                    "bad-reference",
                    format!(
                        "{key}: requires: {entry_display} crosses sources; `requires` is intra-source only"
                    ),
                );
                continue;
            }
            let matches = scan
                .own
                .iter()
                .filter(|s| s.name == r.name && r.kind.is_none_or(|k| s.kind == k))
                .count();
            if matches == 0 {
                f.hard(
                    "bad-reference",
                    format!(
                        "{key}: requires: {entry_display} does not resolve to any sibling in this source"
                    ),
                );
            } else if matches > 1 && r.kind.is_none() {
                f.hard(
                    "bad-reference",
                    format!(
                        "{key}: requires: {entry_display} is ambiguous (matches {matches} siblings); use kind:name to narrow"
                    ),
                );
            }
        }
    }
}

/// Check 7: sibling names in bare prose (advisory), only when a prefix is in
/// effect, since only then can they break.
///
/// spec: CLI-132 CLI-133
fn unguarded_reference_findings(scan: &Scan, f: &mut Findings) {
    if scan.prefix.is_none() {
        return;
    }
    for item in scan.items {
        let mut refs: Vec<String> = Vec::new();
        for file in review_item_files(item) {
            let Ok(content) = crate::limits::read_text_capped(&file) else {
                continue;
            };
            for r in crate::namespace::unguarded_refs(&content, &scan.siblings) {
                if r != item.name && !refs.contains(&r) {
                    refs.push(r);
                }
            }
        }
        if !refs.is_empty() {
            f.advisory(
                "unguarded-reference",
                format!(
                    "{}: references sibling(s) in prose: {}; prefixing may break them at runtime (use {{{{ns:name}}}})",
                    item.key().as_str(),
                    refs.join(", ")
                ),
            );
        }
    }
}

/// Check 7b: a bare name containing `:` with no prefix in effect, which
/// installs under a name a prefixed source would produce (advisory).
///
/// spec: DSC-99
fn forged_namespace_findings(items: &[CatalogItem], f: &mut Findings) {
    for item in items {
        if item.forges_namespace() {
            f.advisory(
                "forged-namespace",
                format!(
                    "{}: no namespace prefix is in effect, but the bare name contains ':', so it \
                     installs under a name a PREFIXED source would produce",
                    item.key().as_str()
                ),
            );
        }
    }
}

/// The per-file token checks for one item (Checks 8, 9, 10, 11, 14), then its
/// bare tool references and its `expand:` entries.
fn item_file_findings(scan: &Scan, item: &CatalogItem, f: &mut Findings) {
    let ctx = scan.path_ctx(item);
    let mut bare_tools: Vec<String> = Vec::new();
    for file in review_item_files(item) {
        let Ok(content) = crate::limits::read_text_capped(&file) else {
            continue;
        };
        // A non-markdown file expands no token (NS-24, NS-53) unless the item
        // lists it in `expand:` (NS-57, CLI-226) or it is a workflow's own `.js`
        // (WF-25). One gate answers all three, for every check below.
        let expands = crate::namespace::item_expands_tokens(item, &item.path, &file);
        let reported = path_token_finding(item, &content, &ctx, expands, f);
        hardcoded_path_findings(item, &content, &ctx, expands, f);
        // Check 10: sibling tools named in prose without a token (CLI-137).
        for t in crate::namespace::bare_tool_refs(&content, &scan.path_siblings) {
            if t != item.name && !bare_tools.contains(&t) {
                bare_tools.push(t);
            }
        }
        misplaced_ns_findings(item, &content, expands, f);
        if !expands {
            inert_token_findings(item, &file, &content, reported.as_deref(), f);
        }
    }
    if !bare_tools.is_empty() {
        f.advisory(
            "bare-tool-reference",
            format!(
                "{}: names tool item(s) in prose: {}; a tool item is reached by a token ({{{{tools:name}}}}), or if a [source].install / [[hooks]] step places the helper at a known location calling it there is intentional and safe",
                item.key().as_str(),
                bare_tools.join(", ")
            ),
        );
    }
    expand_entry_findings(item, f);
}

/// Check 8: the first path token in `content` that does not resolve. Hard where
/// the file expands (CLI-135), advisory where it is dead text (NS-53).
///
/// Returns the raw token when it was reported as advisory, so Check 14 does not
/// report the same span again (CLI-223).
fn path_token_finding(
    item: &CatalogItem,
    content: &str,
    ctx: &PathCtx,
    expands: bool,
    f: &mut Findings,
) -> Option<String> {
    let Err((token, reason)) = crate::namespace::expand_paths(content, ctx) else {
        return None;
    };
    // Name the specific cause (TOOL-17/TOOL-18).
    use crate::error::BadRefReason::*;
    let detail = match reason {
        ToolNoBin => "names a tool with no resolvable entrypoint (bin)",
        NoMatch => "does not resolve to any sibling",
        AmbiguousKind => "is ambiguous across kinds; add a kind qualifier",
        // `requires`-only (DEP-7); a path token never yields these.
        CrossSource => "crosses sources; a requires entry is intra-source only",
        InvalidRef => "is not a valid item ref",
    };
    // spec: CLI-224 -- sanitize a display copy; the raw token is what the
    // CLI-223 exclusion matches against.
    let token_display = strip_ansi(&token);
    if expands {
        f.hard(
            "bad-reference",
            format!(
                "{}: {token_display} {detail} in this source",
                item.key().as_str()
            ),
        );
        None
    } else {
        f.advisory(
            "bad-reference",
            format!(
                "{}: {token_display} {detail} in this source, but it will not expand \
                 here anyway -- tokens expand in markdown only, so this is dead text, \
                 not a defect that would break an install",
                item.key().as_str()
            ),
        );
        Some(token)
    }
}

/// Check 9: hardcoded install paths that should be tokens (advisory, CLI-136).
/// The wording reflects what the path resolves to (CLI-145); in a file that does
/// not expand, the suggestion says the token would not expand there (NS-54).
fn hardcoded_path_findings(
    item: &CatalogItem,
    content: &str,
    ctx: &PathCtx,
    expands: bool,
    f: &mut Findings,
) {
    use crate::namespace::HardcodedKind;
    for hp in crate::namespace::detect_hardcoded_paths(content, ctx) {
        // spec: CLI-224 -- both strings derive from unvalidated prose.
        let matched = strip_ansi(&hp.matched);
        let suggestion = match &hp.suggestion {
            Some(tok) => {
                let tok = strip_ansi(tok);
                if expands {
                    format!("; use {tok}")
                } else {
                    format!("; {tok} would not expand here -- tokens expand in markdown only")
                }
            }
            None => String::new(),
        };
        let key = item.key();
        let key = key.as_str();
        let msg = match hp.kind {
            HardcodedKind::OwnResource => format!(
                "{key}: hardcodes its own resource path '{matched}'; this works but assumes every install lands at that exact agent-home path, so it breaks under a prefix or a second home{suggestion}"
            ),
            HardcodedKind::SharedTool => format!(
                "{key}: hardcodes a shared tool path '{matched}'; a tool is store-only and never linked into an agent home, so this will not resolve{suggestion}"
            ),
            HardcodedKind::OtherItem => format!(
                "{key}: hardcoded install path '{matched}'; a literal mind install path is fragile - use a path token to track it dynamically, or if a [source].install / [[hooks]] step places the resource at that path the reference is intentional and safe{suggestion}"
            ),
        };
        f.advisory("hardcoded-path", msg);
    }
}

/// Check 11: misplaced `{{ns:}}` tokens (CLI-139). In code, a path, or a file
/// that does not expand: advisory. In the frontmatter `name:` field: hard (an
/// item must not namespace its own name).
fn misplaced_ns_findings(item: &CatalogItem, content: &str, expands: bool, f: &mut Findings) {
    for r in crate::namespace::scan_ns_refs(content) {
        // spec: CLI-224 -- the raw referent as typed in prose.
        let name = strip_ansi(&r.name);
        // A file that does not expand is all code; an `expand:`-listed file
        // keeps its parsed context (NS-57).
        let context = if expands {
            r.context
        } else {
            NsContext::CodeBlock
        };
        let key = item.key();
        let key = key.as_str();
        let msg = match context {
            NsContext::Prose => continue,
            // NS-54: never rewritten, so say it will not expand.
            NsContext::CodeBlock if !expands => format!(
                "{key}: {{{{ns:{name}}}}} will not expand here; tokens expand in markdown only"
            ),
            _ => {
                let where_ = match context {
                    NsContext::CodeSpan => "a code span",
                    NsContext::Path => "a path",
                    NsContext::FrontmatterName => "the frontmatter `name:` field",
                    _ => "a code block",
                };
                format!(
                    "{key}: {{{{ns:{name}}}}} in {where_}; a name token belongs in prose (code/paths use {{{{tools:}}}}/{{{{self}}}}/{{{{path:}}}})"
                )
            }
        };
        if context == NsContext::FrontmatterName {
            f.hard("misplaced-reference", msg);
        } else {
            f.advisory("misplaced-reference", msg);
        }
    }
}

/// Check 14: tokens in a file that does not expand are inert (advisory,
/// CLI-223), even ones that would resolve. Skips the spans other checks already
/// reported: every `{{ns:}}` (Check 11) and `reported`, the path token Check 8
/// flagged.
fn inert_token_findings(
    item: &CatalogItem,
    file: &Path,
    content: &str,
    reported: Option<&str>,
    f: &mut Findings,
) {
    let tokens: Vec<String> = crate::namespace::inert_tokens(content)
        .into_iter()
        .filter(|tok| !is_ns_token(tok) && Some(tok.as_str()) != reported)
        // spec: CLI-224 -- each token is raw prose text.
        .map(|tok| strip_ansi(&tok))
        .collect();
    if tokens.is_empty() {
        return;
    }
    let file_name = file
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| file.display().to_string());
    // spec: CLI-224 -- the file name comes from the source's working tree.
    let file_name = strip_ansi(&file_name);
    f.advisory(
        "inert-token",
        format!(
            "{}: {file_name} contains token(s) {} that will never expand there; \
             tokens expand in markdown only, so move the reference into markdown \
             prose, have the script self-locate, or list this file in the item's \
             `expand:` frontmatter to expand it here",
            item.key().as_str(),
            tokens.join(", ")
        ),
    );
}

/// Whether a `{{...}}` token is a `{{ns:}}` one.
fn is_ns_token(tok: &str) -> bool {
    tok.strip_prefix("{{")
        .and_then(|s| s.strip_suffix("}}"))
        .unwrap_or(tok)
        .trim()
        .starts_with("ns:")
}

/// An `expand:` entry naming a file the item does not ship, or an unsafe path,
/// is hard: the install-time BadReference (NS-57) ahead of a meld.
///
/// spec: CLI-226
fn expand_entry_findings(item: &CatalogItem, f: &mut Findings) {
    for entry in &item.expand {
        let rel = Path::new(entry);
        let unsafe_path = rel.components().any(|c| {
            matches!(
                c,
                std::path::Component::ParentDir
                    | std::path::Component::RootDir
                    | std::path::Component::Prefix(_)
            )
        });
        if unsafe_path || !(item.path.is_dir() && item.path.join(rel).is_file()) {
            // spec: CLI-224 -- free-text frontmatter entry.
            let entry = strip_ansi(entry);
            f.hard(
                "bad-expand",
                format!(
                    "{}: expand: {entry} does not name a file this item ships",
                    item.key().as_str()
                ),
            );
        }
    }
}

/// Check 13: a tool whose entrypoint (or `TOOL.md`) is present but untracked by
/// git, so `{{tools:name}}` resolves locally and breaks on a clone (advisory,
/// CLI-190). Local working-tree targets only.
fn untracked_tool_findings(scan: &Scan, f: &mut Findings) {
    for item in scan.items {
        if item.kind != ItemKind::Tool {
            continue;
        }
        // A tool nothing runs need not resolve a bin (TOOL-5).
        let Some(bin) = item.resolved_bin() else {
            continue;
        };
        // A build hook produces the entrypoint in staging (HOOK-70).
        if item.build.is_some() {
            continue;
        }
        // spec: IGN-11 -- an ignored file is not part of the install.
        let ignore = item
            .ignore_set()
            .unwrap_or_else(|_| crate::ignore::IgnoreSet::builtin());
        let mut untracked: Vec<String> = Vec::new();
        for rel in [bin.as_str(), "TOOL.md"] {
            if ignore.is_under_ignored(Path::new(rel)) {
                continue;
            }
            let file = item.path.join(rel);
            if file.is_file() && !crate::git::is_tracked(scan.source_dir, &file) {
                // spec: CLI-224 -- `bin` is free-text frontmatter.
                untracked.push(strip_ansi(rel));
            }
        }
        if !untracked.is_empty() {
            f.advisory(
                "unshipped-tooling",
                format!(
                    "{}: git does not track {}; the file resolves this tool's entrypoint in your working tree but is absent from a clone, so {{{{tools:{}}}}} references break on a remote meld. Commit it (or produce it with a build hook).",
                    item.key().as_str(),
                    untracked.join(", "),
                    item.name
                ),
            );
        }
    }
}

/// Check 14 (git): a bundled file addressed by `{{self}}/...` or
/// `{{path:...}}/...` that git does not track (advisory, CLI-191). Local
/// working-tree targets only.
fn untracked_reference_findings(scan: &Scan, f: &mut Findings) {
    let mut seen: HashSet<(String, PathBuf)> = HashSet::new();
    for item in scan.items {
        for file in review_item_files(item) {
            let Ok(content) = crate::limits::read_text_capped(&file) else {
                continue;
            };
            for (token, target, owner) in referenced_source_files(&content, item, &scan.own) {
                if !target.is_file() || crate::git::is_tracked(scan.source_dir, &target) {
                    continue;
                }
                // spec: IGN-11 -- the owning item's ignore set decides.
                let ignore = owner
                    .ignore_set()
                    .unwrap_or_else(|_| crate::ignore::IgnoreSet::builtin());
                let rel = target.strip_prefix(&owner.path).unwrap_or(&target);
                if ignore.is_under_ignored(rel) {
                    continue;
                }
                if !seen.insert((item.key().as_str().to_string(), target.clone())) {
                    continue;
                }
                let shown = target
                    .strip_prefix(scan.source_dir)
                    .unwrap_or(&target)
                    .to_string_lossy()
                    .into_owned();
                // spec: CLI-224 -- both are source-derived.
                let shown = strip_ansi(&shown);
                let token = strip_ansi(&token);
                f.advisory(
                    "unshipped-tooling",
                    format!(
                        "{}: git does not track {shown}, referenced as {token}; it resolves in your working tree but is absent from a clone, so the reference breaks on a remote meld. Commit it.",
                        item.key().as_str(),
                    ),
                );
            }
        }
    }
}

/// Check 15: a `{{ns:name}}` whose only matching sibling is a tool (advisory,
/// CLI-192): a tool's bare name resolves to nothing runnable, so this is almost
/// always a mistyped `{{tools:}}`.
fn ns_tool_reference_findings(scan: &Scan, f: &mut Findings) {
    for item in scan.items {
        let mut flagged: HashSet<String> = HashSet::new();
        for file in review_item_files(item) {
            let Ok(content) = crate::limits::read_text_capped(&file) else {
                continue;
            };
            for name in crate::namespace::referenced_names(&content) {
                let is_tool = scan
                    .own
                    .iter()
                    .any(|s| s.name == name && s.kind == ItemKind::Tool);
                let is_non_tool = scan
                    .own
                    .iter()
                    .any(|s| s.name == name && s.kind != ItemKind::Tool);
                if is_tool && !is_non_tool && flagged.insert(name.clone()) {
                    f.advisory(
                        "ns-tool-reference",
                        format!(
                            "{}: {{{{ns:{name}}}}} names the tool '{name}' by its bare name; a tool is store-only and its bare name resolves to nothing runnable -- use {{{{tools:{name}}}}} for its entrypoint or {{{{path:tool:{name}}}}} for its directory.",
                            item.key().as_str(),
                        ),
                    );
                }
            }
        }
    }
}

/// Check 16: an authoritative `mind.toml` git does not track (advisory,
/// CLI-193): a clone discovers a different item set. Local working-tree
/// targets only.
fn untracked_mindfile_findings(scan: &Scan, f: &mut Findings) {
    if !scan.mindfile.is_some_and(MindToml::is_authoritative) {
        return;
    }
    let toml = scan.source_dir.join("mind.toml");
    if toml.is_file() && !crate::git::is_tracked(scan.source_dir, &toml) {
        f.advisory(
            "unshipped-tooling",
            "mind.toml: git does not track it, but it declares this source's inventory; it applies to your working tree yet is absent from a clone, so a remote meld discovers a different item set. Commit it.",
        );
    }
}

/// Check 17: a workflow the harness would not load, or would load under a name
/// mind does not report (advisory, WF-24/WF-29/WF-30). A report only (WF-31,
/// WF-32). The WF-29 comparison set is the reviewed source's own workflows.
fn workflow_findings(scan: &Scan, f: &mut Findings) {
    let mut claims: Vec<(String, String)> = Vec::new();
    for item in scan.items {
        if item.kind != ItemKind::Workflow {
            continue;
        }
        let key = item.key();
        let key = key.as_str();
        let read = crate::workflow::check::read(&item.path);
        // spec: WF-56 -- mind's own cap is reported as itself, never as "the
        // harness will not load this".
        if let Some(notice) = crate::workflow::check::cap_notice(&read) {
            f.advisory(
                "workflow-unread",
                format!(
                    "{key}: {notice} mind's token and reference checks were skipped for this file."
                ),
            );
        }
        for reason in crate::workflow::check::skip_reasons(&read) {
            f.advisory(
                "workflow-unloadable",
                format!("{key}: the harness will not load this workflow: {reason}"),
            );
        }
        // spec: NS-42 -- predict `meta.name` exactly as installed, including
        // the bare-name rule for agent referents.
        let Some(harness) = crate::workflow::check::harness_name_with_bare(
            &read.meta,
            &scan.prefix,
            &scan.siblings,
            &scan.bare_names,
        ) else {
            continue;
        };
        // spec: WF-24 -- the remedy names the BARE name.
        if let Some(msg) =
            crate::workflow::check::divergence(&item.effective_name(), &item.name, Some(&harness))
        {
            f.advisory("workflow-name", format!("{key}: {msg}"));
        }
        claims.push((harness, key.to_string()));
    }
    // spec: WF-29 WF-59 -- one finding per contested harness name.
    for (subject, msg) in crate::workflow::check::collisions(&claims) {
        f.advisory("workflow-name-collision", format!("{subject}: {msg}"));
    }
}

/// `--fix` (CLI-138): rewrite the local working copy's markdown in place.
/// A registry selector or repo spec is refused with nothing changed. Returns
/// the rewritten files.
fn apply_fix(scan: &Scan, f: &mut Findings) -> Result<Vec<String>> {
    let mut fixed: Vec<String> = Vec::new();
    if !scan.is_local {
        f.hard(
            "fix-not-local",
            "--fix only rewrites a local-path source; a melded selector or repo spec is \
             not the author's working tree, so nothing was changed",
        );
        return Ok(fixed);
    }
    for item in scan.items {
        let ctx = scan.path_ctx(item);
        for file in review_item_files(item) {
            // NS-54: a non-markdown file is reported, never rewritten.
            if !crate::namespace::is_markdown(&file) {
                continue;
            }
            let Ok(content) = crate::limits::read_text_capped(&file) else {
                continue;
            };
            let (s1, n1) = crate::namespace::rewrite_hardcoded_paths(&content, &ctx);
            let (s2, n2) = crate::namespace::unwrap_misplaced(&s1, false);
            // Also reaches a non-`name:` frontmatter field (NS-56).
            let (s3, n3) = crate::namespace::templatize(&s2, &scan.siblings);
            if n1 + n2 + n3 > 0 {
                std::fs::write(&file, s3).map_err(|e| MindError::io(&file, e))?;
                fixed.push(file.display().to_string());
            }
        }
    }
    Ok(fixed)
}

/// The set of bare item names for the given source, for reference validation.
fn siblings_of_source(items: &[CatalogItem], source: &str) -> HashSet<String> {
    items
        .iter()
        .filter(|it| it.source == source)
        .map(|it| it.name.clone())
        .collect()
}

/// The NS-42 bare-name set for one source: sibling AGENT names, minus any name a
/// non-agent sibling also holds.
///
/// Computed exactly as `install.rs`'s `expand_references` computes it, because
/// its whole purpose is to predict what install will write: a `{{ns:}}` naming
/// one of these expands bare even under a prefix, and a name held by both an
/// agent and another kind keeps the prefix (the cross-kind shadow rule).
fn bare_names_of_source(items: &[CatalogItem], source: &str) -> HashSet<String> {
    crate::namespace::bare_agent_names(
        items
            .iter()
            .filter(|it| it.source == source)
            .map(|it| (it.kind, it.name.as_str())),
    )
}

/// Detect helper files duplicated byte-for-byte across two or more items, which
/// COULD live once under a shared `tools/<name>/` and be referenced by token, or
/// stay siloed per item (both valid; CLI-144 / INIT-7). Only non-markdown files
/// are considered: markdown is
/// prose (the anchor `SKILL.md`, docs), while scripts and data are the helpers a
/// `tool` exists to share. Empty files are ignored. Returns one advisory
/// `duplicate-tooling` finding per duplicated file, deterministically ordered.
///
/// Both callers (`review`, `init_source`) scan a single source, so a match is a
/// genuine within-source duplicate, not a coincidence across unrelated repos.
pub(crate) fn duplicate_tooling_findings(items: &[CatalogItem]) -> Vec<Finding> {
    use std::collections::{BTreeMap, BTreeSet};
    // content hash -> (file basename, the item keys whose dir holds that content)
    let mut groups: BTreeMap<String, (String, BTreeSet<String>)> = BTreeMap::new();
    for item in items {
        for file in item_files(item) {
            if file.extension().and_then(|e| e.to_str()) == Some("md") {
                continue;
            }
            // Skip empty files: a shared zero-byte placeholder is not tooling.
            match std::fs::metadata(&file) {
                Ok(m) if m.len() == 0 => continue,
                Ok(_) => {}
                Err(_) => continue,
            }
            let Ok(hash) = crate::hash::hash_path(&file) else {
                continue;
            };
            let base = file
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let entry = groups
                .entry(hash)
                .or_insert_with(|| (base, BTreeSet::new()));
            entry.1.insert(item.key().as_str().to_string());
        }
    }
    groups
        .into_values()
        .filter(|(_, owners)| owners.len() >= 2)
        .map(|(base, owners)| {
            // spec: CLI-224 -- `base` is a filesystem-derived basename from
            // the cloned source, unvalidated; sanitize before composing (the
            // item keys in `owners` are already-validated names, DSC-95/96).
            let base = crate::sanitize::strip_ansi(&base);
            Finding::advisory(
                "duplicate-tooling",
                format!(
                    "{base} is byte-identical across {}; it could be shared once as a tool (tools/<name>/) referenced by a token ({{{{tools:name}}}} or {{{{path:}}}}), or kept as-is if each item should bundle its own helper (both are valid)",
                    owners.into_iter().collect::<Vec<_>>().join(", ")
                ),
            )
        })
        .collect()
}

/// [`item_files`] as `review`'s content checks read it: the same list, minus a
/// workflow past mind's metadata cap.
///
/// spec: WF-55 -- the exclusion is review-only. `review` reports such a file as
/// `workflow-unread` (WF-56) and skips its token and reference checks, but the
/// other callers of [`item_files`] (install, the DEP-1 dependency scan, meld's
/// unguarded-reference scan) read the whole file under DSC-90's uncapped content
/// semantics, so an over-cap workflow's `{{ns:}}` references still pull their
/// referents.
pub(super) fn review_item_files(item: &CatalogItem) -> Vec<PathBuf> {
    if item.kind == crate::kind::ItemKind::Workflow
        && !item.path.is_dir()
        && std::fs::metadata(&item.path)
            .is_ok_and(|m| m.len() > crate::limits::metadata_size_limit())
    {
        return Vec::new();
    }
    item_files(item)
}

/// The path remainder that follows a closing `}}` in text, as an item-relative
/// path, or `None` when the token is not immediately followed by a `/`-rooted
/// path. Captures the run of path characters after the `/`, stopping at
/// whitespace or a shell/markdown delimiter and trimming trailing sentence
/// punctuation, so `{{self}}/resources/pr.py.` yields `resources/pr.py`.
fn path_remainder(after_close: &str) -> Option<String> {
    let rest = after_close.strip_prefix('/')?;
    let end = rest
        .find(|c: char| c.is_whitespace() || "`\"'()[]{}<>|;,:".contains(c))
        .unwrap_or(rest.len());
    let seg = rest[..end].trim_end_matches(['.', '-', '_', '/']);
    if seg.is_empty() {
        None
    } else {
        Some(seg.to_string())
    }
}

/// Every bundled file addressed by a `{{self}}/...` or `{{path:[kind:]name}}/...`
/// reference in `content`, as `(token as written, resolved source file)`. Used to
/// catch a gitignored bundled file that resolves in the author's working tree but
/// is absent from a clone (CLI-191). A token with no `/`-path remainder addresses
/// the item directory itself, not a specific file, and is skipped. `{{path:...}}`
/// is resolved against `source_items` (same-source siblings).
pub(super) fn referenced_source_files<'a>(
    content: &str,
    item: &'a CatalogItem,
    source_items: &[&'a CatalogItem],
) -> Vec<(String, PathBuf, &'a CatalogItem)> {
    let mut out = Vec::new();
    let mut rest = content;
    while let Some(pos) = rest.find("{{") {
        let after = &rest[pos + 2..];
        let Some(end) = after.find("}}") else { break };
        let inner = after[..end].trim();
        let tail = &after[end + 2..];
        rest = tail;
        let Some(remainder) = path_remainder(tail) else {
            continue;
        };
        // spec: CLI-266 -- only a path inside the owning item is resolved.
        if !Path::new(&remainder).components().all(|c| {
            matches!(
                c,
                std::path::Component::Normal(_) | std::path::Component::CurDir
            )
        }) {
            continue;
        }
        // The item that owns the addressed directory: the item itself
        // (`{{self}}`) or a named same-source sibling (`{{path:[kind:]name}}`).
        // Returned alongside the target so the caller can consult *its* ignore
        // set (IGN-11), not the referencing item's.
        let owner: Option<&'a CatalogItem> = if inner == "self" {
            Some(item)
        } else if let Some(reference) = inner.strip_prefix("path:") {
            let reference = reference.trim();
            let (want_kind, name) = match reference.split_once(':') {
                Some((k, n)) => (crate::kind::ItemKind::parse(k), n.trim()),
                None => (None, reference),
            };
            source_items
                .iter()
                .find(|s| s.name == name && want_kind.is_none_or(|k| s.kind == k))
                .copied()
        } else {
            None
        };
        if let Some(owner) = owner {
            let token = format!("{{{{{inner}}}}}/{remainder}");
            out.push((token, owner.path.join(&remainder), owner));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    struct TmpDir(PathBuf);
    impl TmpDir {
        fn new() -> Self {
            let n = COUNTER.fetch_add(1, Ordering::SeqCst);
            let p =
                std::env::temp_dir().join(format!("mind-review-checks-{}-{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            TmpDir(p)
        }
    }
    impl Drop for TmpDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const SOURCE: &str = "local/test/repo";

    fn item(kind: ItemKind, name: &str, path: PathBuf) -> CatalogItem {
        CatalogItem {
            kind,
            name: name.to_string(),
            source: SOURCE.to_string(),
            prefix: None,
            path,
            description: None,
            when_to_use: None,
            link_rel: None,
            bin: None,
            build: None,
            requires: Vec::new(),
            expand: Vec::new(),
            hooks: Vec::new(),
            ignore: None,
        }
    }

    /// A rule item whose file holds `body`.
    fn rule(tmp: &TmpDir, name: &str, body: &str) -> CatalogItem {
        let path = tmp.0.join(format!("{name}.md"));
        std::fs::write(&path, body).unwrap();
        item(ItemKind::Rule, name, path)
    }

    fn scan<'a>(items: &'a [CatalogItem], prefix: Option<&str>) -> Scan<'a> {
        Scan::new(
            Path::new("/nonexistent"),
            None,
            items,
            SOURCE,
            prefix.map(str::to_string),
            false,
        )
    }

    fn kinds(findings: &[Finding]) -> Vec<&'static str> {
        findings.iter().map(|f| f.kind).collect()
    }

    fn toml_error(msg: &str) -> MindError {
        MindError::MindToml {
            path: PathBuf::from("mind.toml"),
            msg: msg.to_string(),
        }
    }

    // spec: PROF-30 CLI-132
    #[test]
    fn mindfile_error_kind_separates_profile_errors() {
        assert_eq!(
            mindfile_error_kind(&toml_error("[profiles]: bad member")),
            "invalid-profile"
        );
        assert_eq!(
            mindfile_error_kind(&toml_error("bad [profiles]: later")),
            "toml-parse-error"
        );
    }

    // spec: CLI-132
    #[test]
    fn scan_error_finding_separates_unknown_kinds() {
        let (kind, msg) = scan_error_finding(&toml_error("unknown item kind 'gizmo'"));
        assert_eq!(kind, "unknown-kind");
        assert_eq!(msg, "mind.toml error: unknown item kind 'gizmo'");
        let (kind, msg) = scan_error_finding(&toml_error("something else"));
        assert_eq!(kind, "scan-error");
        assert!(msg.starts_with("scan error: "), "{msg}");
    }

    // spec: DSC-78
    #[test]
    fn deprecated_alias_flags_only_as_without_namespace() {
        let tmp = TmpDir::new();
        std::fs::write(
            tmp.0.join("mind.toml"),
            r#"
[[discover.sources]]
source = "only-as"
as = "a"

[[discover.sources]]
source = "both"
as = "b"
namespace = "b"

[[discover.sources]]
source = "only-namespace"
namespace = "c"

[[discover.sources]]
source = "neither"
"#,
        )
        .unwrap();
        let mf = MindToml::load(&tmp.0).unwrap().unwrap();
        let mut f = Findings::default();
        deprecated_alias_findings(&mf, &mut f);
        assert!(f.hard.is_empty());
        assert_eq!(kinds(&f.advisory), ["deprecated-field"]);
        assert!(f.advisory[0].message.contains("'only-as'"));
    }

    // spec: DEP-6
    #[test]
    fn requires_flags_missing_and_ambiguous_siblings() {
        let tmp = TmpDir::new();
        let mut needs = item(ItemKind::Rule, "needs", tmp.0.join("needs.md"));
        needs.requires = vec![
            "dup".into(),       // a rule and an agent: ambiguous
            "rule:dup".into(),  // narrowed: fine
            "agent:dup".into(), // narrowed: fine
            "skill:dup".into(), // wrong kind: missing
            "solo".into(),      // one match: fine
            "absent".into(),    // no match
            "other".into(),     // only in another source: missing
        ];
        let mut foreign = item(ItemKind::Rule, "other", tmp.0.join("other.md"));
        foreign.source = "local/test/elsewhere".into();
        let items = vec![
            needs,
            item(ItemKind::Rule, "dup", tmp.0.join("dup.md")),
            item(ItemKind::Agent, "dup", tmp.0.join("dup-agent.md")),
            item(ItemKind::Rule, "solo", tmp.0.join("solo.md")),
            foreign,
        ];
        let mut f = Findings::default();
        requires_findings(&scan(&items, None), &mut f);
        let messages: Vec<&str> = f.hard.iter().map(|f| f.message.as_str()).collect();
        assert_eq!(
            messages,
            [
                "rule:needs: requires: dup is ambiguous (matches 2 siblings); use kind:name to narrow",
                "rule:needs: requires: skill:dup does not resolve to any sibling in this source",
                "rule:needs: requires: absent does not resolve to any sibling in this source",
                "rule:needs: requires: other does not resolve to any sibling in this source",
            ]
        );
    }

    // spec: CLI-137
    #[test]
    fn bare_tool_references_skip_self_and_repeat_once() {
        let tmp = TmpDir::new();
        let items = vec![
            rule(&tmp, "lint", "run fmt here, then fmt again; lint is me"),
            item(ItemKind::Tool, "fmt", tmp.0.join("fmt")),
            item(ItemKind::Tool, "lint", tmp.0.join("lint-tool")),
        ];
        let s = scan(&items, None);
        let mut f = Findings::default();
        item_file_findings(&s, &items[0], &mut f);
        let bare: Vec<&Finding> = f
            .advisory
            .iter()
            .filter(|f| f.kind == "bare-tool-reference")
            .collect();
        assert_eq!(bare.len(), 1, "{:?}", kinds(&f.advisory));
        assert!(
            bare[0]
                .message
                .starts_with("rule:lint: names tool item(s) in prose: fmt;"),
            "{}",
            bare[0].message
        );
    }

    // spec: CLI-139
    #[test]
    fn misplaced_ns_wording_follows_whether_the_file_expands() {
        let tmp = TmpDir::new();
        let it = item(ItemKind::Rule, "r", tmp.0.join("r.md"));
        let content = "```\n{{ns:other}}\n```\n";

        let mut f = Findings::default();
        misplaced_ns_findings(&it, content, true, &mut f);
        assert_eq!(kinds(&f.advisory), ["misplaced-reference"]);
        assert!(
            f.advisory[0].message.contains("in a code block;"),
            "{}",
            f.advisory[0].message
        );

        let mut f = Findings::default();
        misplaced_ns_findings(&it, content, false, &mut f);
        assert!(
            f.advisory[0].message.contains("will not expand here"),
            "{}",
            f.advisory[0].message
        );

        let mut f = Findings::default();
        misplaced_ns_findings(&it, "prose {{ns:other}}\n", true, &mut f);
        assert!(f.advisory.is_empty() && f.hard.is_empty());
    }

    // spec: CLI-192
    #[test]
    fn ns_tool_reference_needs_a_tool_and_no_other_kind() {
        let tmp = TmpDir::new();
        let items = vec![
            rule(
                &tmp,
                "r",
                "{{ns:onlytool}} and {{ns:shared}} and {{ns:onlytool}}",
            ),
            item(ItemKind::Tool, "onlytool", tmp.0.join("onlytool")),
            item(ItemKind::Tool, "shared", tmp.0.join("shared")),
            item(ItemKind::Agent, "shared", tmp.0.join("shared.md")),
        ];
        let mut f = Findings::default();
        ns_tool_reference_findings(&scan(&items, None), &mut f);
        assert_eq!(kinds(&f.advisory), ["ns-tool-reference"]);
        assert!(f.advisory[0].message.contains("'onlytool'"));
    }

    // spec: CLI-133
    #[test]
    fn unguarded_references_need_a_prefix() {
        let tmp = TmpDir::new();
        let items = vec![
            rule(&tmp, "a", "see b for details"),
            rule(&tmp, "b", "nothing"),
        ];
        let mut f = Findings::default();
        unguarded_reference_findings(&scan(&items, None), &mut f);
        assert!(f.advisory.is_empty());
        unguarded_reference_findings(&scan(&items, Some("p")), &mut f);
        assert_eq!(kinds(&f.advisory), ["unguarded-reference"]);
    }
}
