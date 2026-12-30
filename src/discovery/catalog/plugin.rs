//! Claude plugin scanning: the plugins that define a source's items, and the items each has.

use super::*;
use crate::discovery::plugin_manifest::{ComponentPath, ComponentPaths, is_safe_manifest_path};

/// The kinds of item a plugin has.
pub(super) const PLUGIN_KINDS: [ItemKind; 4] = [
    ItemKind::Skill,
    ItemKind::Agent,
    ItemKind::Command,
    ItemKind::Workflow,
];

/// A plugin whose components are items of the source that ships it.
pub(super) struct Plugin {
    /// Its directory in the clone.
    pub(super) root: PathBuf,
    /// The namespace its items install under.
    prefix: Option<String>,
    /// Its name, in a source that ships a marketplace (MKT-23).
    name: Option<String>,
    /// What the skill in `root` itself is called when it does not name itself
    /// (MKT-28).
    label: String,
    /// The component paths of its `plugin.json`, `None` when it has none.
    manifest: Option<ComponentPaths>,
    /// Those of the marketplace entry that lists it.
    entry: ComponentPaths,
    /// Whether it is an entry's plugin at the root of the marketplace, where
    /// several entries can each list `skills` of their own (MKT-14).
    is_at_market_root: bool,
    /// Every key of that entry, for what `mind` does not install.
    pub(super) declared: serde_json::Map<String, serde_json::Value>,
}

/// Where a plugin has components of one kind.
pub(super) enum Place<'a> {
    /// In a directory of them.
    Directory(PathBuf),
    /// One component: the file, or the skill's directory. With what declares
    /// it, but for a skill found in the plugin root.
    Component(PathBuf, Option<&'a ComponentPath>),
    /// Nowhere: a declared path with no component of the kind.
    Missing(&'a str),
}

impl Plugin {
    /// Where the plugin has its components of `kind`: the default directory,
    /// unless a manifest replaces it, then each path the manifests declare.
    /// `clone` is the canonical clone root.
    // spec: MKT-14 MKT-26 MKT-28
    pub(super) fn places(&self, clone: &Path, kind: ItemKind) -> Vec<Place<'_>> {
        let own = self.manifest.as_ref().and_then(|m| m.of(kind));
        let entry = self.entry.of(kind);
        let has_default = if kind == ItemKind::Skill {
            !self.is_at_market_root || entry.is_none_or(<[_]>::is_empty)
        } else if self.manifest.is_some() {
            own.is_none()
        } else {
            entry.is_none()
        };
        let default = self.root.join(kind.dir());
        let mut places = Vec::new();
        if kind == ItemKind::Skill
            && own.is_none()
            && entry.is_none()
            && std::fs::symlink_metadata(&default).is_err()
            && is_regular_file_nofollow(&self.root.join("SKILL.md"))
        {
            places.push(Place::Component(self.root.clone(), None));
        } else if has_default {
            places.push(Place::Directory(default));
        }
        let declared = own.into_iter().chain(entry).flatten();
        places.extend(declared.map(|path| self.place(clone, kind, path)));
        places
    }

    /// What is at a declared path.
    // spec: MKT-9 MKT-26
    fn place<'a>(&self, clone: &Path, kind: ItemKind, declared: &'a ComponentPath) -> Place<'a> {
        let missing = Place::Missing(&declared.path);
        if !is_safe_manifest_path(&declared.path) {
            return missing;
        }
        let path = join_root(&self.root, &declared.path);
        // An intermediate symlink can take the path out of the clone even
        // though its last component is a real file or directory.
        if !path.canonicalize().is_ok_and(|p| p.starts_with(clone)) {
            return missing;
        }
        // spec: DSC-108 -- no-follow, as in every other scan route. The plugin
        // root is checked where the plugin is found.
        let is_dir = path == self.root || is_dir_nofollow(&path);
        let is_component = if kind == ItemKind::Skill {
            is_dir && is_regular_file_nofollow(&path.join("SKILL.md"))
        } else {
            is_component_file(kind, &path)
        };
        if is_component {
            Place::Component(path, Some(declared))
        } else if is_dir && declared.name.is_none() {
            Place::Directory(path)
        } else {
            missing
        }
    }

    /// The name of the skill whose directory is the plugin's own: the one it
    /// gives itself, else the plugin's.
    // spec: MKT-28
    fn root_skill_name(&self) -> Result<String> {
        let text = frontmatter::text_capped(&self.root.join("SKILL.md"))?;
        Ok(nonempty(frontmatter::field(&text, "name"))
            .filter(|name| is_safe_item_name(name))
            .unwrap_or_else(|| self.label.clone()))
    }
}

