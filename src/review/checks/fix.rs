//! The `--fix` rewrite and shared helpers.

use super::*;

/// `--fix` (CLI-138): rewrite the local working copy's markdown in place.
/// A registry selector or repo spec is refused with nothing changed. Returns
/// the rewritten files.
pub(super) fn apply_fix(scan: &Scan, f: &mut Findings) -> Result<Vec<String>> {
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
        // spec: CLI-138 NS-21 -- the item's own name is not a reference.
        let mut siblings = scan.siblings.clone();
        siblings.remove(&item.name);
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
            let (s3, n3) = crate::namespace::templatize(&s2, &siblings);
            if n1 + n2 + n3 > 0 {
                std::fs::write(&file, s3).map_err(|e| MindError::io(&file, e))?;
                fixed.push(file.display().to_string());
            }
        }
    }
    Ok(fixed)
}

/// The set of bare item names for the given source, for reference validation.
pub(super) fn siblings_of_source(items: &[CatalogItem], source: &str) -> HashSet<String> {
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
pub(super) fn bare_names_of_source(items: &[CatalogItem], source: &str) -> HashSet<String> {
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
pub(in crate::review) fn review_item_files(item: &CatalogItem) -> Vec<PathBuf> {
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
pub(super) fn path_remainder(after_close: &str) -> Option<String> {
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
pub(in crate::review) fn referenced_source_files<'a>(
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
