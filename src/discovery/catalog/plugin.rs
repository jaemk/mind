//! Claude plugin scanning: the plugins that define a source's items, and the items each has.

use super::*;

/// A plugin whose components are items of the source that ships it.
pub(super) struct Plugin {
    /// Its directory in the clone.
    pub(super) root: PathBuf,
    /// The namespace its items install under.
    prefix: Option<String>,
    /// Its name, in a source that ships a marketplace (MKT-23).
    name: Option<String>,
    /// The skill paths its marketplace entry lists, relative to `root`. An
    /// empty list means the `skills/` directory (MKT-14).
    skills: Vec<String>,
    /// Every key of its marketplace entry that `mind` does not read.
    pub(super) declared: serde_json::Map<String, serde_json::Value>,
}

/// The plugins that define a source's own items.
pub(super) struct PluginLayer {
    pub(super) plugins: Vec<Plugin>,
    /// The namespace of what an added root contributes (DSC-86). The one of the
    /// repo's own plugin; a marketplace entry's never applies, since there is no
    /// single entry to attribute an added root to.
    pub(super) prefix: Option<String>,
}

/// Whether the items of a whole-repo source are declared another way than by a
/// plugin manifest: by its `mind.toml`, or by the consumer's `--root` or
/// `--flat-skills`.
// spec: MKT-2 MKT-15
pub(super) fn declares_own_items(source: &Source, mindfile: Option<&MindToml>) -> bool {
    source.roots.is_some()
        || source.flat_skills
        || mindfile.is_some_and(|m| m.is_authoritative() || m.declares_scan_layout())
}

/// The plugin a source is, when a marketplace lists it in a directory of its
/// repo. An error when the clone has no such directory.
// spec: MKT-19
pub(super) fn listed_plugin(
    clone_root: &Path,
    source: &Source,
    prefix: &Option<String>,
) -> Result<Option<Plugin>> {
    let Some(path) = &source.plugin_path else {
        return Ok(None);
    };
    if !has_directory(clone_root, path) {
        return Err(MindError::PluginDirectoryMissing {
            source_name: source.name.clone(),
            path: path.clone(),
        });
    }
    Ok(Some(Plugin {
        root: clone_root.join(path),
        prefix: prefix.clone(),
        name: None,
        skills: Vec::new(),
        declared: Default::default(),
    }))
}

/// The plugins that define the items of `source`: the repo's own `plugin.json`,
/// then each in-repo entry of its `marketplace.json`. `None` when it ships
/// neither, or when its items are declared another way: by its `mind.toml`
/// (MKT-2, MKT-15), or by the consumer's `--root` or `--flat-skills`. A
/// `[discover].sources` list lists other repos, so it is not such a way (MKT-16).
///
/// `prefix` is the namespace the consumer or the `mind.toml` chose. External
/// entries, and the note about an ignored manifest, are `commands::meld`'s.
// spec: MKT-1 MKT-2 MKT-14 MKT-15 MKT-16
pub(super) fn own_plugins(
    clone_root: &Path,
    source: &Source,
    mindfile: Option<&MindToml>,
    prefix: &Option<String>,
) -> Result<Option<PluginLayer>> {
    if declares_own_items(source, mindfile) {
        return Ok(None);
    }
    let own = plugin_manifest::find_plugin_manifest(clone_root)
        .map(|path| plugin_manifest::load_plugin_manifest(&path))
        .transpose()?;
    let marketplace = plugin_manifest::find_marketplace_manifest(clone_root)
        .map(|path| plugin_manifest::load_marketplace_manifest(&path))
        .transpose()?;
    if own.is_none() && marketplace.is_none() {
        return Ok(None);
    }
    // Choosing no namespace, with an empty one, is a choice too.
    let chosen = source.alias.is_some() || mindfile.is_some_and(|m| m.source.prefix.is_some());
    let mut layer = PluginLayer {
        plugins: Vec::new(),
        prefix: prefix.clone(),
    };
    if let Some(own) = own {
        let name = own.name.trim();
        // spec: MKT-5 NS-25 -- a name that is a reserved word gives no
        // namespace: a plugin the user does not control stays installable.
        if !chosen {
            layer.prefix = namespace::validate_prefix(name)
                .is_ok()
                .then(|| name.to_string());
        }
        layer.plugins.push(Plugin {
            root: clone_root.to_path_buf(),
            prefix: layer.prefix.clone(),
            name: marketplace
                .is_some()
                .then(|| crate::sanitize::strip_ansi(name))
                .filter(|n| !n.is_empty()),
            skills: Vec::new(),
            declared: Default::default(),
        });
    }
    for entry in marketplace.into_iter().flat_map(|m| m.into_entries()) {
        let plugin_manifest::PluginSource::InRepo { path } = &entry.source else {
            continue;
        };
        // spec: MKT-14 MKT-9 -- one that is not there, or that a symlink takes
        // out of the clone, is skipped.
        if !has_directory(clone_root, path) {
            continue;
        }
        let root = clone_root.join(path);
        let name = crate::sanitize::strip_ansi(entry.name.trim());
        // spec: MKT-8 MKT-13 -- a chosen namespace goes in front of the entry's,
        // alone when the entry's name cannot be part of one.
        let plugin_prefix = match prefix {
            Some(outer) if namespace::is_safe_prefix_component(&name) => {
                Some(format!("{outer}:{name}"))
            }
            Some(outer) => Some(outer.clone()),
            None => entry_name_prefix(&name),
        };
        layer.plugins.push(Plugin {
            root,
            prefix: plugin_prefix,
            name: (!name.is_empty()).then_some(name),
            skills: entry.skills,
            declared: entry.declared,
        });
    }
    Ok(Some(layer))
}

