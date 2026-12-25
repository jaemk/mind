//! The `mind.toml` layers of a scan: `[[items]]` declarations, `[discover]` roots, and `meld --add-root` roots composed with them.

use super::*;

/// Scan the authoritative discovery layer for a source: an authoritative
/// `mind.toml` (DSC-3), a `.claude-plugin/` manifest (MKT-2/MKT-14), or the
/// convention scan (DSC-10..13), in that precedence.
///
/// Returns the effective prefix `--add-root` items should install under
/// (DSC-86): the single-plugin arm's plugin-name default when that arm ran,
/// else the outer source prefix unchanged. A marketplace's per-entry
/// namespaces never apply (there is no single entry to attribute an added
/// root to).
pub(super) fn scan_source_layers(
    clone_root: &Path,
    source: &Source,
    mindfile: &Option<MindToml>,
    prefix: &Option<String>,
    out: &mut Vec<CatalogItem>,
) -> Result<Option<String>> {
    match mindfile {
        Some(mt) if mt.is_authoritative() => {
            // spec: DSC-52 — authoritative mind.toml ignores scan roots entirely;
            // its paths are always repo-root-relative.
            // spec: DSC-53 — (kind, bare_name) uniqueness applies to [[items]]
            // declarations: two entries with the same kind+name are a DuplicateItem.
            let mut seen: std::collections::HashSet<(crate::kind::ItemKind, String)> =
                std::collections::HashSet::new();
            let base = out.len();
            for decl in &mt.items {
                // spec: DSC-98 -- a dropped item is simply not offered; the
                // rest of the declared inventory still is.
                let Some(item) = from_decl(clone_root, source, prefix, decl)? else {
                    continue;
                };
                let key = (item.kind, item.name.clone());
                if !seen.insert(key.clone()) {
                    return Err(MindError::DuplicateItem {
                        source_name: source.name.clone(),
                        kind: key.0,
                        name: key.1,
                    });
                }
                out.push(item);
            }
            // spec: DSC-34 DSC-130 -- a match a declaration already offers
            // under the same name is that item; the declaration wins.
            if let Some(discover) = &mt.discover {
                let canon = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
                let declared: std::collections::HashMap<_, _> = out[base..]
                    .iter()
                    .map(|it| ((it.kind, it.name.clone()), canon(&it.path)))
                    .collect();
                let mut found = Vec::new();
                scan_globs(clone_root, source, prefix, discover, &mut found)?;
                for item in found {
                    let key = (item.kind, item.name.clone());
                    if declared.get(&key).is_some_and(|p| *p == canon(&item.path)) {
                        continue;
                    }
                    if !seen.insert(key.clone()) {
                        return Err(MindError::DuplicateItem {
                            source_name: source.name.clone(),
                            kind: key.0,
                            name: key.1,
                        });
                    }
                    out.push(item);
                }
            }
            Ok(prefix.clone())
        }
        mt => {
            // MKT-15: an own-item scan layout means the repo's own items are
            // defined through convention at a chosen layout, so a co-present
            // `.claude-plugin/` manifest's own-item layer is suppressed and
            // convention discovery (honoring roots/flat-skills) runs instead. The
            // layout may come from the source's own mind.toml (`[source].roots` /
            // `[source].flat-skills`) OR from a consumer override persisted on the
            // source (`meld --root` / `--flat-skills`, DSC-51/DSC-75): both are the
            // same "define my own items by convention" signal, so a consumer flag
            // is not a silent no-op on a manifest source. A bare
            // `[discover].sources` list is a curator directive, NOT an own-item
            // directive, so it does not suppress the manifest (MKT-16): the
            // manifest still supplies the immediate source's items and the curator
            // layer composes on top (handled at meld time in commands/meld.rs). (The
            // authoritative `[[items]]`/`[discover]`-glob case never reaches this
            // arm; it is handled by the `is_authoritative()` arm above.)
            let suppress_manifest = source.roots.is_some()
                || source.flat_skills
                || mt.as_ref().is_some_and(|m| m.declares_scan_layout());

            // MKT-1/MKT-2: Single-plugin discovery layer.
            //
            // Check for `.claude-plugin/plugin.json` at the clone root BEFORE
            // falling back to convention discovery. When present (and not suppressed
            // by MKT-15), the plugin manifest is the authoritative item source and
            // convention discovery is skipped (MKT-2). A
            // `.claude-plugin/marketplace.json` (catalog super-source) is handled by
            // commands/meld.rs at meld time for external entries; in-repo entries are
            // scanned directly here (MKT-14).
            //
            // The "found and ignored" NOTE (for both the authoritative and the
            // MKT-15 scan-layout suppression cases) is commands/meld.rs's
            // responsibility; catalog stays quiet (MKT-2).
            if !suppress_manifest
                && let Some(plugin_path) = plugin_manifest::find_plugin_manifest(clone_root)
            {
                // Load the plugin manifest; a parse error propagates as MindToml (MKT-9).
                let manifest = plugin_manifest::load_plugin_manifest(&plugin_path)?;

                // Effective prefix (MKT-5): alias > mind.toml [source].namespace > plugin name.
                // The `prefix` variable above already resolved alias and mindfile prefix.
                // If it is still `None` AND no explicit override was declared, use the
                // plugin name as the default prefix. An explicitly-empty alias or mindfile
                // prefix suppresses the plugin-name fallback (user intentionally cleared it).
                let plugin_prefix = if source.alias.is_some()
                    || mt.as_ref().and_then(|m| m.source.prefix.as_ref()).is_some()
                {
                    // A prefix was explicitly set (possibly to "" = cleared). Respect it.
                    prefix.clone()
                } else {
                    // No explicit prefix; try the plugin name as the default (MKT-5).
                    let plugin_name = manifest.name.trim().to_string();
                    // Resilience (NS-25): if the plugin name is a reserved kind word
                    // (e.g. "skill", "agent"), do NOT use it as a prefix. Prefer
                    // silently falling through to no prefix over making the whole source
                    // un-meldable -- a plugin you don't control should not block install.
                    match namespace::validate_prefix(&plugin_name) {
                        Ok(()) if !plugin_name.is_empty() => Some(plugin_name),
                        _ => None,
                    }
                };

                // MKT-3: map skills/<n>/SKILL.md -> Skill, agents/<n>.md -> Agent.
                // Flat-skills and [source].roots knobs do NOT apply to a plugin.
                scan_plugin_components(clone_root, source, &plugin_prefix, out)?;

                // MKT-6/DSC-32: The plugin-level `description` describes the source
                // (not each item); recording it on the Source is commands/meld.rs's job.
                // Per-item descriptions continue to come from frontmatter.

                // spec: DSC-86 -- add-root items share the plugin's namespace.
                return Ok(plugin_prefix);
            }

            // MKT-14: Check for a marketplace.json AFTER plugin.json (plugin.json wins
            // if both are present) and BEFORE the convention fallback. In-repo entries
            // are scanned as roots within this repo; external entries are skipped here
            // (they are sub-melded by commands/). The marketplace is authoritative
            // for the immediate source: when found (and not suppressed by MKT-15),
            // convention discovery is skipped. MKT-15: a mind.toml scan layout
            // suppresses only the manifest's own-item (in-repo plugin) layer; the
            // marketplace's external curator entries still compose (commands/).
            if !suppress_manifest
                && let Some(marketplace_path) =
                    plugin_manifest::find_marketplace_manifest(clone_root)
            {
                let manifest = plugin_manifest::load_marketplace_manifest(&marketplace_path)?;
                // Detect whether the consumer set an explicit prefix override (even ""
                // to clear it). Used to distinguish "no override → use entry name as
                // the default prefix" from "override set → respect it".
                let has_explicit_prefix = source.alias.is_some()
                    || mt.as_ref().and_then(|m| m.source.prefix.as_ref()).is_some();
                scan_marketplace_in_repo_plugins(
                    clone_root,
                    source,
                    manifest,
                    prefix,
                    has_explicit_prefix,
                    out,
                )?;
                // Marketplace is authoritative (MKT-2 / MKT-14); per-entry
                // namespaces do not reach add-root items (DSC-86).
                return Ok(prefix.clone());
            }

            // No plugin manifest found; fall through to the existing convention scan.

            // spec: DSC-50 / DSC-51 — resolve the effective scan roots:
            //   source.roots (--root override) wins; else mindfile [source].roots;
            //   else implicit single root of the repo root.
            let effective_roots: Vec<String> = source
                .roots
                .clone()
                .or_else(|| mt.as_ref().and_then(|m| m.source.roots.clone()))
                .unwrap_or_else(|| vec![".".to_string()]);

            // Validate each root: must exist as a directory inside the clone and
            // must not be absolute or escape the clone via `..`.
            for r in &effective_roots {
                validate_scan_root(clone_root, r, &source.name)?;
            }

            // spec: DSC-74 — resolve the effective flat-skills setting: the
            // consumer `--flat-skills` override (STO-44) wins; else the source's
            // own `[source].flat-skills`; else false (the DSC-10 container layout).
            let flat_skills =
                source.flat_skills || mt.as_ref().map(|m| m.source.flat_skills).unwrap_or(false);

            // spec: DSC-53 — scan each root and union the results. Detect a
            // (kind, bare_name) collision within this source.
            let pre_scan_len = out.len();
            for r in &effective_roots {
                let scan_root = join_root(clone_root, r);
                scan_convention(&scan_root, source, prefix, flat_skills, out)?;
            }
            // Check for duplicates among items contributed by this source.
            let new_items = &out[pre_scan_len..];
            let mut seen: std::collections::HashSet<(crate::kind::ItemKind, String)> =
                std::collections::HashSet::new();
            for item in new_items {
                let key = (item.kind, item.name.clone());
                if !seen.insert(key.clone()) {
                    return Err(MindError::DuplicateItem {
                        source_name: source.name.clone(),
                        kind: key.0,
                        name: key.1,
                    });
                }
            }
            Ok(prefix.clone())
        }
    }
}

