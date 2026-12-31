//! Scanning melded sources for installable items.
//!
//! By convention (mirrors the `agents` repo layout):
//! - `skills/<name>/SKILL.md`  -> skill   `<name>`
//! - `agents/<name>.md`        -> agent   `<name>`
//! - `rules/<name>.md`         -> rule    `<name>`
//! - `commands/<name>.md`      -> command `<name>`
//! - `workflows/<name>.js`     -> workflow `<name>`
//! - `tools/<name>/`           -> tool    `<name>` (no anchor file required)
//! - `resources/<entry>`       -> resource `<entry>` (offered only when referenced)
//!
//! A source may instead ship a `mind.toml` (see [`crate::discovery::mindfile`]) declaring
//! its inventory explicitly via `[[items]]` or `[discover]` globs; that takes
//! over discovery for the source. Either way, an item's `description` is read
//! from its frontmatter unless overridden.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::discovery::frontmatter;
use crate::discovery::mindfile::{
    Discover, HookEvent, ItemDecl, KindGlobs, MindToml, ResolvedHook,
};
use crate::discovery::plugin_manifest;
use crate::error::{MindError, Result};
use crate::kind::ItemKind;
use crate::namespace;
use crate::paths::Paths;
use crate::sanitize::ItemKey;
use crate::source::{Registry, Source};

mod build;
mod convention;
mod fs;
mod item_link;
mod layers;
mod plugin;
mod safety;
mod skipped;
use build::*;
pub(crate) use convention::CONVENTION_PATHS;
use convention::*;
pub(crate) use fs::*;
pub(crate) use item_link::*;
use layers::*;
use plugin::*;
pub(crate) use safety::*;
pub(crate) use skipped::skipped_components;

/// One installable item discovered in a source.
///
/// The catalog is source truth: `name` is the item's *bare* name exactly as it
/// appears in the repo. The namespace prefix and `{{ns:}}` token expansion are
/// install-time transforms, applied by `install/`, not baked in here. The
/// stable identity of an item is therefore `(source, kind, name)`, with `plugin`
/// for an item of a marketplace, which is what `upgrade` matches on across a
/// prefix change ([`InstalledItem::is_install_of`]).
///
/// [`InstalledItem::is_install_of`]: crate::manifest::InstalledItem::is_install_of
#[derive(Debug, Clone)]
pub struct CatalogItem {
    pub kind: ItemKind,
    /// Bare name as it appears in the source.
    pub name: String,
    /// The source `name` it belongs to.
    pub source: String,
    /// The plugin that offers the item, for a plugin in the repo of a
    /// marketplace: one source holds several plugins, and two of them may ship
    /// the same kind and name.
    // spec: MKT-23
    pub plugin: Option<String>,
    /// The source's effective namespace prefix, if any (applied at install).
    pub prefix: Option<String>,
    /// Path to the item root on disk (a dir for skills, a file for agents/rules).
    pub path: PathBuf,
    /// One-line description, from frontmatter or a `mind.toml` override. For a
    /// workflow it comes from the `meta` object instead, a `.js` file having no
    /// frontmatter (WF-4).
    pub description: Option<String>,
    /// A workflow's `meta.whenToUse` (WF-5), shown beside the description
    /// wherever an item's description is shown (WF-51). `None` for every other
    /// kind, and for a workflow that declares none.
    ///
    /// A field of its own rather than something folded into `description` at
    /// scan time: a `mind.toml` `[[items]].description` override (DSC-32)
    /// replaces the description and leaves this standing, which folding would
    /// make impossible to express. Display-only -- it is not recorded in the
    /// manifest, and `dump` does not emit it.
    pub when_to_use: Option<String>,
    /// Optional link target relative to `~/.claude` (from `mind.toml`); `None`
    /// means use the default location for the kind.
    pub link_rel: Option<String>,
    /// A tool's entrypoint, relative to the item dir (from `TOOL.md` frontmatter
    /// or a `mind.toml` override). What `{{tools:name}}` resolves to. Tools only.
    pub bin: Option<String>,
    /// A per-item build command run in staging at install (from `TOOL.md`
    /// frontmatter or a `mind.toml` override). `None` means no build step.
    pub build: Option<String>,
    /// Explicit intra-source dependency refs declared in the item's frontmatter
    /// `requires:` key (DEP-4). Whitespace-split raw strings as written, e.g.
    /// `["skill:x", "agent:y"]`. Empty when absent.
    pub requires: Vec<String>,
    /// The item's effective ignore patterns (IGN-1), resolved at scan: the
    /// item's own `[[items]].ignore` when it declared one, else the source's
    /// `[source].ignore`. `None` until [`resolve_ignores`] fills it in, which
    /// `scan_source_at` does for every item it produces; read it through
    /// [`CatalogItem::ignore_set`] rather than directly, so the built-in VCS
    /// set (IGN-2) is never accidentally skipped.
    pub ignore: Option<Vec<String>>,
    /// Item-relative file paths opted into token expansion via the frontmatter
    /// `expand:` key (NS-57). Whitespace-split, a leading `./` dropped, e.g.
    /// `["resources/pr.py"]`. At install these non-markdown files are expanded
    /// like markdown, with path tokens rendered absolute (TOOL-20). Empty when
    /// absent.
    pub expand: Vec<String>,
    /// The item's full resolved lifecycle hooks (HOOK-86, HOOK-132), in
    /// execution order, from whichever ONE declaration site supplied them: a
    /// root `mind.toml` `[[items]]` entry (its scalar `install`/`update`/
    /// `uninstall` shorthand folded in ahead of its `[[items.hooks]]` array),
    /// else the item directory's own `mind.toml` `[[hooks]]` (HOOK-131), else
    /// the item's frontmatter scalars (HOOK-130). The sites do not merge, so
    /// this list always matches something as written in the source. Every
    /// consumer reads hooks from here: execution, `mind review` (HOOK-134), and
    /// `hooks list`.
    pub hooks: Vec<ResolvedHook>,
}

