//! Plugin manifest parsing for Claude plugin discovery (MKT-1..11).
//!
//! Provides pure parsing and validation for `.claude-plugin/plugin.json`
//! (single plugin, MKT-3) and `.claude-plugin/marketplace.json` (marketplace
//! catalog, MKT-7). No filesystem walking: that is catalog's job.
//!
//! # Display sanitization
//! Names and descriptions are returned raw from this module. The consumer
//! (catalog/commands) applies `strip_ansi` at display time (MKT-9). This module
//! does not depend on `commands::strip_ansi`.

use std::collections::{BTreeSet, HashMap};
use std::path::{Component, Path, PathBuf};

use serde::Deserialize;
use serde_json::{Map, Value};

use crate::discovery::mindfile::{AuthFailureAction, NestedSource, OnAuthFailure};
use crate::error::{MindError, Result};
use crate::source::{Pin, Source};

mod components;

pub use components::{ComponentPath, ComponentPaths, inline_commands, refused_maps};

// ---------------------------------------------------------------------------
// Manifest file locators
// ---------------------------------------------------------------------------

/// Relative path of a single-plugin manifest within its repo/plugin root.
pub const PLUGIN_MANIFEST_SUBPATH: &str = ".claude-plugin/plugin.json";

/// Relative path of a marketplace catalog manifest within its repo root.
pub const MARKETPLACE_MANIFEST_SUBPATH: &str = ".claude-plugin/marketplace.json";

/// Absolute path of the single-plugin manifest under `root`.
pub fn plugin_manifest_path(root: &Path) -> PathBuf {
    root.join(PLUGIN_MANIFEST_SUBPATH)
}

/// Absolute path of the marketplace manifest under `root`.
pub fn marketplace_manifest_path(root: &Path) -> PathBuf {
    root.join(MARKETPLACE_MANIFEST_SUBPATH)
}

/// Returns `Some(path)` when `.claude-plugin/plugin.json` exists under `root`.
pub fn find_plugin_manifest(root: &Path) -> Option<PathBuf> {
    present(plugin_manifest_path(root))
}

/// Returns `Some(path)` when `.claude-plugin/marketplace.json` exists under `root`.
pub fn find_marketplace_manifest(root: &Path) -> Option<PathBuf> {
    present(marketplace_manifest_path(root))
}

/// Whether `root` ships either manifest.
pub fn has_manifest(root: &Path) -> bool {
    find_plugin_manifest(root).is_some() || find_marketplace_manifest(root).is_some()
}

/// `p` when an entry that is not a directory is there, classified without
/// following a symlink: a dangling link is found, so the load refuses it
/// (DSC-126) rather than the source reading as having no manifest.
fn present(p: PathBuf) -> Option<PathBuf> {
    std::fs::symlink_metadata(&p)
        .is_ok_and(|m| !m.is_dir())
        .then_some(p)
}

/// The capped read of a manifest at `<root>/.claude-plugin/<file>`, which
/// may be a symlink only within `<root>` (DSC-126).
fn read_manifest(path: &Path) -> Result<String> {
    let root = path
        .parent()
        .and_then(Path::parent)
        .unwrap_or_else(|| Path::new("."));
    crate::limits::read_capped_manifest(root, path)
}

// ---------------------------------------------------------------------------
// Safe-path guard (MKT-9, DSC-71..73)
// ---------------------------------------------------------------------------

/// True when `rel` is a safe repo-root-relative or link-target path:
/// non-empty, not absolute, not `~`-rooted, and containing no `..` (parent)
/// component or NUL byte. Subdirectories separated by `/` are allowed.
///
/// The one definition: `catalog/safety.rs`'s `is_safe_link_rel` (DSC-72,
/// DSC-73) calls this.
pub fn is_safe_manifest_path(rel: &str) -> bool {
    if rel.is_empty() || rel.contains('\0') || rel.starts_with('~') {
        return false;
    }
    let p = Path::new(rel);
    if p.is_absolute() {
        return false;
    }
    p.components()
        .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
}

