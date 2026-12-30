//! What a source's plugins declare that `mind` does not install (MKT-4).

use std::collections::{BTreeMap, BTreeSet, HashSet};

use serde_json::{Map, Value};

use super::*;
use crate::discovery::plugin_manifest::{
    MarketplaceEntry, SkippedComponents, is_safe_manifest_path,
};

/// The plugin components of `source` that no item stands for, and the declared
/// paths with no component, over every plugin that defines its items
/// ([`listed_plugin`], [`own_plugins`]). `entry` is the marketplace entry the
/// source is melded for: it makes a plugin of a repo without a manifest, and may
/// declare components itself. Never an error: a manifest that does not load
/// counts nothing here, since the scan reports it.
// spec: MKT-4 MKT-26
pub fn skipped_components(
    clone_root: &Path,
    source: &Source,
    mindfile: Option<&MindToml>,
    entry: Option<&MarketplaceEntry>,
) -> SkippedComponents {
    let mut skipped = SkippedComponents::default();
    // spec: LNK-7 -- an item link takes one item of the repo, not its plugins.
    if source.item_path.is_some() {
        return skipped;
    }
    let plugins = match listed_plugin(clone_root, source, &None) {
        Ok(Some(plugin)) => vec![plugin],
        Ok(None) => match own_plugins(clone_root, source, mindfile, &None) {
            Ok(layer) => layer.map(|l| l.plugins).unwrap_or_default(),
            Err(_) => return skipped,
        },
        Err(_) => return skipped,
    };
    let is_listed = source.plugin_path.is_some() || !declares_own_items(source, mindfile);
    let listed = entry.filter(|_| is_listed).map(|entry| {
        let root = match &source.plugin_path {
            Some(path) => clone_root.join(path),
            None => clone_root.to_path_buf(),
        };
        (root, &entry.declared)
    });
    let clone = canonical(clone_root);
    let mut roots: BTreeMap<PathBuf, Declared> = BTreeMap::new();
    let declared = plugins.iter().map(|p| (p.root.clone(), &p.declared));
    for (root, keys) in declared.chain(listed) {
        // Plugins that share a root share its files.
        roots
            .entry(canonical(&root))
            .or_insert_with_key(|root| Declared::by_plugin(&clone, root))
            .add_keys(keys);
    }
    for declared in roots.values() {
        declared.count_into(&mut skipped);
    }
    for kind in PLUGIN_KINDS {
        let mut read = HashSet::new();
        let mut directories = BTreeSet::new();
        for plugin in &plugins {
            for place in plugin.places(&clone, kind) {
                match place {
                    // spec: MKT-4 DSC-108 -- a symlinked folder is not listed,
                    // so it stays the link it is.
                    Place::Directory(dir) if is_symlink(&dir) => {
                        directories.insert(dir);
                    }
                    // The plugin's root holds everything else it has.
                    Place::Directory(dir) if dir == plugin.root => {}
                    Place::Directory(dir) => {
                        read.insert(canonical(&dir));
                        directories.insert(canonical(&dir));
                    }
                    Place::Component(path, _) => {
                        read.insert(canonical(&path));
                    }
                    Place::Missing(path) => {
                        skipped
                            .missing
                            .push(in_repo(clone_root, &plugin.root, path));
                    }
                }
            }
        }
        let count = match kind {
            ItemKind::Agent => &mut skipped.agents,
            ItemKind::Command => &mut skipped.commands,
            ItemKind::Workflow => &mut skipped.workflows,
            _ => continue,
        };
        for dir in directories {
            *count += unmapped_flat_entries(&dir, kind, &read);
        }
    }
    let mut seen = HashSet::new();
    skipped.missing.retain(|path| seen.insert(path.clone()));
    skipped
}

/// A plugin component with no `mind` equivalent (MKT-3).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Component {
    Hook,
    McpServer,
    LspServer,
    Monitor,
    Theme,
    OutputStyle,
    /// A command whose text a `commands` map holds itself.
    InlineCommand,
    /// A file in `bin/`, which no key declares.
    Executable,
}