impl CatalogItem {
    /// The name this item installs under: bare, or `<prefix>:<bare>` if namespaced.
    pub fn effective_name(&self) -> String {
        namespace::apply(&self.name, &self.prefix)
    }

    /// Whether this item's UNPREFIXED source spelled a namespace into its bare
    /// name (DSC-99).
    ///
    /// A prefix component may not contain `:` (`namespace::is_safe_prefix_component`,
    /// NS-72), but an item name may: commands.md CMD-2/CMD-6 recommend the
    /// spelling for a command group (`commands/frontend:build.md`), so the
    /// character cannot be banned. The consequence is that an unprefixed source
    /// shipping `commands/acme:deploy.md` installs `acme:deploy`, which reads
    /// exactly like `deploy` from a source prefixed `acme`. This predicate is
    /// the detection the identity itself cannot provide; it is pure, and the
    /// verbs that decide trust (`meld`, `learn`, `review`) are what report it.
    ///
    /// spec: DSC-99
    pub fn forges_namespace(&self) -> bool {
        self.prefix.is_none() && self.name.contains(':')
    }

    /// The harness-visible name for an agent: the frontmatter `name:` field when
    /// it is non-empty and a safe single path component, else the bare catalog
    /// name (`self.name`). Returns `None` for non-agent kinds.
    ///
    /// The Claude harness keys an agent by its frontmatter `name`, not its
    /// filename, so this is the name mind links the agent under in each agent
    /// home (NS-40).
    pub fn agent_harness_name(&self) -> Option<String> {
        // spec: NS-40
        if self.kind != ItemKind::Agent {
            return None;
        }
        if let Ok(text) = frontmatter::text_capped(&self.path)
            && let Some(fm_name) = frontmatter::field(&text, "name")
        {
            let trimmed = fm_name.trim().to_string();
            if !trimmed.is_empty() && is_safe_item_name(&trimmed) {
                return Some(trimmed);
            }
        }
        // Fall back to the bare catalog name (file stem).
        Some(self.name.clone())
    }

    /// A tool's entrypoint relative to its dir, for `{{tools:name}}`: the
    /// declared `bin`, else the convention default `<name>` (a file named after
    /// the tool at the dir root) when that file is present in the source. `None`
    /// for non-tools or a tool with no resolvable entrypoint.
    pub fn resolved_bin(&self) -> Option<String> {
        if self.kind != ItemKind::Tool {
            return None;
        }
        if let Some(bin) = &self.bin {
            return Some(bin.clone());
        }
        self.path
            .join(&self.name)
            .is_file()
            .then(|| self.name.clone())
    }

    /// This item's resolved install hooks (HOOK-86), in execution order.
    pub fn install_hooks(&self) -> Vec<&ResolvedHook> {
        self.hooks
            .iter()
            .filter(|h| h.event == HookEvent::Install)
            .collect()
    }

    /// This item's resolved update hooks (HOOK-120, HOOK-125), in execution
    /// order: what runs in place of the install hooks when the item is
    /// re-installed over an existing install.
    // spec: HOOK-125
    pub fn update_hooks(&self) -> Vec<&ResolvedHook> {
        self.hooks
            .iter()
            .filter(|h| h.event == HookEvent::Update)
            .collect()
    }

    /// The hooks to run when installing this item: its update hooks when this
    /// is a re-install over an existing install of the same effective name and
    /// the item declares any, else its install hooks (HOOK-125).
    // spec: HOOK-125
    pub fn install_time_hooks(&self, is_update: bool) -> Vec<&ResolvedHook> {
        if is_update {
            let update = self.update_hooks();
            if !update.is_empty() {
                return update;
            }
        }
        self.install_hooks()
    }

    /// This item's resolved uninstall hooks (HOOK-86), in execution order.
    pub fn uninstall_hooks(&self) -> Vec<&ResolvedHook> {
        self.hooks
            .iter()
            .filter(|h| h.event == HookEvent::Uninstall)
            .collect()
    }

    /// User-facing key, using the effective (possibly prefixed) name.
    ///
    /// Returns an [`ItemKey`] (DSC-95): `key()` embeds the bare name, which is
    /// source-controlled (a filename or `[[items]]` value) and can carry
    /// ANSI/control/bidi code points, so the raw and display readings are
    /// distinct types. `.as_str()` for identity (matching store/manifest
    /// identity); `.display()` at every human/`--json` print site -- `ItemKey`
    /// has no `Display`, so passing it straight to `println!`/`format!` is a
    /// compile error. This mirrors the single-capture-point sanitize the
    /// description gets in `build_item` (DSC-94), for the field that keys
    /// identity and so cannot be sanitized in place.
    pub fn key(&self) -> ItemKey {
        ItemKey::new(format!("{}:{}", self.kind.as_str(), self.effective_name()))
    }

