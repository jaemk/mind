//! Claude plugin scanning: a plugin's components, its flat command/workflow items, and a marketplace's in-repo plugins.

use super::*;

/// Scan a plugin root for the four components a plugin and `mind` share:
/// skills, agents, commands, and workflows (MKT-3, MKT-18, WF-40).
///
/// A plugin's component layout matches `mind`'s convention layout (DSC-10,
/// DSC-11, DSC-14, WF-2): `skills/<name>/SKILL.md` -> Skill, `agents/<name>.md`
/// -> Agent, `commands/<name>.md` -> Command, `workflows/<name>.js` -> Workflow.
/// Rules and tools have no plugin equivalent and are not emitted, and a plugin
/// component with no `mind` equivalent (`hooks/`, `.mcp.json`, ...) is reported
/// instead ([`plugin_skipped_components`], MKT-4). The flat-skills knob and
/// `[source].roots` do not apply to a plugin.
pub(super) fn scan_plugin_components(
    plugin_root: &Path,
    source: &Source,
    prefix: &Option<String>,
    out: &mut Vec<CatalogItem>,
) -> Result<()> {
    // Skills: skills/<name>/SKILL.md at the plugin root (DSC-10, MKT-3).
    let skills_dir = plugin_root.join(ItemKind::Skill.dir());
    scan_skills_in(&skills_dir, plugin_root, source, prefix, out)?;
    // Agents: agents/<name>.md at the plugin root (DSC-11, MKT-3).
    // NS-40: agent_harness_name reads frontmatter `name:` just as convention does.
    let agents_dir = plugin_root.join(ItemKind::Agent.dir());
    for entry in read_container_opt(&agents_dir)? {
        // spec: DSC-108 -- an `agents/<name>.md` is classified the same way here
        // as in the convention scan; a plugin layout is not a second answer to
        // whether a symlink is an item.
        if is_regular_file_nofollow(&entry)
            && entry.extension().is_some_and(|e| e == "md")
            && let Some(item) = make_item(
                plugin_root,
                source,
                prefix,
                ItemKind::Agent,
                entry.clone(),
                &entry,
            )?
        {
            out.push(item);
        }
    }
    // Commands and workflows: flat `commands/<name>.md` (DSC-14, MKT-18) and
    // `workflows/<name>.js` (WF-2, WF-40) at the plugin root. Both sit at mind's
    // own convention path, so they map like agents do.
    scan_plugin_flat_items(plugin_root, source, prefix, out)?;
    Ok(())
}