/// `clone_root` joined with a scan root, without the `.` of a root such as `.`
/// or `./sub`, which would show in every path under it.
fn join_root(clone_root: &Path, root: &str) -> PathBuf {
    clone_root.join(root).components().collect()
}

/// Validate a convention scan root: not absolute, inside the clone (no `..`
/// escape, including via symlinks), and an existing directory. Shared by the
/// effective-roots scan (DSC-52) and the `--add-root` scan (DSC-84).
pub(super) fn validate_scan_root(clone_root: &Path, root: &str, source_name: &str) -> Result<()> {
    let invalid = || MindError::InvalidRoot {
        source_name: source_name.to_string(),
        root: root.to_string(),
    };
    if Path::new(root).is_absolute() {
        return Err(invalid());
    }
    let full = clone_root.join(root);
    // Reject paths that try to escape via `..`.
    if !full
        .canonicalize()
        .unwrap_or_else(|_| full.clone())
        .starts_with(
            clone_root
                .canonicalize()
                .unwrap_or_else(|_| clone_root.to_path_buf()),
        )
    {
        return Err(invalid());
    }
    if !full.is_dir() {
        return Err(invalid());
    }
    Ok(())
}

/// Convention-scan the consumer's `--add-root` roots and union the results
/// with the items the authoritative layer contributed (DSC-84..86, MKT-17).
///
/// Each added root is scanned in BOTH skill layouts at once - the `skills/`
/// container (DSC-10) and flat bare-name directories (DSC-74) - since the
/// SKILL.md anchor disambiguates them and a `--flat-skills` override cannot be
/// combined with composition (it suppresses a plugin manifest, MKT-15). Agent,
/// rule, and tool discovery under each root is the usual convention.
pub(super) fn scan_add_roots(
    clone_root: &Path,
    source: &Source,
    prefix: &Option<String>,
    base_start: usize,
    out: &mut Vec<CatalogItem>,
) -> Result<()> {
    let Some(add_roots) = source.add_roots.as_ref().filter(|r| !r.is_empty()) else {
        return Ok(());
    };
    // spec: DSC-84 -- the InvalidRoot rules match --root.
    for r in add_roots {
        validate_scan_root(clone_root, r, &source.name)?;
    }
    let canon = |p: &Path| -> PathBuf { p.canonicalize().unwrap_or_else(|_| p.to_path_buf()) };
    let base_paths: std::collections::HashSet<PathBuf> =
        out[base_start..].iter().map(|it| canon(&it.path)).collect();
    let add_start = out.len();
    for r in add_roots {
        let root = join_root(clone_root, r);
        // Flat pass (skills as bare child dirs) plus agents/rules/tools ...
        scan_convention(&root, source, prefix, true, out)?;
        // ... and the containered skills/ pass. The two cannot overlap: a
        // `skills` child dir is only a flat skill if it holds a direct
        // SKILL.md, in which case it has no skill subdirs of its own.
        let skills_dir = root.join(ItemKind::Skill.dir());
        for entry in read_container_opt(&skills_dir)? {
            let skill_md = entry.join("SKILL.md");
            // spec: DSC-108 -- classified no-follow, as the convention scan
            // does: a symlinked skill dir or anchor would read a file outside
            // the clone into the catalog.
            if is_dir_nofollow(&entry)
                && is_regular_file_nofollow(&skill_md)
                && let Some(item) = make_item(
                    clone_root,
                    source,
                    prefix,
                    ItemKind::Skill,
                    entry,
                    &skill_md,
                )?
            {
                out.push(item);
            }
        }
    }
    // spec: DSC-85 -- drop add-root items the authoritative layer already
    // contributed (same on-disk path); the layer's entry wins, keeping its
    // namespace and metadata.
    let mut added: Vec<CatalogItem> = out.split_off(add_start);
    added.retain(|it| !base_paths.contains(&canon(&it.path)));
    // spec: DSC-87/DSC-89 -- two add-root passes can surface the SAME on-disk
    // item AS THE SAME KIND (e.g. `--add-root . --add-root skills` both finding
    // `skills/foo` as a Skill, one via the skills/ container pass and one via
    // the flat-skills pass). That is a same-(kind, path) overlap, not a name
    // collision, so keep exactly one entry per (kind, canonical path) among the
    // added items rather than letting both survive to the (kind, effective-name)
    // uniqueness check below and error out. The key includes `kind` (DSC-89): a
    // single on-disk path can legitimately contribute up to one item PER KIND --
    // e.g. `tools/foo/` (a Tool, no anchor file required) that also carries a
    // `SKILL.md` (a Skill) surfaces as both when reached by different add-roots
    // (`--add-root .` finds it via the tools/ pass, `--add-root tools` finds it
    // via the flat-skills pass); keying on path alone would silently drop
    // whichever kind lost the race.
    let mut seen_add_paths: std::collections::HashSet<(ItemKind, PathBuf)> =
        std::collections::HashSet::new();
    added.retain(|it| seen_add_paths.insert((it.kind, canon(&it.path))));
    out.extend(added);
    // spec: DSC-85 -- (kind, effective name) uniqueness across the source's
    // whole offering (authoritative layer + added roots).
    let mut seen: std::collections::HashSet<(ItemKind, String)> = std::collections::HashSet::new();
    for item in &out[base_start..] {
        let key = (item.kind, item.effective_name());
        if !seen.insert(key.clone()) {
            return Err(MindError::DuplicateItem {
                source_name: source.name.clone(),
                kind: key.0,
                name: key.1,
            });
        }
    }
    Ok(())
}