    /// Where a finding is: the item, and `file` (under `root`, the directory
    /// the item's files are laid out in) unless it is the item's main file.
    /// Sanitized.
    // spec: CLI-290
    pub fn locate(&self, root: &Path, file: &Path) -> String {
        let key = self.display_key();
        match file.strip_prefix(root) {
            Ok(rel) if !rel.as_os_str().is_empty() && self.anchor_file() != rel.to_str() => {
                let rel = crate::sanitize::strip_ansi(&rel.to_string_lossy());
                format!("{key}: {rel}")
            }
            _ => key,
        }
    }

    /// This item's compiled ignore set (IGN-1/IGN-2): its resolved patterns
    /// plus the built-in VCS directories, which apply whether or not the source
    /// declared anything.
    pub fn ignore_set(&self) -> Result<crate::ignore::IgnoreSet> {
        crate::ignore::IgnoreSet::new(
            self.ignore.as_deref().unwrap_or_default(),
            &self.key().display(),
        )
    }

    /// This item's content hash (LIFE-15), excluding what its ignore set
    /// removes (IGN-10).
    ///
    /// Every drift comparison goes through here rather than calling
    /// `hash::hash_path` on `self.path`: the recorded manifest hash was computed
    /// with this item's ignores applied, so a comparison hash computed without
    /// them would differ forever and report permanent, unfixable drift.
    pub fn content_hash(&self) -> Result<String> {
        crate::hash::hash_path_ignoring(&self.path, &self.ignore_set()?)
    }

    /// The item's anchor file, the one an ignore pattern may not exclude
    /// (IGN-5): `SKILL.md` / `TOOL.md` for a directory item, and for a
    /// single-file item the file itself, which is the item.
    ///
    /// A tool's `TOOL.md` is optional (a tool needs no anchor file at all), so
    /// IGN-5 protects it only when the tool actually has one: a tool with no
    /// `TOOL.md` has nothing under it named `TOOL.md` for an ignore pattern to
    /// exclude, so naming that file in an error would refer to a file the tool
    /// does not ship.
    pub fn anchor_file(&self) -> Option<&'static str> {
        match self.kind {
            ItemKind::Skill => Some("SKILL.md"),
            ItemKind::Tool => self.path.join("TOOL.md").is_file().then_some("TOOL.md"),
            // An agent/rule/command/workflow item IS its file: `path` names the
            // file, so there is nothing under the item an ignore pattern could
            // match.
            ItemKind::Agent | ItemKind::Rule | ItemKind::Command | ItemKind::Workflow => None,
            // spec: RES-5 -- a resource has no anchor file; every file under it
            // is content.
            ItemKind::Resource => None,
        }
    }

    /// The description as a display surface shows it: the description itself,
    /// with a workflow's `whenToUse` appended as `<description> - <whenToUse>`,
    /// the way the harness's own workflow list renders the pair (WF-51).
    ///
    /// This is the HUMAN display join: `probe --no-tui`, the probe TUI's
    /// catalog rows, and query matching ([`matches_query`]) go through here.
    /// An item with no `whenToUse` -- every item of every other kind -- reads
    /// exactly as `description` does.
    ///
    /// The `--json` surfaces do NOT use it: `probe --json` and `recall --json`
    /// emit `description` unchanged and `whenToUse` as its own `when_to_use`
    /// key (WF-62), so a JSON consumer never has to split the joined string.
    ///
    /// spec: WF-51
    pub fn display_description(&self) -> Option<String> {
        match (&self.description, &self.when_to_use) {
            (Some(d), Some(w)) => Some(format!("{d} - {w}")),
            (Some(d), None) => Some(d.clone()),
            // A workflow whose `meta` gave a `whenToUse` and no `description`
            // is malformed by the harness's own rules (WF-30 reports it), but
            // showing what it does have beats showing nothing.
            (None, Some(w)) => Some(w.clone()),
            (None, None) => None,
        }
    }

    /// Convenience for [`ItemKey::display`] on `self.key()` (DSC-95).
    pub fn display_key(&self) -> String {
        self.key().display()
    }

    /// The bare name sanitized for display (DSC-95); see [`Self::display_key`].
    pub fn display_name(&self) -> String {
        crate::sanitize::strip_ansi(&self.name)
    }

    /// The effective (possibly prefixed) name sanitized for display (DSC-95);
    /// see [`Self::display_key`]. Used for the `--json` `name` field.
    pub fn display_effective_name(&self) -> String {
        crate::sanitize::strip_ansi(&self.effective_name())
    }

    /// This item as a reference to it sees it. The one place the mapping lives.
    pub fn as_sibling(&self) -> namespace::Sibling {
        namespace::Sibling {
            kind: self.kind,
            name: self.name.clone(),
            bin: self.resolved_bin(),
            prefix: self.prefix.clone(),
            plugin: self.plugin.clone(),
        }
    }
}

