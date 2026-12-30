//! The convention-layout scan and `[discover]` glob resolution.

use super::*;

/// Where convention discovery looks, for the messages about finding nothing.
pub(crate) const CONVENTION_PATHS: &str = "skills/<name>/SKILL.md, agents/<name>.md, \
     rules/<name>.md, commands/<name>.md, workflows/<name>.js, tools/<name>/";

/// Discover items by glob, relative to the repo root. Nested `sources` are
/// handled at meld time, not here.
pub(super) fn scan_globs(
    root: &Path,
    source: &Source,
    prefix: &Option<String>,
    discover: &Discover,
    out: &mut Vec<CatalogItem>,
) -> Result<()> {
    for skill_md in resolve_globs(root, &discover.skills, ItemKind::Skill)? {
        // The glob points at the SKILL.md; the item is its parent dir.
        // resolve_globs already validated the derived name (DSC-81/DSC-96), so
        // make_item's skip path is not expected to trigger here; handle it
        // anyway rather than assuming.
        if let Some(dir) = skill_md.parent()
            && let Some(item) = make_item(
                root,
                source,
                prefix,
                ItemKind::Skill,
                dir.to_path_buf(),
                &skill_md,
            )?
        {
            out.push(item);
        }
    }
    for (kind, globs) in [
        (ItemKind::Agent, &discover.agents),
        (ItemKind::Rule, &discover.rules),
        // spec: CMD-4 -- `[discover].commands` globs match the command FILE.
        // spec: WF-6 -- and `[discover].workflows` the workflow FILE, as the
        // agent, rule, and command globs do.
        (ItemKind::Command, &discover.commands),
        (ItemKind::Workflow, &discover.workflows),
    ] {
        for md in resolve_globs(root, globs, kind)? {
            if let Some(item) = make_item(root, source, prefix, kind, md.clone(), &md)? {
                out.push(item);
            }
        }
    }
    // Tool globs match the tool directory itself; its `TOOL.md` (if any) is the
    // metadata source.
    for dir in resolve_globs(root, &discover.tools, ItemKind::Tool)? {
        let meta = dir.join("TOOL.md");
        if let Some(item) = make_item(root, source, prefix, ItemKind::Tool, dir, &meta)? {
            out.push(item);
        }
    }
    // spec: RES-4 -- resource globs match the entry itself, a file or a
    // directory.
    for entry in resolve_globs(root, &discover.resources, ItemKind::Resource)? {
        if let Some(item) = make_item(
            root,
            source,
            prefix,
            ItemKind::Resource,
            entry.clone(),
            &entry,
        )? {
            out.push(item);
        }
    }
    Ok(())
}

/// Expand a kind's include globs, then drop anything its exclude globs match.
pub(super) fn resolve_globs(
    root: &Path,
    globs: &KindGlobs,
    kind: ItemKind,
) -> Result<Vec<PathBuf>> {
    let mut included = BTreeSet::new();
    for pattern in &globs.include {
        included.extend(glob_paths(root, pattern, kind)?);
    }
    let mut excluded = BTreeSet::new();
    for pattern in &globs.exclude {
        excluded.extend(glob_paths(root, pattern, kind)?);
    }
    Ok(included.difference(&excluded).cloned().collect())
}

/// The file extension a single-file kind's convention scan requires, without the
/// dot. A directory kind (skill, tool) reports `""` as a sentinel meaning "no
/// file extension applies"; that is safe only because every current caller in
/// this loop passes Agent/Rule/Command/Workflow, never Skill or Tool.
/// `Path::extension` is NOT guaranteed to never equal `""`: a file literally
/// named `foo.` (`Path::new("foo.").extension()`) is `Some("")`, so a Skill or
/// Tool arm added here later would need its own guard, not this sentinel.
///
/// spec: WF-3 -- `.js` for a workflow, `.md` for every other file kind.
pub(super) fn kind_extension(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::Agent | ItemKind::Rule | ItemKind::Command => "md",
        ItemKind::Workflow => "js",
        ItemKind::Skill | ItemKind::Tool | ItemKind::Resource => "",
    }
}