// ---------------------------------------------------------------------------
// PluginManifest — single plugin (MKT-3, MKT-5, MKT-6)
// ---------------------------------------------------------------------------

/// Deserialized `.claude-plugin/plugin.json`.
///
/// Permissive for the other keys of Claude's format: strictness applies only
/// to the required `name` field and to well-formed JSON.
///
/// The `name` (MKT-5) is the default effective prefix for that plugin's items.
/// `version` and `description` (MKT-6) are informational metadata.
///
/// NOTE: `name` and `description` are returned raw; the consumer applies
/// `strip_ansi` at display time (MKT-9).
#[derive(Debug, Deserialize)]
pub struct PluginManifest {
    /// The plugin name; doubles as the default namespace prefix (MKT-5).
    pub name: String,
    /// Declared plugin version (informational, MKT-6).
    #[serde(default)]
    pub version: Option<String>,
    /// Plugin description, shown as the source's (MKT-6).
    #[serde(default)]
    pub description: Option<String>,
    /// Its other keys, as written.
    #[serde(flatten)]
    pub declared: serde_json::Map<String, Value>,
}

/// Load and validate `.claude-plugin/plugin.json` from `path`.
///
/// Returns `MindError::Manifest` when:
/// - the JSON is malformed
/// - `name` is absent or empty/whitespace-only
///
/// Returns `MindError::Io` for I/O failures, or `MindError::MetadataTooLarge`
/// (DSC-91) when the file is above the metadata size cap in effect
/// (`metadata_size_limit`).
pub fn load_plugin_manifest(path: &Path) -> Result<PluginManifest> {
    // spec: DSC-91 -- size-capped read: refuses an oversized plugin.json before
    // allocating the whole file, instead of the earlier unconditional
    // `std::fs::read_to_string`.
    let manifest: PluginManifest = parse_plugin_json(path)?;
    if manifest.name.trim().is_empty() {
        return Err(MindError::Manifest {
            path: path.to_path_buf(),
            msg: "plugin.json: 'name' must be a non-empty string".to_string(),
        });
    }
    Ok(manifest)
}

/// The keys of the `plugin.json` at `path`, whatever they are: a plugin that a
/// marketplace lists has its name from there.
pub fn load_plugin_keys(path: &Path) -> Result<serde_json::Map<String, Value>> {
    parse_plugin_json(path)
}

fn parse_plugin_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    serde_json::from_str(&read_manifest(path)?).map_err(|e| MindError::Manifest {
        path: path.to_path_buf(),
        msg: format!("invalid plugin.json: {e}"),
    })
}

// ---------------------------------------------------------------------------
// SkippedComponents (MKT-4)
// ---------------------------------------------------------------------------

/// Counts unsupported component kinds found at a plugin root (MKT-4).
///
/// Claude plugin components that have no `mind` equivalent — `hooks/`,
/// `.mcp.json`/`mcpServers`, LSP servers, monitors, themes, output-styles, and
/// `bin/` — are not installed. This struct holds counts per kind so the caller can
/// render an informative message rather than silently dropping them.
///
/// A `commands/<name>.md` file is NOT a skipped component: it maps to the
/// `command` item kind and is installed (MKT-18). A `commands/` entry the flat,
/// markdown-only plugin scan does not map (a subdirectory such as
/// `commands/frontend/component.md`, or a non-`.md` file such as
/// `commands/do.sh`) IS counted, in `commands`: it is dropped by the projection
/// like any other unsupported component, and MKT-4 is normative that a drop is
/// never silent.
///
/// `agents/` and `workflows/` read the same way (WF-40): what the flat scan of
/// `agents/<name>.md` and `workflows/<name>.js` leaves behind is counted in
/// `agents` and `workflows`.
///
/// Filled in by `catalog::skipped_components`. This module owns the type and
/// its rendering only.
#[derive(Debug, Default)]
pub struct SkippedComponents {
    pub hooks: u32,
    pub mcp_servers: u32,
    pub lsp_servers: u32,
    pub monitors: u32,
    pub themes: u32,
    pub output_styles: u32,
    /// Executable files in `bin/`, which Claude puts on its shell's `PATH`.
    pub executables: u32,
    /// Commands whose text is in the manifest rather than in a file.
    pub inline_commands: u32,
    /// `agents/` entries the flat `.md` scan did not map (MKT-4).
    pub agents: u32,
    /// `commands/` entries the flat `.md` scan did not map (MKT-4, MKT-18).
    pub commands: u32,
    /// `workflows/` entries the flat `.js` scan did not map (MKT-4, WF-40).
    pub workflows: u32,
    /// The declared component paths with no component at them (MKT-26), relative
    /// to the clone root where they can be.
    pub missing: Vec<String>,
    /// The component keys with a map where only `commands` can have one (MKT-26).
    pub maps: BTreeSet<&'static str>,
}

