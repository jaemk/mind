//! Namespace token, path, and reference findings.

use super::*;

/// Check 5: `{{ns:}}` tokens that resolve to no sibling. Hard in a file install
/// expands (markdown, a workflow's `.js`, an `expand:`-listed file), advisory
/// elsewhere, where the token is dead text.
///
/// spec: CLI-132 NS-57 CLI-226 WF-25
pub(super) fn ns_token_findings(scan: &Scan, f: &mut Findings) {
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
pub(super) fn requires_findings(scan: &Scan, f: &mut Findings) {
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
pub(super) fn unguarded_reference_findings(scan: &Scan, f: &mut Findings) {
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
pub(super) fn forged_namespace_findings(items: &[CatalogItem], f: &mut Findings) {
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
pub(super) fn item_file_findings(scan: &Scan, item: &CatalogItem, f: &mut Findings) {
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
pub(super) fn path_token_finding(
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
pub(super) fn hardcoded_path_findings(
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
pub(super) fn misplaced_ns_findings(
    item: &CatalogItem,
    content: &str,
    expands: bool,
    f: &mut Findings,
) {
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
pub(super) fn inert_token_findings(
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
pub(super) fn is_ns_token(tok: &str) -> bool {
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
pub(super) fn expand_entry_findings(item: &CatalogItem, f: &mut Findings) {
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