/// True when `query` matches the item by effective name or description,
/// case-insensitively. An empty query matches everything. (spec: CLI-85)
pub(crate) fn matches_query(item: &CatalogItem, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    let q = query.to_lowercase();
    if item.effective_name().to_lowercase().contains(&q) {
        return true;
    }
    // spec: WF-51 -- the displayed description, so a query matches the
    // `whenToUse` a workflow row actually shows.
    item.display_description()
        .is_some_and(|d| d.to_lowercase().contains(&q))
}

thread_local! {
    /// Stable identities `(source, kind, bare name)` a scan on this thread
    /// dropped for an unreadable item manifest (DSC-98).
    static UNREADABLE: std::cell::RefCell<std::collections::HashSet<(String, ItemKind, String)>> =
        std::cell::RefCell::new(std::collections::HashSet::new());
}

fn record_unreadable(source: &str, kind: ItemKind, name: &str) {
    UNREADABLE.with(|u| {
        u.borrow_mut()
            .insert((source.to_string(), kind, name.to_string()))
    });
}

/// Whether a scan in this process dropped the item `(source, kind, name)`
/// because its own manifest could not be read (DSC-98). The source still
/// ships such an item, so its absence from the catalog is not a removal
/// upstream and nothing prunes it (LIFE-57, CLI-245).
// spec: DSC-123
pub fn dropped_as_unreadable(source: &str, kind: ItemKind, name: &str) -> bool {
    UNREADABLE.with(|u| {
        u.borrow()
            .contains(&(source.to_string(), kind, name.to_string()))
    })
}

thread_local! {
    /// The items scans on this thread did not offer, while
    /// [`collecting_dropped`] runs.
    static DROPPED: std::cell::RefCell<Option<Vec<String>>> =
        const { std::cell::RefCell::new(None) };
}

/// Report an item of `source` the scan does not offer: `what` names it and
/// `why` says what is wrong with it, both sanitized by the caller. A warning,
/// once per process however many scans a verb runs, unless the caller of the
/// scan collects these ([`collecting_dropped`]).
// spec: DSC-96 DSC-98 DSC-102 DSC-129
fn warn_dropped(source: &Source, what: &str, why: &str) {
    warn_or_collect(
        format!("{what} is not offered: {why}"),
        format!(
            "warning: skipping {what} in source '{}': {why}",
            crate::sanitize::strip_ansi(&source.name)
        ),
    );
}

/// Add `message` to what [`collecting_dropped`] collects, or print `warning`.
fn warn_or_collect(message: String, warning: String) {
    let collected = DROPPED.with(|d| match d.borrow_mut().as_mut() {
        Some(list) => {
            list.push(message);
            true
        }
        None => false,
    });
    if collected {
        return;
    }
    static WARNED: std::sync::Mutex<BTreeSet<String>> = std::sync::Mutex::new(BTreeSet::new());
    let mut warned = WARNED.lock().unwrap_or_else(|p| p.into_inner());
    // A muted warning is not one the user has seen (DSC-102).
    if !crate::render::scan_quiet() && warned.insert(warning.clone()) {
        crate::render::scan_warn(warning);
    }
}

/// Run `scan`, returning beside its result one message per item it did not
/// offer, in place of the warnings.
// spec: CLI-295
pub(crate) fn collecting_dropped<T>(scan: impl FnOnce() -> T) -> (T, Vec<String>) {
    DROPPED.with(|d| *d.borrow_mut() = Some(Vec::new()));
    let result = scan();
    let dropped = DROPPED.with(|d| d.borrow_mut().take()).unwrap_or_default();
    (result, dropped)
}

/// Scan the sources of `registry` for installable items, for a verb acting on
/// the one source it names (via a one-source registry): any scan failure is the
/// call's error, except a linked working tree that has vanished
/// ([`MindError::LinkedSourceGone`]), which yields a stderr warning and no
/// items. A verb reading every melded source uses [`scan_melded`].
pub fn scan(paths: &Paths, registry: &Registry) -> Result<Vec<CatalogItem>> {
    // spec: PRG-4 -- the scan prints only through `render::scan_warn`, which
    // clears the spinner first.
    let _step = crate::progress::step_if_idle(|| "scanning melded sources".to_string());
    let mut items = Vec::new();
    for source in &registry.sources {
        items.extend(scan_one(paths, source)?);
    }
    Ok(items)
}

/// A source that could not be scanned, by name, and why.
pub type Unread = (String, MindError);

/// The items of every source that can be scanned, and each that cannot. Prints
/// nothing: the caller names the failures with [`warn_unread`], or fails with
/// the one its argument names.
// spec: CLI-283
pub fn scan_each(paths: &Paths, registry: &Registry) -> (Vec<CatalogItem>, Vec<Unread>) {
    // spec: PRG-4
    let _step = crate::progress::step_if_idle(|| "scanning melded sources".to_string());
    let mut items = Vec::new();
    let mut unread = Vec::new();
    for source in &registry.sources {
        match scan_one_strict(paths, source) {
            Ok(found) => items.extend(found),
            Err(e) => unread.push((source.name.clone(), e)),
        }
    }
    (items, unread)
}

/// [`scan_each`], warning about each source that cannot be scanned.
// spec: CLI-283
pub fn scan_melded(paths: &Paths, registry: &Registry) -> (Vec<CatalogItem>, Vec<Unread>) {
    let (items, unread) = scan_each(paths, registry);
    warn_unread(&unread);
    (items, unread)
}