/// What a declared path leads to.
enum Form {
    /// A JSON document that lists the components.
    Document,
    /// One component, or a directory of them, each a file with this extension.
    Files(&'static str),
    /// A directory whose executable files are the components.
    Executables,
}

impl Component {
    /// The components with a key and a default file of their own.
    const ALL: [Component; 6] = [
        Component::Hook,
        Component::McpServer,
        Component::LspServer,
        Component::Monitor,
        Component::Theme,
        Component::OutputStyle,
    ];

    /// The key that declares it in a `plugin.json` or a marketplace entry.
    fn key(self) -> &'static str {
        match self {
            Component::Hook => "hooks",
            Component::McpServer => "mcpServers",
            Component::LspServer => "lspServers",
            Component::Monitor => "monitors",
            Component::Theme => "themes",
            Component::OutputStyle => "outputStyles",
            Component::InlineCommand => "commands",
            Component::Executable => "bin",
        }
    }

    /// Where a plugin has it when nothing declares a path.
    fn default_path(self) -> &'static str {
        match self {
            Component::Hook => "hooks/hooks.json",
            Component::McpServer => ".mcp.json",
            Component::LspServer => ".lsp.json",
            Component::Monitor => "monitors/monitors.json",
            Component::Theme => "themes",
            Component::OutputStyle => "output-styles",
            Component::InlineCommand => "commands",
            Component::Executable => "bin",
        }
    }

    fn form(self) -> Form {
        match self {
            Component::Theme => Form::Files("json"),
            Component::OutputStyle => Form::Files("md"),
            Component::Executable => Form::Executables,
            _ => Form::Document,
        }
    }
}

/// The components declared for one plugin root. Each has a key that is the same
/// wherever it is declared, so one named by both the `plugin.json` and the
/// marketplace entry counts once.
struct Declared<'a> {
    /// The canonical clone root.
    clone: &'a Path,
    root: PathBuf,
    found: HashSet<(Component, String)>,
    maps: BTreeSet<&'static str>,
}

impl<'a> Declared<'a> {
    /// What the plugin at `root` itself declares: its default files, and the
    /// keys of its `plugin.json`.
    fn by_plugin(clone: &'a Path, root: &Path) -> Self {
        let mut declared = Declared {
            clone,
            root: root.to_path_buf(),
            found: HashSet::new(),
            maps: BTreeSet::new(),
        };
        for component in Component::ALL.into_iter().chain([Component::Executable]) {
            let path = component.default_path();
            if std::fs::symlink_metadata(root.join(path)).is_ok() {
                declared.add_path(component, path);
            }
        }
        if let Some(manifest) = plugin_manifest::find_plugin_manifest(root)
            && let Some(Value::Object(keys)) = declared.read_json(&manifest)
        {
            declared.add_keys(&keys);
        }
        declared
    }

    /// What the component keys of a `plugin.json` or a marketplace entry
    /// declare.
    fn add_keys(&mut self, keys: &Map<String, Value>) {
        for name in plugin_manifest::inline_commands(keys) {
            self.add(Component::InlineCommand, name.clone());
        }
        self.maps.extend(plugin_manifest::refused_maps(keys));
        let experimental = keys.get("experimental").and_then(Value::as_object);
        for component in Component::ALL {
            for map in [Some(keys), experimental].into_iter().flatten() {
                if let Some(value) = map.get(component.key()) {
                    self.add_value(component, value, true);
                }
            }
        }
    }

    /// What one JSON value declares. A string is a path, but only in a manifest
    /// (`paths`), not in a file such a path leads to.
    fn add_value(&mut self, component: Component, value: &Value, paths: bool) {
        match value {
            Value::String(path) if paths => self.add_path(component, path),
            Value::Array(values) => {
                for value in values {
                    self.add_value(component, value, paths);
                }
            }
            Value::Object(map) => self.add_object(component, map),
            _ => {}
        }
    }

