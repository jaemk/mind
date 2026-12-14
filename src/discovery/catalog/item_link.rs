//! Item links: a deep tree/blob URL naming one skill, agent, rule, command, or workflow file, scanned as a single-item source (spec/item-link.md).

use super::*;

/// Whether an item-link path names a single FILE item rather than a skill
/// directory (LNK-20): any `.md` path, since a `.../SKILL.md` link has already
/// had its anchor segment stripped at parse (LNK-1).
pub(crate) fn is_file_link(item_path: &str) -> bool {
    item_path.ends_with(".md")
}

/// Whether an item-link path names a workflow's own file (LNK-20, WF-6): its
/// parent directory is `workflows/` AND its extension is `.js`, the shape the
/// convention scan calls a workflow (WF-1). A workflow is never a valid
/// item-link target -- a blob link takes a `.md` file, a tree link a skill
/// directory (LNK-20)
/// -- so `scan_item_link` uses this to tell "the path names a deliberately
/// unsupported kind" apart from "the path is simply wrong", raising
/// [`MindError::LinkKindNotSupported`] instead of the generic `LinkNotASkill`.
///
/// The parent check is what keeps the claim true: a `.js` anywhere else
/// (`lib/util.js`) is not a workflow and must not be called one. It is refused
/// too, by [`is_js_link_path`], but with a message that says only what mind
/// knows: the link form does not take a JavaScript file.
pub(super) fn is_workflow_link_path(item_path: &str) -> bool {
    let path = Path::new(item_path);
    let parent_is_workflows = path
        .parent()
        .and_then(|p| p.file_name())
        .is_some_and(|n| n == ItemKind::Workflow.dir());
    parent_is_workflows && is_js_link_path(item_path)
}

/// Whether an item-link path names a JavaScript file (LNK-20): a `.js`
/// extension, compared as the workflow scan compares it (WF-3).
pub(super) fn is_js_link_path(item_path: &str) -> bool {
    Path::new(item_path)
        .extension()
        .is_some_and(|e| e == kind_extension(ItemKind::Workflow))
}

/// Resolve a file link's kind (LNK-21), first hit wins: the consumer's explicit
/// kind, else the containing directory (`agents/`, `rules/`, `commands/`), else
/// the file's own frontmatter `kind:`.
///
/// Directory outranks frontmatter so a link installs the same item a whole-repo
/// meld would: a convention scan classifies by directory (DSC-11..14).
pub(super) fn resolve_file_link_kind(
    source: &Source,
    item_path: &str,
    file: &Path,
) -> Result<ItemKind> {
    let mismatch = |kind: ItemKind, reason: &str| MindError::LinkKindMismatch {
        source_name: source.name.clone(),
        path: item_path.to_string(),
        kind: kind.as_str().to_string(),
        reason: reason.to_string(),
    };
    // spec: LNK-21 step 1 -- `--kind` / the curator entry's `kind =`.
    if let Some(kind) = source.item_kind {
        if !is_file_kind(kind) {
            return Err(mismatch(
                kind,
                "the link names a file, and a skill or tool is a directory",
            ));
        }
        return Ok(kind);
    }
    // spec: LNK-21 step 2 -- the containing directory.
    if let Some(kind) = Path::new(item_path)
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|n| ItemKind::from_dir(&n.to_string_lossy()))
        .filter(|k| is_file_kind(*k))
    {
        return Ok(kind);
    }
    // spec: LNK-21 step 3 -- the file's own frontmatter `kind:`. DSC-91: read
    // through the size-capped text reader, not a raw `read_to_string`, so a
    // link to a huge attacker-hosted file cannot force an unbounded read here.
    let text = crate::discovery::frontmatter::text_capped(file)?;
    if let Some(declared) = crate::discovery::frontmatter::field(&text, "kind") {
        let kind = ItemKind::parse(declared.trim()).ok_or_else(|| MindError::LinkKindMismatch {
            source_name: source.name.clone(),
            path: item_path.to_string(),
            kind: crate::sanitize::strip_ansi(declared.trim()),
            reason: "not an item kind (expected agent, rule, or command); pass \
                     --kind <agent|rule|command> to override the frontmatter"
                .to_string(),
        })?;
        if !is_file_kind(kind) {
            return Err(mismatch(
                kind,
                "its frontmatter declares a directory kind, but the link names a file",
            ));
        }
        return Ok(kind);
    }
    Err(MindError::LinkKindUnresolved {
        source_name: source.name.clone(),
        path: item_path.to_string(),
    })
}