/// How many missing paths the summary names.
const MISSING_SHOWN: usize = 5;

impl SkippedComponents {
    /// Total number of skipped component instances across all kinds.
    pub fn total(&self) -> u32 {
        self.hooks
            + self.mcp_servers
            + self.lsp_servers
            + self.monitors
            + self.themes
            + self.output_styles
            + self.executables
            + self.inline_commands
            + self.agents
            + self.commands
            + self.workflows
            + self.missing.len() as u32
            + self.maps.len() as u32
    }

    /// What is wrong with each of `maps`.
    pub fn map_errors(&self) -> impl Iterator<Item = String> {
        self.maps.iter().map(|key| {
            format!("`{key}` is a map in a plugin manifest, where only `commands` can be one")
        })
    }

    /// Human-readable summary, e.g. `"2 hooks, 1 mcp server not installed (no
    /// mind equivalent)"`. Returns `None` when nothing was skipped.
    pub fn summary(&self) -> Option<String> {
        if self.total() == 0 {
            return None;
        }
        let mut parts: Vec<String> = Vec::new();
        Self::push_part(&mut parts, self.hooks, "hook", "hooks");
        Self::push_part(&mut parts, self.mcp_servers, "mcp server", "mcp servers");
        Self::push_part(&mut parts, self.lsp_servers, "lsp server", "lsp servers");
        Self::push_part(&mut parts, self.monitors, "monitor", "monitors");
        Self::push_part(&mut parts, self.themes, "theme", "themes");
        Self::push_part(
            &mut parts,
            self.output_styles,
            "output style",
            "output styles",
        );
        Self::push_part(&mut parts, self.executables, "executable", "executables");
        Self::push_part(
            &mut parts,
            self.inline_commands,
            "inline command",
            "inline commands",
        );
        let mut unmapped: Vec<String> = Vec::new();
        Self::push_part(
            &mut unmapped,
            self.agents,
            "unmapped agents/ entry",
            "unmapped agents/ entries",
        );
        // MKT-4/MKT-18: the commands the flat `.md` scan did not map. Named as
        // entries rather than "commands", so the note cannot be read as saying
        // that the commands mind DID install were dropped.
        Self::push_part(
            &mut unmapped,
            self.commands,
            "unmapped commands/ entry",
            "unmapped commands/ entries",
        );
        // MKT-4/WF-40: the same, for what the flat `.js` workflow scan left.
        Self::push_part(
            &mut unmapped,
            self.workflows,
            "unmapped workflows/ entry",
            "unmapped workflows/ entries",
        );
        let mut groups: Vec<String> = Vec::new();
        if !parts.is_empty() {
            groups.push(format!(
                "{} not installed (no mind equivalent)",
                parts.join(", ")
            ));
        }
        if !unmapped.is_empty() {
            groups.push(format!(
                "{} not installed (mind maps only top-level .md agents and commands, and .js \
                 workflows)",
                unmapped.join(", ")
            ));
        }
        if !self.missing.is_empty() {
            let missing: Vec<String> = self
                .missing
                .iter()
                .map(|path| crate::sanitize::strip_ansi(path))
                .collect();
            groups.push(format!(
                "no component at the declared {} {}",
                if self.missing.len() == 1 {
                    "path"
                } else {
                    "paths"
                },
                crate::render::capped_list(&missing, MISSING_SHOWN)
            ));
        }
        groups.extend(self.map_errors());
        Some(groups.join("; "))
    }