    fn add_object(&mut self, component: Component, map: &Map<String, Value>) {
        // `{"mcpServers": {...}}` in a file; the servers alone in a manifest.
        let inner = map
            .get(component.key())
            .and_then(Value::as_object)
            .unwrap_or(map);
        match component {
            Component::Hook => {
                for (event, groups) in inner {
                    for group in groups.as_array().into_iter().flatten() {
                        let matcher = group.get("matcher").unwrap_or(&Value::Null);
                        for hook in group
                            .get("hooks")
                            .and_then(Value::as_array)
                            .into_iter()
                            .flatten()
                        {
                            self.add(component, format!("{event} {matcher} {hook}"));
                        }
                    }
                }
            }
            Component::McpServer | Component::LspServer => {
                for (name, server) in inner {
                    if server.is_object() {
                        self.add(component, name.clone());
                    }
                }
            }
            Component::Monitor => self.add(component, Value::Object(map.clone()).to_string()),
            Component::Theme
            | Component::OutputStyle
            | Component::InlineCommand
            | Component::Executable => {}
        }
    }

    /// What the file or directory at `path`, relative to the plugin root,
    /// declares. One that is missing, outside the clone, or not readable is one
    /// component.
    fn add_path(&mut self, component: Component, path: &str) {
        let inside = is_safe_manifest_path(path)
            .then(|| self.root.join(path).canonicalize().ok())
            .flatten()
            .filter(|p| p.starts_with(self.clone));
        let Some(inside) = inside else {
            return self.add(component, path.to_string());
        };
        let form = component.form();
        if let Form::Document = form {
            return match self.read_json(&inside) {
                Some(value) => self.add_value(component, &value, false),
                None => self.add(component, inside.display().to_string()),
            };
        }
        let Ok(entries) = std::fs::read_dir(&inside) else {
            return self.add(component, inside.display().to_string());
        };
        for entry in entries.flatten() {
            let file = entry.path();
            let counts = match form {
                Form::Files(extension) => file.extension().is_some_and(|e| e == extension),
                _ => is_executable(&file),
            };
            if counts && !file_name(&file).starts_with('.') {
                self.add(component, file.display().to_string());
            }
        }
    }

    fn read_json(&self, file: &Path) -> Option<Value> {
        let text = crate::limits::read_capped_manifest(self.clone, file).ok()?;
        serde_json::from_str(&text).ok()
    }

    fn add(&mut self, component: Component, key: String) {
        self.found.insert((component, key));
    }

    fn count_into(&self, skipped: &mut SkippedComponents) {
        skipped.maps.extend(&self.maps);
        for (component, _) in &self.found {
            *match component {
                Component::Hook => &mut skipped.hooks,
                Component::McpServer => &mut skipped.mcp_servers,
                Component::LspServer => &mut skipped.lsp_servers,
                Component::Monitor => &mut skipped.monitors,
                Component::Theme => &mut skipped.themes,
                Component::OutputStyle => &mut skipped.output_styles,
                Component::InlineCommand => &mut skipped.inline_commands,
                Component::Executable => &mut skipped.executables,
            } += 1;
        }
    }
}

/// Whether `path` is a file its owner may run.
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o100 != 0)
}

/// `path`, declared by the plugin at `root`, as a path in the repo when it can
/// be one.
fn in_repo(clone_root: &Path, root: &Path, path: &str) -> String {
    if !is_safe_manifest_path(path) {
        return path.to_string();
    }
    match join_root(root, path).strip_prefix(clone_root) {
        Ok(rel) if rel.as_os_str().is_empty() => ".".to_string(),
        Ok(rel) => rel.display().to_string(),
        Err(_) => path.to_string(),
    }
}

/// How many entries of a directory of a plugin's `agents`, `commands`, or
/// `workflows` the flat, extension-exact scan leaves behind: every
/// subdirectory (the nested `commands/<group>/<name>.md` layout the harness
/// allows, CMD-2) and every file with the wrong extension. One count per
/// immediate entry, not per nested file: the entry is what the user sees in the
/// repo. An entry that another declared path, one of `read`, reaches is not one.
///
/// A dot-prefixed entry (`.gitkeep`, `.DS_Store`) is not counted: it is not a
/// component an author meant to publish, and reporting it as a dropped one
/// would make the note noise. A read failure counts nothing either: this is a
/// report, and it must not turn a permission error on one directory into a
/// failed meld.
// spec: MKT-4
fn unmapped_flat_entries(dir: &Path, kind: ItemKind, read: &HashSet<PathBuf>) -> u32 {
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
        if !is_component_file(kind, &path) && !read.iter().any(|p| p.starts_with(&path)) {
            n += 1;
        }
    }
    n
}