/// Append the items of `plugins` to `out`, each file and each name once.
// spec: MKT-14 MKT-23
pub(super) fn scan_plugins(
    clone_root: &Path,
    source: &Source,
    plugins: &[Plugin],
    out: &mut Vec<CatalogItem>,
) -> Result<()> {
    let clone = canonical(clone_root);
    let mut offered = Offered::default();
    for plugin in plugins {
        let start = out.len();
        scan_plugin(&clone, source, plugin, out)?;
        for mut item in out.split_off(start) {
            item.plugin = plugin.name.clone();
            if offered.take(source, &item) {
                out.push(item);
            }
        }
    }
    Ok(())
}

/// Scan one plugin for the components it shares with `mind`: skills, agents,
/// commands, and workflows, at the places a convention scan of its root would
/// find them (MKT-3, MKT-18, WF-40). What else it declares is counted by
/// [`skipped_components`]. `clone` is the canonical clone root.
fn scan_plugin(
    clone: &Path,
    source: &Source,
    plugin: &Plugin,
    out: &mut Vec<CatalogItem>,
) -> Result<()> {
    let Plugin { root, prefix, .. } = plugin;
    if plugin.skills.is_empty() {
        scan_skills_in(&root.join(ItemKind::Skill.dir()), root, source, prefix, out)?;
    }
    for path in &plugin.skills {
        let dir = root.join(path);
        // spec: MKT-14 -- an intermediate symlink can take the path out of the
        // clone even though its last component is a real directory.
        // spec: DSC-108 -- no-follow, as in every other scan route.
        if !dir.canonicalize().is_ok_and(|p| p.starts_with(clone)) || !is_dir_nofollow(&dir) {
            continue;
        }
        // A skill's own directory, or a directory of skills.
        let skill_md = dir.join("SKILL.md");
        if !is_regular_file_nofollow(&skill_md) {
            scan_skills_in(&dir, root, source, prefix, out)?;
        } else if let Some(item) = make_item(root, source, prefix, ItemKind::Skill, dir, &skill_md)?
        {
            out.push(item);
        }
    }
    for kind in [ItemKind::Agent, ItemKind::Command, ItemKind::Workflow] {
        scan_flat_items(root, source, prefix, kind, out)?;
    }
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

/// Scan a plugin root's single-file components of `kind`: `<dir>/<name>.<ext>`.
///
/// The scan is flat and extension-exact, per CMD-2 and WF-2/WF-3. A missing
/// directory yields nothing (DSC-13).
// spec: MKT-3 MKT-18 WF-40
fn scan_flat_items(
    plugin_root: &Path,
    source: &Source,
    prefix: &Option<String>,
    kind: ItemKind,
    out: &mut Vec<CatalogItem>,
) -> Result<()> {
    let ext = kind_extension(kind);
    for entry in read_container_opt(&plugin_root.join(kind.dir()))? {
        // spec: DSC-108 -- classified the same no-follow way as the convention
        // scan's; a plugin layout is not a second answer to whether a symlink is
        // an item.
        if is_regular_file_nofollow(&entry)
            && entry.extension().is_some_and(|e| e == ext)
            && let Some(item) = make_item(plugin_root, source, prefix, kind, entry.clone(), &entry)?
        {
            out.push(item);
        }
    }
    Ok(())
}

/// What the plugins scanned so far offer.
#[derive(Default)]
struct Offered {
    files: std::collections::HashSet<(ItemKind, PathBuf)>,
    names: std::collections::HashSet<(ItemKind, String)>,
    /// Kind, plugin, and bare name: what an install of the item is matched by.
    identities: std::collections::HashSet<(ItemKind, Option<String>, String)>,
}

impl Offered {
    /// Whether `item` is one more item. A file an earlier plugin offers is that
    /// plugin's item: entries sharing a root, each listing its own `skills`, all
    /// reach the root's agents and commands. Another file whose name is taken is
    /// dropped with a warning.
    // spec: MKT-23
    fn take(&mut self, source: &Source, item: &CatalogItem) -> bool {
        if !self.files.insert((item.kind, canonical(&item.path))) {
            return false;
        }
        let identity = (item.kind, item.plugin.clone(), item.name.clone());
        let fresh = self.names.insert((item.kind, item.effective_name()))
            && self.identities.insert(identity);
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