/// The keys of the `plugin.json` of a plugin a marketplace lists at `root`. One
/// that does not load is a warning, and as good as none.
// spec: MKT-26
fn listed_manifest(
    source: &Source,
    root: &Path,
) -> Option<serde_json::Map<String, serde_json::Value>> {
    let path = plugin_manifest::find_plugin_manifest(root)?;
    match plugin_manifest::load_plugin_keys(&path) {
        Ok(keys) => Some(keys),
        Err(e) => {
            let why = format!("{e}; the plugin is read as one without a plugin.json");
            let name = crate::sanitize::strip_ansi(&source.name);
            warn_or_collect(why.clone(), format!("warning: source '{name}': {why}"));
            None
        }
    }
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
    let root = join_root(clone_root, path);
    let keys = listed_manifest(source, &root);
    let own_name = keys
        .as_ref()
        .and_then(|keys| keys.get("name")?.as_str())
        .map(|name| name.trim().to_string());
    Ok(Some(Plugin {
        label: own_name.unwrap_or_else(|| file_name(&root)),
        manifest: keys.as_ref().map(ComponentPaths::from_keys),
        entry: source.plugin_components.clone().unwrap_or_default(),
        is_at_market_root: false,
        root,
        prefix: prefix.clone(),
        name: None,
        declared: Default::default(),
    }))
}