    fn push_part(parts: &mut Vec<String>, count: u32, singular: &str, plural: &str) {
        if count > 0 {
            parts.push(format!(
                "{} {}",
                count,
                if count == 1 { singular } else { plural }
            ));
        }
    }
}

// ---------------------------------------------------------------------------
// MarketplaceManifest — catalog of plugins (MKT-7, MKT-8)
// ---------------------------------------------------------------------------

/// What the source object of an external plugin pins it to (MKT-9).
#[derive(Debug, Clone, PartialEq)]
pub enum PluginPin {
    /// The same pin a curator's directive declares.
    Exact(Pin),
    /// A `ref`: a branch or a tag, which only the remote tells apart (MKT-25).
    Named(String),
}

/// A resolved plugin source: either an in-repo relative path (validated safe)
/// or an external git source spec (validated via `source::parse_spec`).
#[derive(Debug, PartialEq)]
pub enum PluginSource {
    /// A safe-relative path within the catalog repo (validated by
    /// `is_safe_manifest_path`). Fed to catalog as a scan root.
    InRepo { path: String },
    /// A repo spec to hand to `source::parse_spec`. Validated at load time;
    /// the raw spec string is stored for the consumer to re-parse. `pin` is
    /// the source object's pin key, if any (MKT-9); a string source has none.
    /// `subdir` is where the plugin sits in that repo (MKT-19).
    External {
        spec: String,
        pin: Option<PluginPin>,
        subdir: Option<String>,
    },
    /// A source kind that is not a git repo, e.g. `npm` (MKT-20).
    Unsupported { kind: String },
    /// None: the entry is invalid, and says no more than its name (MKT-29).
    Invalid { why: String },
}

/// One entry in a marketplace catalog, resolved and validated.
#[derive(Debug)]
pub struct MarketplaceEntry {
    /// Per-entry name (namespaces the plugin's items per MKT-5/MKT-8).
    pub name: String,
    /// Resolved source: in-repo path or external spec.
    pub source: PluginSource,
    /// Declared version (informational, MKT-6/MKT-8).
    pub version: Option<String>,
    /// Description (MKT-6/MKT-8).
    pub description: Option<String>,
    /// Its other keys, as written: the components it declares (MKT-4, MKT-26),
    /// and metadata `mind` does not read.
    pub declared: serde_json::Map<String, Value>,
}

impl MarketplaceEntry {
    fn invalid(name: String, why: String) -> Self {
        MarketplaceEntry {
            name,
            source: PluginSource::Invalid { why },
            version: None,
            description: None,
            declared: Map::new(),
        }
    }

    /// The component paths the entry declares.
    // spec: MKT-26
    pub fn components(&self) -> ComponentPaths {
        ComponentPaths::from_keys(&self.declared)
    }

    /// The namespace an external plugin is registered under: its name, or none
    /// when that cannot be one.
    // spec: MKT-8
    fn namespace(&self) -> Option<&str> {
        Some(self.name.as_str()).filter(|name| crate::namespace::validate_prefix(name).is_ok())
    }