/// Whether a kind is one a single file can be (LNK-20): skills and tools are
/// directories.
pub(super) fn is_file_kind(kind: ItemKind) -> bool {
    matches!(kind, ItemKind::Agent | ItemKind::Rule | ItemKind::Command)
}

/// Catalog an item-link source instance (LNK-7): the one item at `item_path`,
/// a skill directory or a single file (LNK-20). The path was validated at parse
/// (LNK-10); the confinement re-check here guards a hand-edited sources.json.
pub(super) fn scan_item_link(
    clone_root: &Path,
    source: &Source,
    prefix: &Option<String>,
    item_path: &str,
    out: &mut Vec<CatalogItem>,
) -> Result<()> {
    let file_link = is_file_link(item_path);
    let bad_target = || {
        if file_link {
            MindError::LinkNotAFile {
                source_name: source.name.clone(),
                path: item_path.to_string(),
            }
        } else {
            MindError::LinkNotASkill {
                source_name: source.name.clone(),
                path: item_path.to_string(),
            }
        }
    };
    if !plugin_manifest::is_safe_manifest_path(item_path) {
        return Err(bad_target());
    }
    // Canonicalize the root FIRST and join onto that (rather than joining onto
    // `clone_root` and canonicalizing the result) so a non-existent `target`
    // still falls back to a path under `canon_root`: on a host where the temp
    // root itself is behind a symlink (e.g. macOS's `/tmp` -> `/private/tmp`),
    // canonicalizing only the existing side left a non-existent target's
    // fallback un-resolved, so it failed `starts_with` against the resolved
    // root and misreported as `LinkNotASkill`/`LinkNotAFile` instead of
    // reaching the shape-specific checks below.
    let canon_root = clone_root
        .canonicalize()
        .unwrap_or_else(|_| clone_root.to_path_buf());
    let target = canon_root.join(item_path);
    let canon = target.canonicalize().unwrap_or_else(|_| target.clone());
    if !canon.starts_with(&canon_root) {
        return Err(bad_target());
    }
    // The checks run on the canonical `target`; the item itself carries the
    // path under the clone root as the caller named it, like every other scan
    // path, so a symlinked temp root does not leak its resolved form into the
    // catalog.
    let item_path_abs = clone_root.join(item_path);
    let (kind, path, meta) = if file_link {
        // spec: DSC-108 -- no-follow, as the skill branch below: a symlinked
        // file is not an item (and LIFE-42 would refuse it at install).
        if !is_regular_file_nofollow(&target) {
            return Err(bad_target());
        }
        // spec: LNK-21 -- a file item is its own metadata anchor.
        let kind = resolve_file_link_kind(source, item_path, &target)?;
        (kind, item_path_abs.clone(), item_path_abs)
    } else {
        // spec: LNK-21 -- a directory link is always the skill reading, so an
        // explicit kind naming anything else is a mismatch.
        if let Some(kind) = source.item_kind.filter(|k| *k != ItemKind::Skill) {
            return Err(MindError::LinkKindMismatch {
                source_name: source.name.clone(),
                path: item_path.to_string(),
                kind: kind.as_str().to_string(),
                reason: "the link names a directory, which is always a skill".to_string(),
            });
        }
        let skill_md = target.join("SKILL.md");
        // spec: DSC-115 -- the skill dir and its anchor are classified
        // no-follow, as in the convention scan: a symlinked `SKILL.md` or
        // skill directory is not a skill.
        if !(is_dir_nofollow(&target) && is_regular_file_nofollow(&skill_md)) {
            if is_workflow_link_path(item_path) {
                return Err(MindError::LinkKindNotSupported {
                    source_name: source.name.clone(),
                    path: item_path.to_string(),
                });
            }
            // spec: WF-6 -- a `.js` outside `workflows/` is refused as well,
            // but as what it is: a JavaScript file the link form does not take.
            // Calling it a workflow would be a claim the path does not support.
            if is_js_link_path(item_path) {
                return Err(MindError::LinkNotLinkableFile {
                    source_name: source.name.clone(),
                    path: item_path.to_string(),
                });
            }
            return Err(bad_target());
        }
        let meta = item_path_abs.join("SKILL.md");
        (ItemKind::Skill, item_path_abs, meta)
    };
    if let Some(item) = make_item(clone_root, source, prefix, kind, path, &meta)? {
        out.push(item);
    }
    Ok(())
}