/// The plugins that define the items of `source`: the repo's own `plugin.json`,
/// then each in-repo entry of its `marketplace.json`. A repo without a
/// `plugin.json` is a plugin too when the marketplace entry it was melded for
/// declares its components. `None` when there is no plugin, or when its items
/// are declared another way: by its `mind.toml` (MKT-2, MKT-15), or by the
/// consumer's `--root` or `--flat-skills`. A `[discover].sources` list lists
/// other repos, so it is not such a way (MKT-16).
///
/// `prefix` is the namespace the consumer or the `mind.toml` chose. External
/// entries, and the note about an ignored manifest, are `commands::meld`'s.
// spec: MKT-1 MKT-2 MKT-14 MKT-15 MKT-16 MKT-27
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
    let listed = &source.plugin_components;
    if own.is_none() && marketplace.is_none() && listed.is_none() {
        return Ok(None);
    }
    // Choosing no namespace, with an empty one, is a choice too.
    let chosen = source.alias.is_some() || mindfile.is_some_and(|m| m.source.prefix.is_some());
    let mut layer = PluginLayer {
        plugins: Vec::new(),
        prefix: prefix.clone(),
    };
    if own.is_some() || listed.is_some() {
        let name = own.as_ref().map(|own| own.name.trim());
        // spec: MKT-5 NS-25 -- a name that is a reserved word gives no
        // namespace: a plugin the user does not control stays installable.
        if !chosen {
            layer.prefix = name
                .filter(|name| namespace::validate_prefix(name).is_ok())
                .map(str::to_string);
        }
        layer.plugins.push(Plugin {
            root: clone_root.to_path_buf(),
            prefix: layer.prefix.clone(),
            name: name
                .filter(|_| marketplace.is_some())
                .map(crate::sanitize::strip_ansi)
                .filter(|n| !n.is_empty()),
            label: name.unwrap_or(&source.repo).to_string(),
            manifest: own
                .as_ref()
                .map(|own| ComponentPaths::from_keys(&own.declared)),
            entry: listed.clone().unwrap_or_default(),
            is_at_market_root: false,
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
        let root = join_root(clone_root, path);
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
            manifest: listed_manifest(source, &root)
                .as_ref()
                .map(ComponentPaths::from_keys),
            entry: entry.components(),
            is_at_market_root: canonical(&root) == canonical(clone_root),
            root,
            prefix: plugin_prefix,
            label: name.clone(),
            name: (!name.is_empty()).then_some(name),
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
/// commands, and workflows (MKT-3, MKT-18, WF-40), at its [`Plugin::places`].
/// What else it declares is counted by [`skipped_components`]. `clone` is the
/// canonical clone root.
fn scan_plugin(
    clone: &Path,
    source: &Source,
    plugin: &Plugin,
    out: &mut Vec<CatalogItem>,
) -> Result<()> {
    let Plugin { root, prefix, .. } = plugin;
    for kind in PLUGIN_KINDS {
        for place in plugin.places(clone, kind) {
            match place {
                Place::Directory(dir) if kind == ItemKind::Skill => {
                    scan_skills_in(&dir, root, source, prefix, out)?;
                }
                Place::Directory(dir) => {
                    scan_flat_items(&dir, root, source, prefix, kind, out)?;
                }
                Place::Component(path, declared) => {
                    let given = declared.and_then(|d| d.name.clone());
                    let name = match given {
                        Some(name) => name,
                        None if path == *root => plugin.root_skill_name()?,
                        None => name_of(kind, &path),
                    };
                    let meta = meta_file(kind, &path);
                    let description = declared.and_then(|d| d.description.clone());
                    // The plugin's own directory can be the skill's. Only the
                    // `mind.toml` of the clone root is the source's (HOOK-131).
                    out.extend(make_named_item(
                        clone,
                        source,
                        prefix,
                        kind,
                        name,
                        path,
                        &meta,
                        description,
                    )?);
                }
                Place::Missing(_) => {}
            }
        }
    }
    Ok(())
}

/// Whether `path` is a file component of `kind`.
// spec: DSC-108 -- classified the same no-follow way as the convention scan's;
// a plugin layout is not a second answer to whether a symlink is an item.
pub(super) fn is_component_file(kind: ItemKind, path: &Path) -> bool {
    is_regular_file_nofollow(path) && path.extension().is_some_and(|e| e == kind_extension(kind))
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

/// Scan the single-file components of `kind` directly in `dir`: each
/// `<name>.<ext>`.
///
/// The scan is flat and extension-exact, per CMD-2 and WF-2/WF-3. A missing
/// directory yields nothing (DSC-13).
// spec: MKT-3 MKT-18 WF-40
fn scan_flat_items(
    dir: &Path,
    plugin_root: &Path,
    source: &Source,
    prefix: &Option<String>,
    kind: ItemKind,
    out: &mut Vec<CatalogItem>,
) -> Result<()> {
    for entry in read_container_opt(dir)? {
        if is_component_file(kind, &entry)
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
    /// Kind, path, and for a command, which a manifest can name, bare name.
    files: std::collections::HashSet<(ItemKind, PathBuf, Option<String>)>,
    names: std::collections::HashSet<(ItemKind, String)>,
    /// Kind, plugin, and bare name: what an install of the item is matched by.
    identities: std::collections::HashSet<(ItemKind, Option<String>, String)>,
}

impl Offered {
    /// Whether `item` is one more item. A file an earlier plugin offers is that
    /// plugin's item: entries sharing a root, each listing its own `skills`, all
    /// reach the root's agents and commands. Another file whose name is taken is
    /// dropped with a warning.
    // spec: MKT-23 MKT-26
    fn take(&mut self, source: &Source, item: &CatalogItem) -> bool {
        let named = (item.kind == ItemKind::Command).then(|| item.name.clone());
        if !self.files.insert((item.kind, canonical(&item.path), named)) {
            return false;
        }
        let identity = (item.kind, item.plugin.clone(), item.name.clone());
        let fresh = self.names.insert((item.kind, item.effective_name()))
            && self.identities.insert(identity);
        if !fresh {
            warn_dropped(
                source,
                &item.display_key(),
                "the source already offers another item of that name",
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