/// Classify an `[[items]]` declared path WITHOUT following or opening it
/// (DSC-108, DSC-73). `Ok(true)` keeps the item; `Ok(false)` drops it after a
/// warning (DSC-129): nothing is there, or what is there is not an item of
/// `kind`. A path whose canonical form leaves the clone (reached through a
/// symlinked parent directory) is a hard error, the way an escaping
/// `[discover]` glob match is (DSC-81).
///
/// spec: DSC-73 DSC-108 DSC-129
pub(super) fn declared_path_is_own(
    root: &Path,
    source: &Source,
    kind: ItemKind,
    rel: &str,
    path: &Path,
    safe_name: &str,
) -> Result<bool> {
    let md = std::fs::symlink_metadata(path);
    // The final component is the repo's own entry; an intermediate symlinked
    // directory can still carry it outside the clone.
    if md.as_ref().is_ok_and(|m| !m.file_type().is_symlink()) {
        let canon_root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
        let canon = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        if !canon.starts_with(&canon_root) {
            return Err(MindError::MindToml {
                path: root.join("mind.toml"),
                msg: format!(
                    "item '{safe_name}' path '{}' resolves outside the repo root",
                    crate::sanitize::strip_ansi(rel)
                ),
            });
        }
    }
    let Some(problem) = declared_path_problem(kind, rel, path, md.ok()) else {
        return Ok(true);
    };
    warn_dropped(
        source,
        &format!("{} '{safe_name}'", kind.as_str()),
        &format!(
            "its [[items]] path {}",
            crate::sanitize::strip_ansi(&problem)
        ),
    );
    Ok(false)
}