    /// The `[discover].sources` entry that registers the same source as an
    /// external plugin: its repo at its pin, under its name, and skipped when
    /// the consumer's credentials do not reach it. `None` for any other plugin.
    /// [`Self::apply_to`] gives the source what such an entry has no key for.
    // spec: MKT-7 MKT-8 MKT-9
    pub fn as_nested(&self) -> Option<NestedSource> {
        let PluginSource::External { spec, pin, .. } = &self.source else {
            return None;
        };
        let mut nested = NestedSource {
            source: spec.clone(),
            namespace: self.namespace().map(str::to_string),
            on_auth_failure: Some(OnAuthFailure {
                action: AuthFailureAction::Skip,
                message: None,
            }),
            ..NestedSource::default()
        };
        if let Some(PluginPin::Exact(pin)) = pin.clone() {
            match pin {
                Pin::FollowBranch(branch) => nested.follow_branch = Some(branch),
                Pin::Tag(tag) => nested.pin_tag = Some(tag),
                Pin::Ref(name) => nested.pin_ref = Some(name),
                Pin::DefaultBranch | Pin::Version(_) => {}
            }
        }
        Some(nested)
    }

    /// Set the plugin's directory, component paths, and `ref` on the `source`
    /// parsed from its repo. A `ref` is the pin an item link's URL gives: a
    /// branch, until the remote says it is a tag.
    // spec: MKT-19 MKT-25 MKT-27 STO-102 STO-103
    pub fn apply_to(&self, source: &mut Source) {
        let PluginSource::External { pin, subdir, .. } = &self.source else {
            return;
        };
        source.plugin_path = subdir.clone();
        source.plugin_components = self.components().declared();
        if let Some(PluginPin::Named(name)) = pin {
            source.pin = Pin::FollowBranch(name.clone());
        }
    }
}

/// Deserialized and validated `.claude-plugin/marketplace.json`.
#[derive(Debug)]
pub struct MarketplaceManifest {
    /// Top-level marketplace name. Parsed to mirror the manifest schema and to
    /// reject a malformed catalog; not otherwise consumed (mind keys a melded
    /// source by its repo identity, not the catalog's declared name).
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "parsed to validate the manifest, never consumed")
    )]
    pub name: String,
    entries: Vec<MarketplaceEntry>,
}

impl MarketplaceManifest {
    /// Consume and return the plugin entries.
    pub fn into_entries(self) -> Vec<MarketplaceEntry> {
        self.entries
    }

    /// Borrow the plugin entries. Test-only: production consumes the
    /// manifest via [`into_entries`](Self::into_entries).
    #[cfg(test)]
    pub fn entries(&self) -> &[MarketplaceEntry] {
        &self.entries
    }
}

// ---------------------------------------------------------------------------
// Internal serde types for marketplace.json
// ---------------------------------------------------------------------------

/// Raw top-level marketplace document (permissive: unknown keys ignored).
#[derive(Deserialize)]
struct RawMarketplace {
    name: String,
    #[serde(default)]
    plugins: Vec<Value>,
    /// Free-form, but for `pluginRoot` (MKT-21).
    #[serde(default)]
    metadata: Value,
}

/// One raw plugin entry; optional fields default to None.
#[derive(Deserialize)]
struct RawPluginEntry {
    name: String,
    /// A string or an object.
    source: Value,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(flatten)]
    declared: serde_json::Map<String, Value>,
}

// ---------------------------------------------------------------------------
// load_marketplace_manifest
// ---------------------------------------------------------------------------