/// Warn on stderr about each source a scan left out, once per source per
/// process however many scans a verb runs.
// spec: CLI-283
pub fn warn_unread(unread: &[Unread]) {
    static WARNED: std::sync::Mutex<std::collections::BTreeSet<String>> =
        std::sync::Mutex::new(std::collections::BTreeSet::new());
    for (name, e) in unread {
        let first = WARNED
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(name.clone());
        if !first {
            continue;
        }
        crate::render::scan_warn(match e {
            // spec: CLI-212 -- names the source itself.
            MindError::LinkedSourceGone { .. } => format!("warning: {e}"),
            _ => format!(
                "warning: could not scan source '{}': {}",
                crate::sanitize::strip_ansi(name),
                // spec: CLI-279
                crate::sanitize::strip_ansi_lines(e.to_string().trim_end())
            ),
        });
    }
}

/// [`scan`] for a removal, which goes on without a source it cannot scan: the
/// items of the others, and the name and error of each that failed.
// spec: HOOK-203
pub fn scan_readable(paths: &Paths, registry: &Registry) -> (Vec<CatalogItem>, Vec<Unread>) {
    let _step = crate::progress::step_if_idle(|| "scanning melded sources".to_string());
    let mut items = Vec::new();
    let mut unread = Vec::new();
    for source in &registry.sources {
        match scan_one(paths, source) {
            Ok(found) => items.extend(found),
            Err(e) => unread.push((source.name.clone(), e)),
        }
    }
    (items, unread)
}

/// Fail when `source`'s `mind.toml` cannot be read, with the error a scan of it
/// gives. A source that ships none passes.
// spec: HOOK-204
pub fn check_mindfile(paths: &Paths, source: &Source) -> Result<()> {
    MindToml::load(&source.clone_dir(paths))
        .map(drop)
        .map_err(|e| melded_load_error(source, e))
}

/// One source's catalog, every failure an error, a linked working tree that is
/// gone included, and nothing printed. For a caller that acts on this one
/// source, or that skips a source it cannot scan without speaking for it.
// spec: CLI-212 CLI-213
pub fn scan_one_strict(paths: &Paths, source: &Source) -> Result<Vec<CatalogItem>> {
    let mut items = Vec::new();
    scan_source(paths, source, &mut items)?;
    Ok(items)
}

/// [`scan`] for a single source. A linked source whose working tree is gone
/// yields no items and a warning rather than an error, as in the full scan.
pub fn scan_one(paths: &Paths, source: &Source) -> Result<Vec<CatalogItem>> {
    match scan_one_strict(paths, source) {
        Ok(items) => Ok(items),
        // spec: CLI-212 CLI-213
        Err(e @ MindError::LinkedSourceGone { .. }) => {
            // spec: DSC-102 -- muted while the TUI owns the terminal.
            crate::render::scan_warn(format!("warning: {e}"));
            Ok(Vec::new())
        }
        Err(e) => Err(e),
    }
}

/// Source names already warned about a reserved-word prefix in this process
/// (DSC-112), so the warning prints once per source however many scans a verb
/// runs.
static WARNED_RESERVED: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<String>>> =
    std::sync::OnceLock::new();

/// True the first time it is called for `source_name` in this process.
///
/// spec: DSC-112
fn first_reserved_warning(source_name: &str) -> bool {
    let set = WARNED_RESERVED.get_or_init(Default::default);
    // A poisoned lock only means another thread panicked mid-insert; the set
    // is still usable, and a duplicate warning beats none.
    let mut guard = set.lock().unwrap_or_else(|e| e.into_inner());
    guard.insert(source_name.to_string())
}

/// Source names already warned about an unmet `min-mind-version` in this
/// process (DSC-40), so the warning prints once per source per run.
static WARNED_VERSION: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<String>>> =
    std::sync::OnceLock::new();

/// True the first time it is called for `source_name` in this process. Meld
/// calls it when it shows its own warning, so the scan after it stays quiet.
///
/// spec: DSC-40
pub(crate) fn first_version_warning(source_name: &str) -> bool {
    let set = WARNED_VERSION.get_or_init(Default::default);
    let mut guard = set.lock().unwrap_or_else(|e| e.into_inner());
    guard.insert(source_name.to_string())
}

/// The warning for a source whose `min-mind-version` this binary does not
/// meet (DSC-40, DSC-116).
pub(crate) fn newer_mind_warning(source_name: &str, required: &str) -> String {
    format!(
        "warning: source '{}' requires mind >= {}, but this is mind {}; it may not work as \
         expected. Run `mind evolve` to update",
        crate::sanitize::strip_ansi(source_name),
        required,
        env!("CARGO_PKG_VERSION"),
    )
}

/// [`scan_one_strict`] appending to `out`, which a failed scan may leave with
/// some of the source's items.
fn scan_source(paths: &Paths, source: &Source, out: &mut Vec<CatalogItem>) -> Result<()> {
    let clone_root = source.clone_dir(paths);
    let scanned = scan_root(&clone_root, source, out)?;
    // spec: LOBE-1 -- the lobe the checked-out `mind.toml` declares, for the
    // installs that follow this scan.
    paths.set_source_lobe(&source.name, scanned.lobe.as_deref());
    Ok(())
}