/// The item path a declared `path` names: itself, or for a skill declared by
/// its `SKILL.md` the directory that holds the file.
// spec: DSC-129
fn item_path_of(kind: ItemKind, declared: &str) -> &str {
    if kind != ItemKind::Skill {
        return declared;
    }
    match declared.strip_suffix("SKILL.md") {
        Some("") => ".",
        Some(dir) if dir.ends_with('/') => dir,
        _ => declared,
    }
}

/// What stops the declared path `rel` from being an item of `kind`, starting
/// with the path it is about, or `None` when it is one.
///
/// spec: DSC-129
fn declared_path_problem(
    kind: ItemKind,
    rel: &str,
    path: &Path,
    md: Option<std::fs::Metadata>,
) -> Option<String> {
    let Some(ft) = md.map(|m| m.file_type()) else {
        return Some(format!("'{rel}' does not exist"));
    };
    if ft.is_symlink() {
        return Some(format!("'{rel}' is a symlink"));
    }
    if !ft.is_file() && !ft.is_dir() {
        return Some(format!("'{rel}' is not a regular file"));
    }
    match kind {
        // spec: RES-4 -- a declared resource is a file or a directory, like the
        // entry a convention scan would find (RES-1); it has no anchor to check.
        ItemKind::Resource => None,
        ItemKind::Agent | ItemKind::Rule | ItemKind::Command | ItemKind::Workflow => ft
            .is_dir()
            .then(|| format!("'{rel}' is a directory, not the {}'s file", kind.as_str())),
        ItemKind::Skill | ItemKind::Tool => {
            if ft.is_file() {
                return Some(format!(
                    "'{rel}' is a file, not the {}'s directory",
                    kind.as_str()
                ));
            }
            let anchor = meta_file(kind, path);
            let shown = format!("{}/{}", rel.trim_end_matches('/'), file_name(&anchor));
            match std::fs::symlink_metadata(&anchor) {
                Ok(m) if m.file_type().is_symlink() => Some(format!("'{shown}' is a symlink")),
                Ok(m) if !m.file_type().is_file() => {
                    Some(format!("'{shown}' is not a regular file"))
                }
                Ok(_) => None,
                Err(_) if kind == ItemKind::Skill => Some(format!("'{shown}' does not exist")),
                Err(_) => None,
            }
        }
    }
}