/// Load and validate `.claude-plugin/marketplace.json` from `path`.
///
/// Returns `MindError::Manifest` when the document is not a marketplace, and
/// `MindError::Io` for an I/O failure. An entry that is not valid
/// ([`read_entry`]) is an entry with [`PluginSource::Invalid`].
pub fn load_marketplace_manifest(path: &Path) -> Result<MarketplaceManifest> {
    // spec: DSC-91 -- size-capped read, matching load_plugin_manifest.
    let text = read_manifest(path)?;
    let raw: RawMarketplace = serde_json::from_str(&text).map_err(|e| MindError::Manifest {
        path: path.to_path_buf(),
        msg: format!("invalid marketplace.json: {e}"),
    })?;

    // spec: MKT-21
    let plugin_root = match raw.metadata.get("pluginRoot") {
        None | Some(Value::Null) => None,
        Some(Value::String(root)) if is_safe_manifest_path(root) => Some(root.as_str()),
        Some(other) => {
            return Err(MindError::Manifest {
                path: path.to_path_buf(),
                msg: format!(
                    "marketplace.json: metadata.pluginRoot {other} is not a relative path inside \
                     the repo"
                ),
            });
        }
    };

    // spec: MKT-29 -- an invalid entry costs only itself.
    let mut entries: Vec<MarketplaceEntry> = raw
        .plugins
        .into_iter()
        .enumerate()
        .map(|(i, entry)| {
            let name = match entry.get("name").and_then(Value::as_str) {
                Some(name) if !name.trim().is_empty() => name.to_string(),
                _ => format!("plugins[{i}]"),
            };
            read_entry(entry, plugin_root, path).unwrap_or_else(|e| {
                let why = match e {
                    MindError::Manifest { msg, .. } => msg,
                    e => e.to_string(),
                };
                MarketplaceEntry::invalid(name, why)
            })
        })
        .collect();
    refuse_repeated(&mut entries);

    Ok(MarketplaceManifest {
        name: raw.name,
        entries,
    })
}

/// Make every external entry invalid that an earlier one leaves no identity: one
/// source has one repo and namespace (STO-58), so only one of them can be it.
// spec: MKT-29
fn refuse_repeated(entries: &mut [MarketplaceEntry]) {
    let mut listed: HashMap<(String, Option<String>), String> = HashMap::new();
    for entry in entries {
        let PluginSource::External { spec, .. } = &entry.source else {
            continue;
        };
        let Ok(repo) = crate::source::parse_spec_quiet(spec) else {
            continue;
        };
        let identity = (repo.repo_key(), entry.namespace().map(str::to_string));
        if let Some(first) = listed.get(&identity) {
            let why = match &identity.1 {
                Some(_) => format!("'{first}' is listed twice for the same repo"),
                None => format!(
                    "neither '{first}' nor '{}' can be a namespace, so the two would be one \
                     source of the same repo",
                    entry.name
                ),
            };
            *entry = MarketplaceEntry::invalid(entry.name.clone(), why);
        } else {
            listed.insert(identity, entry.name.clone());
        }
    }
}

/// Read and validate one entry:
/// - In-repo paths are checked by `is_safe_manifest_path` (MKT-9/DSC-72).
/// - External specs are round-tripped through `source::parse_spec`
///   (MKT-9/DSC-66).
/// - Any pin/ref value found in an external source object is checked by
///   `git::validate_ref_value` (MKT-9/DSC-66).
fn read_entry(
    entry: Value,
    plugin_root: Option<&str>,
    manifest_path: &Path,
) -> Result<MarketplaceEntry> {
    let bad = |msg: String| MindError::Manifest {
        path: manifest_path.to_path_buf(),
        msg,
    };
    let entry: RawPluginEntry = serde_json::from_value(entry).map_err(|e| bad(e.to_string()))?;
    // spec: MKT-9 -- as load_plugin_manifest has it.
    if entry.name.trim().is_empty() {
        return Err(bad("'name' must be a non-empty string".to_string()));
    }
    Ok(MarketplaceEntry {
        name: entry.name,
        source: resolve_source(entry.source, plugin_root, manifest_path)?,
        version: entry.version,
        description: entry.description,
        declared: entry.declared,
    })
}

/// The values of a source object's own `source` that name a git repo. `git` is
/// not one of Claude's, which has it for a marketplace alone.
const GIT_SOURCES: [&str; 4] = ["github", "url", "git-subdir", "git"];