/// Scan a source whose clone root is known directly (e.g. for `review`, where
/// the directory may not live under the standard sources tree).
pub(crate) fn scan_source_at(
    clone_root: impl AsRef<std::path::Path>,
    source: &Source,
    out: &mut Vec<CatalogItem>,
) -> Result<()> {
    scan_source_reporting(clone_root.as_ref(), source, out).map(drop)
}

/// [`scan_source_at`], returning the convention resources the RES-3 pruning
/// dropped from `out`, for `review`'s `unreferenced-resource` advisory
/// (RES-14).
pub(crate) fn scan_source_reporting(
    clone_root: &Path,
    source: &Source,
    out: &mut Vec<CatalogItem>,
) -> Result<Vec<CatalogItem>> {
    scan_root(clone_root, source, out).map(|s| s.dropped)
}

/// What [`scan_root`] reports beside the items it appends.
struct Scanned {
    /// The convention resources RES-3 pruned from `out`.
    dropped: Vec<CatalogItem>,
    /// The lobe the checked-out `mind.toml` declares (LOBE-1).
    lobe: Option<String>,
}

fn scan_root(clone_root: &Path, source: &Source, out: &mut Vec<CatalogItem>) -> Result<Scanned> {
    // spec: CLI-212 -- a linked source's working tree can vanish after meld (a
    // relocated or deleted /tmp fixture, a `cd` past a relative clean-up).
    // Detect it here, before `MindToml::load`'s NotFound-as-absent handling or
    // a convention-scan `InvalidRoot` obscure the real cause with a less
    // actionable message.
    if !clone_root.is_dir() {
        return Err(if source.is_linked() {
            MindError::LinkedSourceGone {
                source_name: source.name.clone(),
                path: clone_root.display().to_string(),
            }
        } else {
            // spec: CLI-210
            MindError::NoClone {
                source_name: source.name.clone(),
            }
        });
    }
    // spec: DSC-112 -- a source melded before a prefix word became reserved
    // still fails `MindToml::load`'s NS-25 check on every scan, and the bare
    // `ReservedPrefix` message is written for a meld that has not happened yet.
    // Re-point it at the one thing an already-melded user can do. A removed key
    // (DSC-127) is the same case.
    let mindfile = MindToml::load(clone_root).map_err(|e| melded_load_error(source, e))?;
    let lobe = mindfile.as_ref().and_then(|m| m.source.lobe.clone());

    // spec: DSC-40 -- a source that wants a newer `mind` is scanned anyway,
    // with a warning: meld already asked before registering it (DSC-116), and
    // failing every later verb would take the whole lobe down over it.
    if let Some(required) = crate::discovery::mindfile::unmet_min_version(mindfile.as_ref())
        && first_version_warning(&source.name)
    {
        crate::render::scan_warn(newer_mind_warning(&source.name, required));
    }

    // Effective prefix: consumer alias wins over the repo's own declaration. An
    // empty alias (`--namespace ''`, or the meld prompt's "no prefix" choice) is the
    // explicit "no prefix" override and suppresses a declared `[source].namespace`.
    // Both inputs are validated where they are SET (the `--namespace`
    // alias in commands/, the `[source].namespace` at mindfile load) -- but a
    // registry entry is never re-validated, and the reserved list grows: an
    // alias recorded before `workflow` (or any future kind word) joined it is
    // still in `sources.json` and still in effect here.
    let prefix = source
        .alias
        .clone()
        .or_else(|| mindfile.as_ref().and_then(|m| m.source.prefix.clone()))
        .filter(|p| !p.is_empty());
    // spec: DSC-112 -- advisory, not a gate: the items are installed under this
    // prefix already, and failing every scanning verb would take the user's
    // whole lobe down over a naming problem. Warn and carry on, the way the
    // unguarded-reference and vanished-source paths do.
    // A verb can scan the same source several times in one run (upgrade syncs,
    // then rescans), so the warning is printed once per source per process.
    if let Some(p) = &prefix
        && matches!(
            namespace::validate_prefix(p),
            Err(MindError::ReservedPrefix { .. })
        )
        && first_reserved_warning(&source.name)
    {
        crate::render::scan_warn(format!(
            "warning: source '{}': its namespace prefix '{}' is a word mind now reserves, so \
             '{}:<name>' reads as a kind-qualified ref rather than a namespaced item; unmeld \
             it, then re-meld with `--namespace <other>` to rename it",
            crate::sanitize::strip_ansi(&source.name),
            crate::sanitize::strip_ansi(p),
            crate::sanitize::strip_ansi(p),
        ));
    }

    // spec: IGN-1 -- the source-level list every item falls back to when it
    // declared none of its own. Captured before the branches below so both the
    // item-link path and the ordinary scan resolve against the same list.
    let source_ignore: Vec<String> = mindfile
        .as_ref()
        .and_then(|m| m.source.ignore.clone())
        .unwrap_or_default();
    let scan_start = out.len();

    // spec: LNK-7 -- an item-link instance's catalog is exactly the linked
    // skill. The repo's declared inventory (an authoritative mind.toml, a
    // .claude-plugin/ manifest) does not gate it; the DSC-40 version gate and
    // the [source] metadata handled above still apply.
    if let Some(item_path) = &source.item_path {
        scan_item_link(clone_root, source, &prefix, item_path, out)?;
        resolve_ignores(&mut out[scan_start..], &source_ignore)?;
        return Ok(Scanned {
            dropped: Vec::new(),
            lobe,
        });
    }

    // spec: MKT-19 -- as for an item link, the rest of the repo is not read: its
    // inventory, and the manifests at its root, are about something else.
    if let Some(plugin) = listed_plugin(clone_root, source, &prefix)? {
        scan_plugins(clone_root, source, &[plugin], out)?;
        resolve_ignores(&mut out[scan_start..], &source_ignore)?;
        return Ok(Scanned {
            dropped: Vec::new(),
            lobe,
        });
    }

    let base_start = out.len();
    let addroot_prefix = scan_source_layers(clone_root, source, mindfile.as_ref(), &prefix, out)?;
    let add_start = out.len();
    // spec: DSC-84 -- the consumer's --add-root roots compose with whatever
    // layer the match above found authoritative.
    // spec: DSC-86 -- add-root items use the layer's effective prefix: for a
    // single-plugin source that is the plugin-name default, so the whole meld
    // shares one namespace.
    scan_add_roots(clone_root, source, &addroot_prefix, base_start, out)?;
    // spec: RES-3 RES-4 -- convention resources are offered only when
    // referenced. An authoritative mind.toml's own items are declared, so
    // only what the added roots contributed is convention there; otherwise
    // (convention or a plugin manifest, which has no resources) everything
    // from `base_start` on is.
    let convention_from = if mindfile.as_ref().is_some_and(|m| m.is_authoritative()) {
        add_start
    } else {
        base_start
    };
    let dropped = prune_unreferenced_resources(out, base_start, convention_from);
    // spec: IGN-1 -- one resolution point for every item this scan produced,
    // whatever discovery layer found it (convention, an authoritative
    // mind.toml, a plugin manifest, or an added root).
    resolve_ignores(&mut out[scan_start..], &source_ignore)?;
    Ok(Scanned { dropped, lobe })
}