/// Build a catalog item from an explicit `[[items]]` declaration.
///
/// `Ok(None)` means the item was dropped with a warning (DSC-98), exactly as in
/// [`make_item`]: a declared item is not exempt, since the manifest it cannot
/// read is the item's own, not the one that declared it.
pub(super) fn from_decl(
    root: &Path,
    source: &Source,
    prefix: &Option<String>,
    decl: &ItemDecl,
) -> Result<Option<CatalogItem>> {
    // DSC-95: `decl.*` fields are source-controlled and are echoed back in these
    // rejection messages, so sanitize each before it reaches stderr.
    let safe_name = crate::sanitize::strip_ansi(&decl.name);
    let kind = ItemKind::parse(&decl.kind).ok_or_else(|| MindError::MindToml {
        path: root.join("mind.toml"),
        msg: format!(
            "unknown item kind '{}' for '{}'",
            crate::sanitize::strip_ansi(&decl.kind),
            safe_name
        ),
    })?;
    // DSC-71/DSC-72: a melded source's `name` and `link` flow into filesystem
    // paths (the store key and the per-home symlink), so reject any value that
    // could escape its kind directory or the agent home before it is used.
    if !is_safe_item_name(&decl.name) {
        return Err(MindError::MindToml {
            path: root.join("mind.toml"),
            msg: format!(
                "item name '{safe_name}' is unsafe: it must be a single path component (no '/', \
                 '\\', '.', '..', NUL, a control character, or a bidi/zero-width Unicode code point)"
            ),
        });
    }
    // spec: RES-5 RES-6 -- a resource is store-only with no exception: it is
    // data an item reads by token, never something an agent home offers.
    if kind == ItemKind::Resource && decl.link.is_some() {
        return Err(MindError::MindToml {
            path: root.join("mind.toml"),
            msg: format!(
                "`link` is not valid on a resource item ('{safe_name}'): a resource is store-only \
                 and reached by {{{{resources:{safe_name}}}}}"
            ),
        });
    }
    if let Some(link) = &decl.link {
        if !is_safe_link_rel(link) {
            return Err(MindError::MindToml {
                path: root.join("mind.toml"),
                msg: format!(
                    "item '{safe_name}' has an unsafe link '{}': it must be a relative path inside \
                     the agent home (no leading '/' or '~', no '..' component, no NUL)",
                    crate::sanitize::strip_ansi(link)
                ),
            });
        }
        // spec: DSC-97 -- confine the link target to a kind directory so a
        // source cannot plant a file at the agent-home root (e.g.
        // `settings.json`) or inside a harness's own config directory, and keep
        // `commands/` (which makes its contents invocable as `/<name>`) for
        // command items alone.
        if !is_confined_link_target(link, kind) {
            return Err(MindError::MindToml {
                path: root.join("mind.toml"),
                msg: format!(
                    "item '{safe_name}' has a link '{}' outside a kind directory: it must begin \
                     with 'skills/', 'agents/', 'rules/', 'commands/', 'workflows/', or 'tools/' (a \
                     link cannot place a file at the agent-home root or inside a harness's own \
                     config, e.g. 'settings.json'), and only a command may link into \
                     'commands/' and only a workflow into 'workflows/', since the harness offers \
                     or runs what it finds there",
                    crate::sanitize::strip_ansi(link)
                ),
            });
        }
    }
    // `bin` and `build` describe tooling, so they are valid only on a tool item.
    if kind != ItemKind::Tool && (decl.bin.is_some() || decl.build.is_some()) {
        return Err(MindError::MindToml {
            path: root.join("mind.toml"),
            msg: format!(
                "`bin`/`build` are only valid on a tool item, not '{}' ('{safe_name}')",
                crate::sanitize::strip_ansi(&decl.kind)
            ),
        });
    }
    // spec: DSC-73 — a [[items]] `path` must be a safe repo-root-relative path.
    // Reuse `is_safe_link_rel` (the same rule: relative, no `..`, no absolute or
    // `~`-rooted value, no NUL). Without this guard, `root.join` with an absolute
    // operand silently discards `root`, and a `..`-bearing path escapes the clone.
    if !is_safe_link_rel(&decl.path) {
        return Err(MindError::MindToml {
            path: root.join("mind.toml"),
            msg: format!(
                "item '{safe_name}' has an unsafe path '{}': must be a relative path inside the \
                 clone (no leading '/' or '~', no '..' component, no NUL)",
                crate::sanitize::strip_ansi(&decl.path)
            ),
        });
    }
    let rel = item_path_of(kind, &decl.path);
    let path = join_root(root, rel);
    // spec: DSC-109 -- a workflow IS one `.js` file (WF-1), and its own file is
    // the metadata file the scan reads (`meta_file`). A declared entry whose
    // path names a directory therefore has no `meta` to read, installs a whole
    // tree at a link target the harness tries to load as a script, and reports
    // a directory's size in `review`. The author wrote this path, so it is a
    // hard refusal here rather than a warn-and-skip. Classified no-follow
    // (DSC-108): a symlink is not a directory to this check; it is dropped at
    // scan by the DSC-108 guard below, never offered.
    if kind == ItemKind::Workflow
        && std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_dir())
    {
        return Err(MindError::MindToml {
            path: root.join("mind.toml"),
            msg: format!(
                "workflow item '{safe_name}' has a path '{}' that is a directory; a workflow is a \
                 single .js file, so the path must name that file",
                crate::sanitize::strip_ansi(&decl.path)
            ),
        });
    }
    // spec: DSC-108 DSC-73 -- a declared path is classified no-follow, like
    // every convention and glob match, before anything opens it.
    if !declared_path_is_own(root, source, kind, rel, &path, &safe_name)? {
        return Ok(None);
    }
    let meta = meta_file(kind, &path);
    // HOOK-86: resolve the item's full lifecycle hook list (scalar shorthand
    // folded ahead of the `[[items.hooks]]` array, validated).
    //
    // spec: HOOK-132 -- only a declaration that says something about hooks is
    // authoritative. One that says nothing leaves the item free to declare its
    // own (its directory manifest, else its frontmatter), so pass `None` rather
    // than an empty list, which would read as "declared: no hooks".
    let hooks = decl
        .declares_hooks()
        .then(|| decl.resolved_item_hooks(&root.join("mind.toml")))
        .transpose()?;
    build_item(
        source,
        prefix,
        kind,
        decl.name.clone(),
        path,
        &meta,
        ItemOverrides {
            description: decl.description.clone(),
            link: decl.link.clone(),
            bin: decl.bin.clone(),
            build: decl.build.clone(),
            hooks,
            ignore: decl.ignore.clone(),
            // An authoritative `[[items]]` path is always repo-root-relative
            // (DSC-52), so the source manifest that declared this item lives
            // exactly here.
            manifest_dir: Some(root),
        },
    )
}