/// Resolve a raw `source` field to a validated `PluginSource`.
fn resolve_source(
    raw: Value,
    plugin_root: Option<&str>,
    manifest_path: &Path,
) -> Result<PluginSource> {
    match raw {
        Value::String(s) => resolve_string_source(s, plugin_root, manifest_path),
        Value::Object(obj) => {
            // spec: MKT-20 -- whatever its other keys: an `archive` has a `url`.
            if let Some(Value::String(kind)) = obj.get("source")
                && !GIT_SOURCES.contains(&kind.as_str())
            {
                return Ok(PluginSource::Unsupported { kind: kind.clone() });
            }
            let spec = extract_external_spec(&obj, manifest_path)?;
            let pin = object_pin(&obj, manifest_path)?;
            let subdir = object_subdir(&obj, manifest_path)?;
            // spec: CLI-216 -- validation only; the meld's own parse prints the
            // CLI-215 note.
            crate::source::parse_spec_quiet(&spec)?;
            Ok(PluginSource::External { spec, pin, subdir })
        }
        other => Err(MindError::Manifest {
            path: manifest_path.to_path_buf(),
            msg: format!("'source' must be a string or an object, not {other}"),
        }),
    }
}

/// The plugin's directory in a `git-subdir` source (MKT-19).
fn object_subdir(obj: &Map<String, Value>, manifest_path: &Path) -> Result<Option<String>> {
    if obj.get("source").and_then(Value::as_str) != Some("git-subdir") {
        return Ok(None);
    }
    match obj.get("path") {
        Some(Value::String(path)) if is_safe_manifest_path(path) => Ok(Some(path.clone())),
        other => Err(MindError::Manifest {
            path: manifest_path.to_path_buf(),
            msg: format!(
                "a git-subdir source needs a 'path' that is a relative path inside its repo, not \
                 {}",
                other.unwrap_or(&Value::Null)
            ),
        }),
    }
}

/// Classify and validate a string `source` value.
///
/// Classification rules:
/// - Contains `://` (http/https/git URLs), is an ssh `user@host:path`, or starts
///   with `github:` -> External.
/// - Matches bare `owner/repo` (exactly one `/`, both parts non-empty, second
///   part has no further `/`) -> External (github shorthand).
/// - Starts with `.`, `/`, or `~` -> InRepo (absolute paths fail safety check).
/// - Multi-segment paths (more than one `/`) or bare names (no `/`) -> InRepo.
fn resolve_string_source(
    s: String,
    plugin_root: Option<&str>,
    manifest_path: &Path,
) -> Result<PluginSource> {
    if is_external_string(&s) {
        // Validate through the spec parser (bubbles InvalidRepoSpec on garbage).
        crate::source::parse_spec_quiet(&s)?;
        return Ok(PluginSource::External {
            spec: s,
            pin: None,
            subdir: None,
        });
    }

    // In-repo relative path: validate with the safe-path rule (MKT-9).
    if !is_safe_manifest_path(&s) {
        return Err(MindError::Manifest {
            path: manifest_path.to_path_buf(),
            msg: format!(
                "in-repo plugin path {s:?} is unsafe (absolute, ~-rooted, contains .., or \
                 contains NUL)"
            ),
        });
    }
    // spec: MKT-21 -- `./x` already says where it starts.
    let path = match plugin_root {
        Some(root) if !s.starts_with('.') => format!("{}/{s}", root.trim_end_matches('/')),
        _ => s,
    };
    Ok(PluginSource::InRepo { path })
}