/// The convention resources among `items` that no other item references
/// (RES-3), as indices into `items`. `convention_from` is the index the
/// convention-discovered part of `items` starts at (RES-4: a declared resource
/// is never a candidate). Every item that is not a candidate is a root, so a
/// candidate survives when a root depends on it, directly or through another
/// surviving candidate (`deps::reachable`).
fn unreferenced_resources(items: &[CatalogItem], convention_from: usize) -> Vec<usize> {
    let is_candidate = |i: usize| i >= convention_from && items[i].kind == ItemKind::Resource;
    if !(0..items.len()).any(is_candidate) {
        return Vec::new();
    }
    let roots: Vec<usize> = (0..items.len()).filter(|&i| !is_candidate(i)).collect();
    let reached = crate::deps::reachable(items, &roots, read_item_text);
    (0..items.len())
        .filter(|&i| is_candidate(i) && !reached.contains(&i))
        .collect()
}

/// Remove the convention resources no item references from `out[start..]`
/// (RES-3) and return them. Silent: an unreferenced entry under `resources/`
/// is most often something unrelated to the source's items (a project's
/// install script), so `review` is where an author hears about it (RES-14).
fn prune_unreferenced_resources(
    out: &mut Vec<CatalogItem>,
    start: usize,
    convention_from: usize,
) -> Vec<CatalogItem> {
    let drop: std::collections::HashSet<usize> =
        unreferenced_resources(&out[start..], convention_from - start)
            .into_iter()
            .map(|i| i + start)
            .collect();
    if drop.is_empty() {
        return Vec::new();
    }
    let mut dropped = Vec::new();
    let mut kept = Vec::with_capacity(out.len() - drop.len());
    for (i, item) in std::mem::take(out).into_iter().enumerate() {
        if drop.contains(&i) {
            dropped.push(item);
        } else {
            kept.push(item);
        }
    }
    *out = kept;
    dropped
}

/// An item's token-expanding text, concatenated, for finding the items it
/// references (DEP-1, RES-3): the files install expands tokens in
/// (`namespace::item_expands_tokens`, NS-53/NS-57), read no-follow (DSC-108)
/// and as far as install reads them.
// spec: DSC-125
pub(crate) fn read_item_text(item: &CatalogItem) -> String {
    let mut buf = String::new();
    for file in item_files(item) {
        if !namespace::item_expands_tokens(item, &item.path, &file) {
            continue;
        }
        if !is_regular_file_nofollow(&file) {
            continue;
        }
        // DSC-125: the item's total text is bounded too, not just each file.
        if buf.len() as u64 > crate::limits::CONTENT_SIZE_LIMIT {
            break;
        }
        if let Ok(content) = crate::limits::read_text_capped(&file) {
            buf.push_str(&content);
            buf.push('\n');
        }
    }
    buf
}