/// Scan the skills directly under `skills_dir`: each `<name>/SKILL.md`.
fn scan_skills_in(
    skills_dir: &Path,
    plugin_root: &Path,
    source: &Source,
    prefix: &Option<String>,
    out: &mut Vec<CatalogItem>,
) -> Result<()> {
    for entry in read_container_opt(skills_dir)? {
        let skill_md = entry.join("SKILL.md");
        // spec: DSC-108 -- classified exactly as the convention scan's skills
        // are: the rule is the scan's, not one layout's.
        if is_dir_nofollow(&entry)
            && is_regular_file_nofollow(&skill_md)
            && let Some(item) = make_item(
                plugin_root,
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
    Ok(())
}

/// Scan a plugin root's flat single-file components: `commands/<name>.md`
/// (MKT-18) and `workflows/<name>.js` (WF-40).
///
/// Shared by the single-plugin scan and the marketplace in-repo entry scan, so
/// both map a plugin's commands and workflows the same way. A missing directory
/// yields nothing (DSC-13). The scan is flat and extension-exact, per CMD-2 and
/// WF-2/WF-3; what it leaves behind is counted by [`unmapped_flat_entries`] so
/// the drop is not silent (MKT-4).
// spec: MKT-18 CMD-1 WF-40
pub(super) fn scan_plugin_flat_items(
    plugin_root: &Path,
    source: &Source,
    prefix: &Option<String>,
    out: &mut Vec<CatalogItem>,
) -> Result<()> {
    for kind in [ItemKind::Command, ItemKind::Workflow] {
        let ext = kind_extension(kind);
        let kind_dir = plugin_root.join(kind.dir());
        for entry in read_container_opt(&kind_dir)? {
            // spec: DSC-108 -- a plugin's flat components are classified the
            // same no-follow way as the convention scan's.
            if is_regular_file_nofollow(&entry)
                && entry.extension().is_some_and(|e| e == ext)
                && let Some(item) =
                    make_item(plugin_root, source, prefix, kind, entry.clone(), &entry)?
            {
                out.push(item);
            }
        }
    }
    Ok(())
}

/// Scan in-repo plugins declared in a marketplace manifest (MKT-14).
///
/// Each entry with [`plugin_manifest::PluginSource::InRepo`] is treated as a scan
/// root within the catalog repo. When an entry's `skills` array is non-empty, only
/// the listed leaf skill directories are scanned; otherwise `plugin_root/skills/` is
/// scanned conventionally. Agents are always scanned conventionally from
/// `plugin_root/agents/`. External entries are skipped — those are sub-melded by
/// `commands/`.
///
/// `outer_prefix`: the already-resolved effective prefix for the source (alias or
/// mindfile prefix, filtered to `None` when empty). `has_explicit_prefix`: true when
/// the consumer set an explicit override (even `""` to clear), used to decide whether
/// to fall back to the entry name as the default namespace prefix.
// spec: MKT-14
pub(super) fn scan_marketplace_in_repo_plugins(
    clone_root: &Path,
    source: &Source,
    manifest: plugin_manifest::MarketplaceManifest,
    outer_prefix: &Option<String>,
    has_explicit_prefix: bool,
    out: &mut Vec<CatalogItem>,
) -> Result<()> {
    // Pre-compute canonicalized clone root once for the path-traversal guard (H4).
    let canon_clone = clone_root
        .canonicalize()
        .unwrap_or_else(|_| clone_root.to_path_buf());

    let mut offered = Offered::default();
    for entry in manifest.into_entries() {
        // Only process in-repo entries; external ones are sub-melded by commands/.
        let inrepo_path = match &entry.source {
            plugin_manifest::PluginSource::InRepo { path } => path.clone(),
            plugin_manifest::PluginSource::External { .. }
            | plugin_manifest::PluginSource::Unsupported { .. } => continue,
        };

        // 1. Compute the plugin root.
        //    clone_root.join("./") normalizes to clone_root on all platforms.
        let plugin_root = clone_root.join(&inrepo_path);

        // H4 (MKT-14, MKT-9): path-traversal guard -- skip entries whose resolved
        // plugin_root escapes the clone root, including paths traversed via symlinks.
        // Same "skip silently" tolerance as the scan-root guard uses "skip silently" for
        // an unresolvable path; here we also skip rather than error to keep resilience.
        let Ok(canon_plugin) = plugin_root.canonicalize() else {
            continue; // non-existent or unresolvable -- skip silently
        };
        if !canon_plugin.starts_with(&canon_clone) {
            continue; // plugin_root escapes the clone -- skip silently
        }

        // 2. Compute the effective prefix (MKT-5 / MKT-8 / MKT-13).
        //    M5a (MKT-14): strip ANSI from the entry name before using as a prefix
        //    to prevent terminal injection from catalog-controlled content.
        let entry_name = crate::sanitize::strip_ansi(entry.name.trim());

        let plugin_prefix = if has_explicit_prefix {
            // Consumer set an explicit namespace override (MKT-13).  Per-plugin
            // namespacing (MKT-8) still applies regardless; outer_prefix layers on
            // top when present.
            match outer_prefix {
                Some(p) if namespace::is_safe_prefix_component(&entry_name) => {
                    // outer_prefix:entry_name combined; items end up outer:entry:name.
                    Some(format!("{p}:{entry_name}"))
                }
                Some(p) => {
                    // The entry name cannot be part of a name (MKT-8); use outer alone.
                    Some(p.clone())
                }
                // Outer prefix explicitly cleared (namespace=""); per-plugin prefix
                // (entry name) is still intact per MKT-13.
                None => entry_name_prefix(&entry_name),
            }
        } else {
            // No override; use entry name as default namespace prefix (MKT-8).
            entry_name_prefix(&entry_name)
        };

        // 3. Scan skills.
        let start = out.len();
        if !entry.skills.is_empty() {
            // Explicit skill paths, relative to plugin_root: each is a skill's
            // own dir, or a dir of skills. A path that holds neither is skipped
            // silently (same tolerance as scan_plugin_components).
            for skill_path in &entry.skills {
                let skill_dir = plugin_root.join(skill_path);
                let skill_md = skill_dir.join("SKILL.md");
                // spec: MKT-14 -- an intermediate symlink can carry the path
                // out of the clone even though the leaf is a real dir; hold it
                // to the same containment as the plugin root.
                let Ok(canon_skill) = skill_dir.canonicalize() else {
                    continue;
                };
                if !canon_skill.starts_with(&canon_clone) {
                    continue;
                }
                // spec: DSC-108 -- no-follow, as in every other scan route.
                if !is_dir_nofollow(&skill_dir) {
                    continue;
                }
                if !is_regular_file_nofollow(&skill_md) {
                    scan_skills_in(&skill_dir, &plugin_root, source, &plugin_prefix, out)?;
                    continue;
                }
                if let Some(item) = make_item(
                    &plugin_root,
                    source,
                    &plugin_prefix,
                    ItemKind::Skill,
                    skill_dir,
                    &skill_md,
                )? {
                    out.push(item);
                }
            }
        } else {
            // No explicit skills array: scan plugin_root/skills/ conventionally.
            let skills_dir = plugin_root.join(ItemKind::Skill.dir());
            scan_skills_in(&skills_dir, &plugin_root, source, &plugin_prefix, out)?;
        }

        // 4. Scan agents and commands (always): agents/<name>.md and
        //    commands/<name>.md at the plugin root (DSC-11, DSC-14, MKT-3,
        //    MKT-18). Neither is ever narrowed by the entry's explicit `skills`
        //    list, which only ever names skill directories.
        let agents_dir = plugin_root.join(ItemKind::Agent.dir());
        for agent_path in read_container_opt(&agents_dir)? {
            // spec: DSC-108
            if is_regular_file_nofollow(&agent_path)
                && agent_path.extension().is_some_and(|e| e == "md")
                && let Some(item) = make_item(
                    &plugin_root,
                    source,
                    &plugin_prefix,
                    ItemKind::Agent,
                    agent_path.clone(),
                    &agent_path,
                )?
            {
                out.push(item);
            }
        }
        scan_plugin_flat_items(&plugin_root, source, &plugin_prefix, out)?;

        let plugin = (!entry_name.is_empty()).then_some(entry_name);
        for mut item in out.split_off(start) {
            item.plugin = plugin.clone();
            if offered.take(source, &item) {
                out.push(item);
            }
        }
    }
    Ok(())
}

/// What the entries of a marketplace scanned so far offer.
#[derive(Default)]
struct Offered {
    files: std::collections::HashSet<(ItemKind, PathBuf)>,
    names: std::collections::HashSet<(ItemKind, String)>,
}

impl Offered {
    /// Whether `item` is one more item. A file an earlier entry offers is that
    /// entry's item: entries sharing a root, each listing its own `skills`, all
    /// reach the root's agents and commands. Another file whose name is taken is
    /// dropped with a warning.
    // spec: MKT-23
    fn take(&mut self, source: &Source, item: &CatalogItem) -> bool {
        let file = item
            .path
            .canonicalize()
            .unwrap_or_else(|_| item.path.clone());
        if !self.files.insert((item.kind, file)) {
            return false;
        }
        let fresh = self.names.insert((item.kind, item.effective_name()));
        if !fresh {
            warn_dropped(
                source,
                &item.display_key(),
                "the marketplace already offers another item of that name",
            );
        }
        fresh
    }
}

/// A marketplace entry name as the default prefix for its items (MKT-8), or
/// `None` when it cannot be one: empty, not a safe path component (NS-28), or
/// a kind word (NS-25), which would make `command:foo` read as a kind-qualified
/// ref. Falling back to no prefix keeps the entry installable. The NS-29
/// extended list is not applied: it gates prefixes a user types, and a
/// generated name such as `plugin` stays usable.
fn entry_name_prefix(entry_name: &str) -> Option<String> {
    (!entry_name.is_empty()
        && namespace::is_safe_prefix_component(entry_name)
        && ItemKind::parse(entry_name).is_none())
    .then(|| entry_name.to_string())
}

/// Count unsupported Claude plugin components present at a plugin root (MKT-4).
///
/// Checks for the directory-based component with no `mind` equivalent
/// (`hooks/`) and a `.mcp.json` file (mcpServers). Manifest-declared keys beyond
/// these (lsp servers, monitors, themes, output styles) are not counted here
/// because they leave no directory marker — they would require re-parsing the
/// manifest. This is a dir-based heuristic; commands/meld.rs calls it at meld time
/// and prints the summary via `SkippedComponents::summary`.
///
/// spec: MKT-18 WF-40 -- a `commands/<name>.md` or `workflows/<name>.js` file
/// is NOT counted: it maps to the `command` or `workflow` kind and is
/// installed, so reporting it as skipped would be a lie in the one message
/// whose job is to say what was dropped.
/// spec: MKT-4 -- but an entry those scans do NOT map (both are flat and
/// extension-exact, CMD-2 and WF-2/WF-3) is counted, so a nested
/// `commands/frontend/component.md`, a `commands/do.sh`, or a
/// `workflows/deploy.ts` is reported rather than dropped in silence.
pub fn plugin_skipped_components(plugin_root: &Path) -> plugin_manifest::SkippedComponents {
    let mut sc = plugin_manifest::SkippedComponents::default();
    if plugin_root.join("hooks").is_dir() {
        sc.hooks = 1;
    }
    if plugin_root.join(".mcp.json").is_file() {
        sc.mcp_servers = 1;
    }
    sc.commands = unmapped_flat_entries(
        &plugin_root.join(ItemKind::Command.dir()),
        kind_extension(ItemKind::Command),
    );
    sc.workflows = unmapped_flat_entries(
        &plugin_root.join(ItemKind::Workflow.dir()),
        kind_extension(ItemKind::Workflow),
    );
    sc
}

/// How many entries of a plugin's `commands/` or `workflows/` directory the
/// flat, extension-exact scan ([`scan_plugin_flat_items`]) leaves behind: every
/// subdirectory (the nested `commands/<group>/<name>.md` layout the harness
/// allows, CMD-2) and every file with the wrong extension. One count per
/// immediate entry, not per nested file: the entry is what the user sees in the
/// repo.
///
/// A dot-prefixed entry (`.gitkeep`, `.DS_Store`) is not counted: it is not a
/// component an author meant to publish, and reporting it as a dropped one
/// would make the note noise. A read failure counts nothing either: this is a
/// report, and it must not turn a permission error on one directory into a
/// failed meld.
// spec: MKT-4
pub(super) fn unmapped_flat_entries(dir: &Path, ext: &str) -> u32 {
    // spec: MKT-4 DSC-108 -- a symlinked `commands/`/`workflows/` folder is
    // never scanned (`read_container_opt`), so it is one unmapped entry; it is
    // not listed, since listing it would walk a directory outside the source.
    if is_symlink(dir) {
        return 1;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut n = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        if file_name(&path).starts_with('.') {
            continue;
        }
        // spec: DSC-108 MKT-4 -- "mapped" must mean exactly what the scan maps,
        // classified the same no-follow way. A symlinked `workflows/x.js` is not
        // an item (DSC-108), so counting it as mapped here would make it the one
        // thing MKT-4 exists to prevent: a component dropped in silence.
        let mapped = is_regular_file_nofollow(&path) && path.extension().is_some_and(|e| e == ext);
        if !mapped {
            n += 1;
        }
    }
    n
}