/// True when the string looks like an external git source spec rather than a
/// repo-relative path.
fn is_external_string(s: &str) -> bool {
    // URL schemes (http://, https://, git://, etc.).
    if s.contains("://") {
        return true;
    }
    // SSH form: user@host:owner/repo.
    if s.starts_with("git@") || crate::source::split_scp_form(s).is_some() {
        return true;
    }
    // Explicit github: prefix shorthand.
    if s.starts_with("github:") {
        return true;
    }
    // Relative-path or absolute-path prefixes -> in-repo (or rejected by safety).
    if s.starts_with('.') || s.starts_with('/') || s.starts_with('~') {
        return false;
    }
    // Bare owner/repo: exactly one '/', both parts non-empty, second has no
    // further '/'. Matches the `owner/repo` github shorthand that parse_spec
    // accepts.
    if let Some((owner, rest)) = s.split_once('/')
        && !owner.is_empty()
        && !rest.is_empty()
        && !rest.contains('/')
    {
        return true;
    }
    // Multi-segment paths (more than one '/') and bare names (no '/') -> InRepo.
    false
}

/// Extract an external spec string from a source object.
///
/// Priority: `url` field > `repo` field (treated as owner/repo shorthand).
/// Returns `MindError::Manifest` if neither key is present or has a string value.
fn extract_external_spec(obj: &Map<String, Value>, manifest_path: &Path) -> Result<String> {
    if let Some(Value::String(url)) = obj.get("url") {
        return Ok(url.clone());
    }
    if let Some(Value::String(repo)) = obj.get("repo") {
        return Ok(repo.clone());
    }
    Err(MindError::Manifest {
        path: manifest_path.to_path_buf(),
        msg: "external source object must have a 'url' or 'repo' field".to_string(),
    })
}

/// Read the pin a source object declares (MKT-9), validating each value
/// (DSC-66). `sha` and `pin-ref` pin a commit, and `ref` a branch or a tag
/// ([`named_pin`]), with `sha` winning over the other two since Claude's format
/// pairs it with `ref`; `pin-tag` pins a tag; `follow-branch` and `branch`
/// follow a branch. A non-string value, or keys of two different pin kinds,
/// is a manifest error.
fn object_pin(obj: &Map<String, Value>, manifest_path: &Path) -> Result<Option<PluginPin>> {
    let bad = |msg: String| MindError::Manifest {
        path: manifest_path.to_path_buf(),
        msg,
    };
    // Each key's kind of pin, then the pin.
    let mut found: Vec<(&str, u8, PluginPin)> = Vec::new();
    for (key, kind) in [
        ("sha", 0),
        ("ref", 0),
        ("pin-ref", 0),
        ("pin-tag", 1),
        ("follow-branch", 2),
        ("branch", 2),
    ] {
        let Some(value) = obj.get(key) else { continue };
        let Value::String(val) = value else {
            return Err(bad(format!("source '{key}' must be a string")));
        };
        crate::git::validate_ref_value(val)?;
        let pin = match key {
            "ref" => named_pin(val),
            "pin-tag" => PluginPin::Exact(Pin::Tag(val.clone())),
            "follow-branch" | "branch" => PluginPin::Exact(Pin::FollowBranch(val.clone())),
            _ => PluginPin::Exact(Pin::Ref(val.clone())),
        };
        found.push((key, kind, pin));
    }
    if found.iter().any(|(_, kind, _)| *kind != found[0].1) {
        let names: Vec<&str> = found.iter().map(|(k, ..)| *k).collect();
        return Err(bad(format!(
            "conflicting source pins: {}",
            names.join(", ")
        )));
    }
    Ok(found.into_iter().next().map(|(.., p)| p))
}

/// The pin a `ref` value stands for. A full commit sha, and a ref outside
/// branches and tags (which a clone refuses), is taken as written.
// spec: MKT-25
fn named_pin(value: &str) -> PluginPin {
    if let Some(branch) = value.strip_prefix("refs/heads/") {
        return PluginPin::Exact(Pin::FollowBranch(branch.to_string()));
    }
    if let Some(tag) = value.strip_prefix("refs/tags/") {
        return PluginPin::Exact(Pin::Tag(tag.to_string()));
    }
    if value.starts_with("refs/") || crate::git::is_full_sha(value) {
        return PluginPin::Exact(Pin::Ref(value.to_string()));
    }
    PluginPin::Named(value.to_string())
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests;