/// Re-word a `MindToml::load` failure for a source that is already melded, when
/// a newer `mind` can refuse a file an older one read: a declared
/// `[source].namespace` that is now a reserved word, or a removed key.
///
/// Every other load failure passes through untouched. These two carry advice
/// for the file's author or for a meld that has not happened yet, with no
/// mention of the source or of `unmeld`.
///
/// spec: DSC-112 DSC-127
fn melded_load_error(source: &Source, e: MindError) -> MindError {
    match e {
        MindError::ReservedPrefix { prefix } => MindError::MeldedSourceReservedPrefix {
            source_name: crate::sanitize::strip_ansi(&source.name),
            prefix: crate::sanitize::strip_ansi(&prefix),
        },
        MindError::RemovedKey {
            path, key, instead, ..
        } => MindError::RemovedKey {
            path,
            key,
            instead,
            melded: Some(source.name.clone()),
        },
        other => other,
    }
}

/// Fill in each item's effective ignore list and validate it (IGN-1/4/5/12).
///
/// An item that declared its own list keeps it (the list REPLACES the source's
/// rather than adding to it); an item that declared none inherits the source's.
/// The built-in VCS set is not stored here: it lives in
/// [`crate::ignore::IgnoreSet`] and applies to every item either way, so it
/// cannot be lost by an item declaring an empty list.
fn resolve_ignores(items: &mut [CatalogItem], source_ignore: &[String]) -> Result<()> {
    // spec: DSC-95 -- the literal declaration site named below carries no
    // source-controlled text, so it needs no sanitizing (unlike a display key,
    // which does and gets it from `display_key()`).
    const SOURCE_LABEL: &str = "mind.toml [source].ignore";
    for item in items.iter_mut() {
        // M9-a: capture whether THIS item declared its own list before it gets
        // overwritten by the inherited one below, so an error can still name
        // where the bad pattern was actually written. Without this, a bad
        // entry in `[source].ignore` is reported against whichever item's scan
        // happened to reach the check first (`skill:a: invalid ignore pattern
        // ...`), sending the author to look for an `ignore` key on that item
        // that does not exist, and the blamed item can change across a re-run.
        let declared_own = item.ignore.is_some();
        if !declared_own {
            item.ignore = Some(source_ignore.to_vec());
        }
        let label = if declared_own {
            item.display_key()
        } else {
            SOURCE_LABEL.to_string()
        };
        // Compiling validates every pattern (IGN-4) at scan, so a malformed or
        // unsafe entry is reported when the source is read rather than at the
        // install that would silently not exclude what it names. Compiled
        // directly here (not via `item.ignore_set()`, which always labels by
        // the item) so the error names the declaration site above.
        let set =
            crate::ignore::IgnoreSet::new(item.ignore.as_deref().unwrap_or_default(), &label)?;

        // spec: IGN-5 -- an item may not ignore the file that defines it, which
        // would install it as an empty directory that discovery still offers.
        if let Some(anchor) = item.anchor_file()
            && set.is_under_ignored(std::path::Path::new(anchor))
        {
            let entry = item
                .ignore
                .as_deref()
                .unwrap_or_default()
                .iter()
                .find(|e| {
                    crate::ignore::IgnoreSet::new(std::slice::from_ref(e), "")
                        .is_ok_and(|one| one.is_under_ignored(std::path::Path::new(anchor)))
                })
                .cloned()
                .unwrap_or_else(|| anchor.to_string());
            return Err(MindError::IgnoresOwnAnchor {
                item: label,
                entry: crate::sanitize::strip_ansi(&entry),
                anchor: anchor.to_string(),
            });
        }

        // spec: IGN-12 -- `expand:` and `ignore` naming the same file
        // contradict each other; that is an authoring mistake, named rather
        // than resolved by a silent precedence rule.
        for file in &item.expand {
            let rel = std::path::Path::new(file);
            if !set.is_under_ignored(rel) {
                continue;
            }
            let entry = item
                .ignore
                .as_deref()
                .unwrap_or_default()
                .iter()
                .find(|e| {
                    crate::ignore::IgnoreSet::new(std::slice::from_ref(e), "")
                        .is_ok_and(|one| one.is_under_ignored(rel))
                })
                .cloned()
                // L14: when no declared entry matched, the exclusion came from
                // the built-in set; name the specific one (`.git`/`.hg`/`.svn`/
                // `.bzr`) rather than the generic "a built-in ignore" prose.
                .or_else(|| builtin_match(rel).map(str::to_string))
                .unwrap_or_else(|| "a built-in ignore".to_string());
            return Err(MindError::ExpandsIgnoredFile {
                item: label,
                file: crate::sanitize::strip_ansi(file),
                entry: crate::sanitize::strip_ansi(&entry),
            });
        }
    }
    Ok(())
}

/// Whether `rel` (or an ancestor of it) has a path component that names one of
/// the built-in VCS directories (IGN-2), so an error can name the specific
/// built-in that excluded a path instead of a generic placeholder (L14).
fn builtin_match(rel: &Path) -> Option<&'static str> {
    rel.components().find_map(|c| match c {
        std::path::Component::Normal(name) => crate::ignore::BUILTIN_IGNORES
            .iter()
            .find(|n| **n == name.to_string_lossy())
            .copied(),
        _ => None,
    })
}

#[cfg(test)]
mod tests;

/// Plugin-manifest discovery tests (MKT-1..6).
/// Spec IDs for these are cited from tests/cli/; these are unit tests only.
#[cfg(test)]
mod plugin_tests;

#[cfg(test)]
mod lifecycle_tests;