/// Convention scan: fixed `skills/`, `agents/`, `rules/`, `commands/`,
/// `workflows/`, `tools/`, and `resources/` directories.
///
/// When `flat_skills` is true (DSC-74), skills are instead found as bare-name
/// directories with a direct `SKILL.md` immediately under `root` (no `skills/`
/// container); the other kinds are found the same either way.
pub(super) fn scan_convention(
    root: &Path,
    source: &Source,
    prefix: &Option<String>,
    flat_skills: bool,
    out: &mut Vec<CatalogItem>,
) -> Result<()> {
    // spec: DSC-74 — flat layout: each immediate child directory of `root` that
    // contains a direct `SKILL.md` is a skill, taking the directory name as its
    // bare name. The scan is shallow (only `root`'s immediate children), and the
    // `SKILL.md` anchor disambiguates a skill dir from `agents/`, `rules/`, etc.
    // Otherwise (DSC-10) skills live under the `skills/` container.
    let skills_dir = if flat_skills {
        root.to_path_buf()
    } else {
        root.join(ItemKind::Skill.dir())
    };
    let skill_entries = if flat_skills {
        read_dir_opt(&skills_dir)?
    } else {
        read_container_opt(&skills_dir)?
    };
    for entry in skill_entries {
        let skill_md = entry.join("SKILL.md");
        // spec: DSC-108 -- no-follow for BOTH halves of the skill shape. A
        // symlinked anchor is the worse of the two: `SKILL.md` is the file whose
        // frontmatter becomes the item's description, so following it would
        // republish a linked-to file's `description:` into the catalog on top of
        // answering whether the path exists.
        if is_dir_nofollow(&entry)
            && is_regular_file_nofollow(&skill_md)
            && let Some(item) = make_item(root, source, prefix, ItemKind::Skill, entry, &skill_md)?
        {
            out.push(item);
        }
    }

    // spec: CMD-1 CMD-2 -- a command is a flat `commands/<name>.md`, the same
    // shape (and so the same scan) as an agent or a rule.
    // spec: WF-1 WF-2 WF-3 -- a workflow is the same shape again, flat under
    // `workflows/`, differing only in extension. `.js` is compared
    // case-sensitively, as the harness compares it: a `.JS`, `.mjs`, or `.ts`
    // sibling would never load, so mind does not discover it either.
    for kind in [
        ItemKind::Agent,
        ItemKind::Rule,
        ItemKind::Command,
        ItemKind::Workflow,
    ] {
        let ext = kind_extension(kind);
        let kind_dir = root.join(kind.dir());
        for entry in read_container_opt(&kind_dir)? {
            // spec: DSC-108 -- no-follow classification, so a symlink here is
            // not an item whatever it points at.
            if is_regular_file_nofollow(&entry)
                && entry.extension().is_some_and(|e| e == ext)
                && let Some(item) = make_item(root, source, prefix, kind, entry.clone(), &entry)?
            {
                out.push(item);
            }
        }
    }

    // Tools: every immediate subdirectory of `tools/` is a tool. Unlike a skill,
    // a tool needs no anchor file; its directory contents are the tool. An
    // optional `TOOL.md` carries `description`/`bin`/`build` (read in make_item).
    let tools_dir = root.join(ItemKind::Tool.dir());
    for entry in read_container_opt(&tools_dir)? {
        // spec: DSC-108 -- a tool needs no anchor file, so the directory
        // classification is the entire test of whether the item exists; a
        // symlink there is the oracle in its purest form.
        if is_dir_nofollow(&entry) && tool_anchor_ok(&entry) {
            let meta = entry.join("TOOL.md");
            if let Some(item) = make_item(root, source, prefix, ItemKind::Tool, entry, &meta)? {
                out.push(item);
            }
        }
    }

    // spec: RES-1 -- every immediate entry of `resources/` that is a regular
    // file or a directory, classified no-follow (DSC-108), and not a dot-entry
    // (`.gitkeep`, `.DS_Store`). Whether each is offered is decided after the
    // whole source is scanned (RES-3, `prune_unreferenced_resources`).
    let resources_dir = root.join(ItemKind::Resource.dir());
    for entry in read_container_opt(&resources_dir)? {
        if file_name(&entry).starts_with('.') {
            continue;
        }
        if (is_regular_file_nofollow(&entry) || is_dir_nofollow(&entry))
            && let Some(item) = make_item(
                root,
                source,
                prefix,
                ItemKind::Resource,
                entry.clone(),
                &entry,
            )?
        {
            out.push(item);
        }
    }
    Ok(())
}

/// Build a [`CatalogItem`], deriving its bare name from the path and its
/// description from `meta_file`'s frontmatter, then applying the prefix.
///
/// Returns `Ok(None)` -- skipping the item rather than failing the whole scan
/// -- when the derived name fails the DSC-96 safety check (a control
/// character or a security-blocked Unicode code point): unlike an explicit
/// `[[items]]` declaration (a hard error, since the author wrote the name),
/// a convention-derived name comes from an arbitrary filename in the source
/// tree, so one hostile file should not make an otherwise-good repo
/// un-meldable. A warning is printed to stderr so the skip is not silent.
/// `build_item` skips on the same terms when the item's own `mind.toml` is
/// unreadable (DSC-98).
///
/// spec: DSC-91 -- bubbles a size-cap failure from `build_item`'s capped
/// frontmatter read.
pub(super) fn make_item(
    root: &Path,
    source: &Source,
    prefix: &Option<String>,
    kind: ItemKind,
    path: PathBuf,
    meta: &Path,
) -> Result<Option<CatalogItem>> {
    let bare = name_of(kind, &path);
    make_named_item(root, source, prefix, kind, bare, path, meta, None)
}

/// The bare name an item of `kind` has from its path.
pub(super) fn name_of(kind: ItemKind, path: &Path) -> String {
    match kind {
        // Directory-shaped items take the directory name; file items the stem.
        ItemKind::Skill | ItemKind::Tool => file_name(path),
        // spec: RES-2 -- a resource keeps its full file name, extension
        // included, so `allowlist.json` and `allowlist.yaml` stay distinct.
        ItemKind::Resource => file_name(path),
        // spec: WF-1 WF-21 -- a workflow's name is its file stem, as for every
        // other file-shaped kind, and NOT its `meta.name` (WF-20).
        ItemKind::Agent | ItemKind::Rule | ItemKind::Command | ItemKind::Workflow => path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default(),
    }
}

/// [`make_item`] for an item a plugin manifest may name itself, and describe
/// (MKT-26, MKT-28).
#[allow(clippy::too_many_arguments)]
pub(super) fn make_named_item(
    root: &Path,
    source: &Source,
    prefix: &Option<String>,
    kind: ItemKind,
    bare: String,
    path: PathBuf,
    meta: &Path,
    description: Option<String>,
) -> Result<Option<CatalogItem>> {
    // spec: DSC-96 DSC-102
    if !is_safe_item_name(&bare) {
        warn_dropped(
            source,
            &format!("{} '{}'", kind.as_str(), crate::sanitize::strip_ansi(&bare)),
            &format!("unsafe item name: {ITEM_NAME_RULE}"),
        );
        return Ok(None);
    }
    // Convention discovery carries no overrides, but for a plugin manifest's
    // description: every field falls back to the item's own declaration sites
    // (HOOK-131/132: its directory manifest, else its frontmatter). `root` is
    // the scan root this item was found under, or for a plugin's component the
    // clone root: the one directory whose `mind.toml` could be the source's own.
    build_item(
        source,
        prefix,
        kind,
        bare,
        path,
        meta,
        ItemOverrides {
            description,
            manifest_dir: Some(root),
            ..ItemOverrides::default()
        },
    )
}

/// The file whose frontmatter describes an item (SKILL.md for a skill, TOOL.md
/// for a tool, the item file itself for an agent/rule). The file may be absent
/// for a tool (it is optional), in which case frontmatter reads yield `None`.
pub(super) fn meta_file(kind: ItemKind, path: &Path) -> PathBuf {
    match kind {
        ItemKind::Skill => path.join("SKILL.md"),
        ItemKind::Tool => path.join("TOOL.md"),
        // A workflow has no frontmatter file either; its own `.js` is what
        // `build_item` reads, for the `meta` object rather than a `---` block
        // (WF-4, WF-5).
        ItemKind::Agent | ItemKind::Rule | ItemKind::Command | ItemKind::Workflow => {
            path.to_path_buf()
        }
        // spec: RES-5 -- never read: `build_item` skips the metadata read for a
        // resource, whose content is data rather than a frontmatter header.
        ItemKind::Resource => path.to_path_buf(),
    }
}
