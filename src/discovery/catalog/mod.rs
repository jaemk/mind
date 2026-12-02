//! Scanning melded sources for installable items.
//!
//! By convention (mirrors the `agents` repo layout):
//! - `skills/<name>/SKILL.md`  -> skill   `<name>`
//! - `agents/<name>.md`        -> agent   `<name>`
//! - `rules/<name>.md`         -> rule    `<name>`
//! - `commands/<name>.md`      -> command `<name>`
//! - `tools/<name>/`           -> tool    `<name>` (no anchor file required)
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

mod fs;
mod plugin;
pub(crate) use fs::*;
pub use plugin::*;

/// One installable item discovered in a source.
///
/// The catalog is source truth: `name` is the item's *bare* name exactly as it
/// appears in the repo. The namespace prefix and `{{ns:}}` token expansion are
/// install-time transforms, applied by `install.rs`, not baked in here. The
/// stable identity of an item is therefore `(source, kind, name)`, which is what
/// `upgrade` matches on across a prefix change.
#[derive(Debug, Clone)]
pub struct CatalogItem {
    pub kind: ItemKind,
    /// Bare name as it appears in the source.
    pub name: String,
    /// The source `name` it belongs to.
    pub source: String,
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
    /// `expand:` key (NS-57). Whitespace-split raw strings as written, e.g.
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

    /// This item as a path-token resolution sibling (namespace/), carrying its
    /// kind, bare name, and resolved `bin`. `PathSibling` exists so `namespace`
    /// need not depend on `catalog`; this is the one place the mapping lives.
    pub fn as_path_sibling(&self) -> namespace::PathSibling {
        namespace::PathSibling {
            kind: self.kind,
            name: self.name.clone(),
            bin: self.resolved_bin(),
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

/// Scan every melded source for installable items.
///
/// A source whose linked working tree has vanished
/// ([`MindError::LinkedSourceGone`]) is skipped with a stderr warning rather
/// than aborting the whole walk (CLI-212, CLI-213): the one dead source no
/// longer takes down `recall`/`probe`/`learn` for every other source. Every
/// other scan failure (a version gate, a bad `--root`, a duplicate item, ...)
/// still aborts the whole call exactly as before -- this is a narrow
/// degradation for the one failure mode a user cannot fix by re-running the
/// same command. A targeted single-source scan (`meld`'s or `learn`'s own
/// fresh clone, via a one-source registry) is unaffected in practice: the
/// directory it just cloned into cannot itself be gone.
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

/// One source's catalog, every failure an error and nothing printed: for a
/// caller that skips a source it cannot scan without speaking for it.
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

pub(crate) fn scan_source(
    paths: &Paths,
    source: &Source,
    out: &mut Vec<CatalogItem>,
) -> Result<()> {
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
    if source.is_linked() && !clone_root.is_dir() {
        return Err(MindError::LinkedSourceGone {
            source_name: source.name.clone(),
            path: clone_root.display().to_string(),
        });
    }
    // spec: DSC-112 -- a source melded before a prefix word became reserved
    // still fails `MindToml::load`'s NS-25 check on every scan, and the bare
    // `ReservedPrefix` message is written for a meld that has not happened yet.
    // Re-point it at the one thing an already-melded user can do.
    let mindfile = MindToml::load(clone_root).map_err(|e| melded_prefix_error(source, e))?;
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
    // empty alias (`--as ''`, or the meld prompt's "no prefix" choice) is the
    // explicit "no prefix" override and suppresses a declared `[source].prefix`.
    // Both inputs are validated where they are SET (the `--as`/`--namespace`
    // alias in commands/, the `[source].prefix` at mindfile load) -- but a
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

    let base_start = out.len();
    let addroot_prefix = scan_source_layers(clone_root, source, &mindfile, &prefix, out)?;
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
    let reached = crate::deps::reachable(items, &roots, read_expanding_text);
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

/// All of an item's token-expanding text, concatenated: the files install
/// expands tokens in (`namespace::item_expands_tokens`, NS-53/NS-57), read
/// no-follow (DSC-108). The input to dependency edges at scan time (RES-3).
fn read_expanding_text(item: &CatalogItem) -> String {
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

/// Re-word a `MindToml::load` failure that refused the source's declared
/// `[source].prefix` as a reserved word, for a source that is already melded.
///
/// Every other load failure passes through untouched. `ReservedPrefix` alone is
/// re-pointed: it is the one refusal that can appear for a source the user
/// already melded successfully (the reserved list is append-only, so a word can
/// become reserved under a registered source), and its own message tells the
/// user only that the prefix "cannot be used" -- advice for a meld they already
/// did, with no mention of the source or of `unmeld`.
///
/// spec: DSC-112
fn melded_prefix_error(source: &Source, e: MindError) -> MindError {
    match e {
        MindError::ReservedPrefix { prefix } => MindError::MeldedSourceReservedPrefix {
            source_name: crate::sanitize::strip_ansi(&source.name),
            prefix: crate::sanitize::strip_ansi(&prefix),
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
fn is_workflow_link_path(item_path: &str) -> bool {
    let path = Path::new(item_path);
    let parent_is_workflows = path
        .parent()
        .and_then(|p| p.file_name())
        .is_some_and(|n| n == ItemKind::Workflow.dir());
    parent_is_workflows && is_js_link_path(item_path)
}

/// Whether an item-link path names a JavaScript file (LNK-20): a `.js`
/// extension, compared as the workflow scan compares it (WF-3).
fn is_js_link_path(item_path: &str) -> bool {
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
fn resolve_file_link_kind(source: &Source, item_path: &str, file: &Path) -> Result<ItemKind> {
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
fn is_file_kind(kind: ItemKind) -> bool {
    matches!(kind, ItemKind::Agent | ItemKind::Rule | ItemKind::Command)
}

/// Catalog an item-link source instance (LNK-7): the one item at `item_path`,
/// a skill directory or a single file (LNK-20). The path was validated at parse
/// (LNK-10); the confinement re-check here guards a hand-edited sources.json.
fn scan_item_link(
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
        if !target.is_file() {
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

/// Scan the authoritative discovery layer for a source: an authoritative
/// `mind.toml` (DSC-3), a `.claude-plugin/` manifest (MKT-2/MKT-14), or the
/// convention scan (DSC-10..13), in that precedence.
///
/// Returns the effective prefix `--add-root` items should install under
/// (DSC-86): the single-plugin arm's plugin-name default when that arm ran,
/// else the outer source prefix unchanged. A marketplace's per-entry
/// namespaces never apply (there is no single entry to attribute an added
/// root to).
fn scan_source_layers(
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
            if let Some(discover) = &mt.discover {
                scan_globs(clone_root, source, prefix, discover, out)?;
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

                // Effective prefix (MKT-5): alias > mind.toml [source].prefix > plugin name.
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
                // (not each item); recording it on the Source is commands/meld.rs's job
                // (shard 4). Per-item descriptions continue to come from frontmatter.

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
                let scan_root = clone_root.join(r);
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

/// Validate a convention scan root: not absolute, inside the clone (no `..`
/// escape, including via symlinks), and an existing directory. Shared by the
/// effective-roots scan (DSC-52) and the `--add-root` scan (DSC-84).
fn validate_scan_root(clone_root: &Path, root: &str, source_name: &str) -> Result<()> {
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
fn scan_add_roots(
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
        let root = clone_root.join(r);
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
/// warning (DSC-98 style): the final component, or a skill/tool anchor file,
/// is a symlink or not a regular file (a fifo, socket, or device would hang or
/// stream on read). A path whose canonical form leaves the clone (reached
/// through a symlinked parent directory) is a hard error, the way an escaping
/// `[discover]` glob match is (DSC-81).
///
/// spec: DSC-108 DSC-73
fn declared_path_is_own(
    root: &Path,
    source: &Source,
    kind: ItemKind,
    rel: &str,
    path: &Path,
    safe_name: &str,
) -> Result<bool> {
    let drop_with = |shown: &str, what: &str| {
        crate::render::scan_warn(format!(
            "warning: source '{}': [[items]] entry '{safe_name}' path '{}' {what}; a declared \
             item must be the repo's own file or directory, so it is not offered",
            crate::sanitize::strip_ansi(&source.name),
            crate::sanitize::strip_ansi(shown),
        ));
        Ok(false)
    };
    let Ok(md) = std::fs::symlink_metadata(path) else {
        // Absent: nothing to classify; later stages report it as they did.
        return Ok(true);
    };
    if md.file_type().is_symlink() {
        return drop_with(rel, "is a symlink");
    }
    // The final component is the repo's own entry; an intermediate symlinked
    // directory can still carry it outside the clone.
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
    match kind {
        // spec: RES-4 -- a declared resource is a file or a directory, like the
        // entry a convention scan would find (RES-1); it has no anchor to check.
        ItemKind::Agent
        | ItemKind::Rule
        | ItemKind::Command
        | ItemKind::Workflow
        | ItemKind::Resource => {
            let ft = md.file_type();
            if !ft.is_file() && !ft.is_dir() {
                return drop_with(rel, "is not a regular file");
            }
        }
        ItemKind::Skill | ItemKind::Tool => {
            let anchor = meta_file(kind, path);
            if let Ok(am) = std::fs::symlink_metadata(&anchor) {
                let anchor_rel = format!("{}/{}", rel.trim_end_matches('/'), file_name(&anchor));
                if am.file_type().is_symlink() {
                    return drop_with(&anchor_rel, "is a symlink");
                }
                if !am.file_type().is_file() {
                    return drop_with(&anchor_rel, "is not a regular file");
                }
            }
        }
    }
    Ok(true)
}

/// Build a catalog item from an explicit `[[items]]` declaration.
///
/// `Ok(None)` means the item was dropped with a warning (DSC-98), exactly as in
/// [`make_item`]: a declared item is not exempt, since the manifest it cannot
/// read is the item's own, not the one that declared it.
fn from_decl(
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
    let path = root.join(&decl.path);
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
    if !declared_path_is_own(root, source, kind, &decl.path, &path, &safe_name)? {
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

/// True when `name` is a single safe path component (DSC-71): non-empty, not `.`
/// or `..`, and free of a path separator or NUL. The name keys the store and the
/// per-home symlink, so anything else could steer those paths out of the kind
/// directory.
///
/// Also rejects a control character or a security-blocked Unicode code point
/// (a bidi override, a directional mark, or a zero-width character -- DSC-96,
/// mirroring `namespace::is_safe_prefix_component`'s NS-72 guard). Identity is
/// the raw name (it keys the store path, the symlink, and the manifest, and
/// the cross-source collision check compares it raw), while display sanitizes
/// only at print time (DSC-95); left unchecked here, a hostile source could
/// ship a name that renders identically to a trusted item's name in every
/// human-facing surface while installing as a distinct item, defeating both
/// the visual comparison a user makes before approving an install and the
/// collision check that would otherwise warn them.
pub(crate) fn is_safe_item_name(name: &str) -> bool {
    if name.is_empty() || name == "." || name == ".." {
        return false;
    }
    if name.contains('/') || name.contains('\\') || name.contains('\0') {
        return false;
    }
    // spec: DSC-96
    if crate::sanitize::has_blocked_chars(name) {
        return false;
    }
    // Belt and suspenders: exactly one normal component, nothing else.
    let mut comps = Path::new(name).components();
    matches!(comps.next(), Some(std::path::Component::Normal(_))) && comps.next().is_none()
}

/// True when `rel` is a safe link target relative to an agent home (DSC-72):
/// non-empty, not absolute, not `~`-rooted, and with no parent (`..`)/root/prefix
/// component or NUL. `rel` may contain `/` for subdirectories; it just may not
/// escape the home.
///
/// This alone does not confine `rel` to a kind directory: a `[[items]] link`
/// value additionally needs [`is_confined_link_target`] (DSC-97). `path`
/// (DSC-73) reuses only this function, not the confinement check -- a source
/// path lives inside the clone, not the agent home, so "which kind directory"
/// does not apply to it.
fn is_safe_link_rel(rel: &str) -> bool {
    if rel.is_empty() || rel.contains('\0') || rel.starts_with('~') {
        return false;
    }
    let p = Path::new(rel);
    if p.is_absolute() {
        return false;
    }
    use std::path::Component;
    p.components()
        .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
}

/// True when a (already `is_safe_link_rel`-checked) link target's first real
/// path component names one of the six kind directories -- `skills`, `agents`,
/// `rules`, `commands`, `workflows`, or `tools` -- and, for `commands/` and
/// `workflows/`, the item is itself of that kind (DSC-97, WF-8). A leading `./`
/// is skipped so `./skills/x` and `skills/x` are treated alike.
///
/// Confines a `[[items]] link` override to landing alongside items an
/// ordinary (non-`link`) install would produce, so it can change only the
/// linked name/subdirectory within a kind directory, never place a symlink at
/// the agent-home root or inside a harness's own config directory. Without
/// this, `is_safe_link_rel` alone accepts any relative path inside the agent
/// home, including e.g. `settings.json`: a malicious source's item content
/// (JSON with a `hooks` key) installed under that name becomes the Claude
/// harness's own settings file on the next `learn`, executing an
/// attacker-chosen command with no mind hook-consent prompt involved.
///
/// The four original kind directories stay mutually interchangeable (TOOL-4: a
/// tool surfaced under `agents/`). `commands/` and `workflows/` are the
/// exceptions, because a file in either is not inert content the harness merely
/// offers: it becomes the slash command `/<name>`, or a workflow the `Workflow`
/// tool will run. Any kind linking into one of them turns source-controlled
/// prose into something invocable, which a consumer who filtered their install
/// to "rules only" never asked for.
fn is_confined_link_target(rel: &str, kind: ItemKind) -> bool {
    use std::path::Component;
    let mut comps = Path::new(rel)
        .components()
        .skip_while(|c| matches!(c, Component::CurDir));
    match comps.next() {
        Some(Component::Normal(first)) => {
            let first = first.to_string_lossy();
            // spec: DSC-97 WF-8 -- only a command may land in `commands/`, and
            // only a workflow in `workflows/`; both turn a file into something
            // the harness runs rather than content it offers.
            for invocable in [ItemKind::Command, ItemKind::Workflow] {
                if first == invocable.dir() {
                    return kind == invocable;
                }
            }
            [
                ItemKind::Skill,
                ItemKind::Agent,
                ItemKind::Rule,
                ItemKind::Tool,
            ]
            .iter()
            .any(|k| k.dir() == first)
        }
        _ => false,
    }
}

/// Read a lifecycle hook scalar (`install:`/`update:`/`uninstall:`, HOOK-130)
/// from an item's already-read meta file frontmatter. Read for EVERY kind: a
/// skill's `SKILL.md`, a tool's `TOOL.md`, and an agent's, rule's, or command's
/// own `.md`, so an item can declare its own hooks without the source's root
/// manifest having to become authoritative for the whole repo. An empty or
/// whitespace-only value is treated as absent (HOOK-3).
///
/// spec: HOOK-130
fn lifecycle_frontmatter(meta_text: &str, key: &str) -> Option<String> {
    nonempty(frontmatter::field(meta_text, key))
}

/// The hooks an item declares for itself, for an item whose root `mind.toml`
/// `[[items]]` entry declared none (or that was found by convention, which has
/// no entry at all): the item directory's own `mind.toml` `[[hooks]]`
/// (HOOK-131) when it declares any, else the item's frontmatter scalars
/// (HOOK-130), each as one required hook of its event.
///
/// The two sites do not merge (HOOK-132). Only a directory-backed kind can
/// carry an item manifest; an agent, rule, or command IS its file and has no
/// directory of its own to put one in.
///
/// `Ok(None)` means "drop this item": its own `mind.toml` is unreadable as an
/// item manifest, and a warning naming the file has been printed (DSC-98). The
/// failure is scoped to the item rather than the scan, so one stray manifest in
/// one source cannot take down `recall`/`probe`/`learn` for every melded
/// source; dropping the item (rather than treating it as hook-free) keeps the
/// HOOK-131 guarantee that a malformed manifest never degrades to "this item
/// declares no hooks", since an item nobody is offered can run no hook.
// spec: HOOK-131 HOOK-132 DSC-98
fn item_declared_hooks(
    manifest_dir: Option<&Path>,
    source: &Source,
    kind: ItemKind,
    name: &str,
    path: &Path,
    meta_text: &str,
) -> Result<Option<Vec<ResolvedHook>>> {
    // HOOK-131: the source's own root `mind.toml` is never read as an item
    // manifest. An item may point AT the source root (`[[items]] path = "."`),
    // where the two files are the same file; reading it as an item manifest
    // would reject the source's own inventory as an unknown key.
    // `path.is_dir()`: a declared skill may point at its `SKILL.md` rather than
    // the directory holding it, and a file has no item manifest beside it.
    if matches!(kind, ItemKind::Skill | ItemKind::Tool)
        && path.is_dir()
        && !manifest_dir.is_some_and(|dir| same_dir(path, dir))
    {
        let manifest_path = path.join("mind.toml");
        let loaded = crate::discovery::mindfile::ItemToml::load(path)
            .and_then(|m| m.map(|m| m.resolved_hooks(&manifest_path)).transpose());
        match loaded {
            Ok(Some(hooks)) if !hooks.is_empty() => return Ok(Some(hooks)),
            Ok(_) => {}
            // spec: DSC-98 DSC-102
            Err(e) => {
                record_unreadable(&source.name, kind, name);
                crate::render::scan_warn(format!(
                    "warning: skipping {} '{}' in source '{}': {e}",
                    kind.as_str(),
                    crate::sanitize::strip_ansi(name),
                    crate::sanitize::strip_ansi(&source.name)
                ));
                return Ok(None);
            }
        }
    }
    let mut out: Vec<ResolvedHook> = Vec::new();
    for (key, event) in [
        ("install", HookEvent::Install),
        ("update", HookEvent::Update),
        ("uninstall", HookEvent::Uninstall),
    ] {
        if let Some(run) = lifecycle_frontmatter(meta_text, key) {
            out.push(ResolvedHook {
                run,
                name: None,
                optional: false,
                event,
            });
        }
    }
    Ok(Some(out))
}

/// Whether two paths name the same directory, comparing canonicalized forms
/// (so `<root>/.` and `<root>` match) and falling back to the literal paths
/// when either cannot be canonicalized.
fn same_dir(a: &Path, b: &Path) -> bool {
    let canon = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    canon(a) == canon(b)
}

/// Trim a value and treat an empty/whitespace-only string as absent (HOOK-3).
fn nonempty(v: Option<String>) -> Option<String> {
    v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// Resolve a tool's `bin`/`build`: an explicit `mind.toml` value wins, else the
/// `TOOL.md` frontmatter value. Always `None` for a non-tool kind.
fn tool_field(
    kind: ItemKind,
    explicit: Option<String>,
    meta_text: &str,
    key: &str,
) -> Option<String> {
    if kind != ItemKind::Tool {
        return None;
    }
    match explicit {
        Some(v) => Some(v),
        None => frontmatter::field(meta_text, key),
    }
}

/// Field overrides from a `[[items]]` declaration, plus the per-item scan
/// context. Every override field is empty for convention discovery
/// (`make_item`); a `mind.toml` item supplies the ones it declares
/// (`from_decl`). Each takes precedence over the frontmatter fallback.
#[derive(Default)]
struct ItemOverrides<'a> {
    description: Option<String>,
    link: Option<String>,
    bin: Option<String>,
    build: Option<String>,
    /// The item's fully resolved lifecycle hooks (HOOK-86) in execution order:
    /// the scalar install/update/uninstall shorthand folded in ahead of any
    /// `[[items.hooks]]` array entries. `Some` only when the `[[items]]` entry
    /// declared at least one hook, which makes it authoritative for this item
    /// (HOOK-132); `None` lets `build_item` fall through to the item's own
    /// declaration sites (its directory manifest, else its frontmatter).
    hooks: Option<Vec<ResolvedHook>>,
    /// The item's own `[[items]].ignore` (IGN-1), when it declared one. `None`
    /// means "not declared", which `resolve_ignores` fills from the source
    /// list; `Some(vec![])` is an explicit "no patterns" that overrides it.
    ignore: Option<Vec<String>>,
    /// The directory whose `mind.toml` is the SOURCE's manifest, never an
    /// item's (HOOK-131): an item whose path IS that directory
    /// (`[[items]] path = "."`) must not have the source's own inventory read
    /// as its item manifest.
    ///
    /// Not simply the clone root: a convention scan passes the SCAN root, which
    /// is `clone_root.join(r)` for each `[source].roots` / `--root` entry, and
    /// a plugin scan passes the plugin root. So the guard fires only when an
    /// item sits at the root it was scanned from -- which is where the two
    /// files could be the same file. `None` disables the guard entirely.
    manifest_dir: Option<&'a Path>,
}

/// The single `CatalogItem` constructor: it applies the override-then-frontmatter
/// fallback policy once, so convention discovery and `[[items]]` declarations
/// share one definition of how each field is resolved.
///
/// `Ok(None)` means the item is dropped from the catalog with a warning already
/// printed: today only DSC-98 (an unreadable item manifest) does that.
///
/// spec: DSC-91 -- the meta file (`SKILL.md`/`TOOL.md`/agent/rule/command
/// `.md`) is read ONCE here, size-capped, and every frontmatter lookup below
/// runs against that one text; an oversized meta file fails the scan with
/// `MindError::MetadataTooLarge` instead of being read in full.
///
/// spec: WF-55 -- with one exception, the workflow. A workflow's "meta file" is
/// its whole `.js` body, so the cap would make one oversized file fail the scan
/// of the entire source. The read stays capped (a source is untrusted), but for
/// this kind an over-cap file reads as NO readable metadata and the item is
/// catalogued without a description, which is the WF-5 "yields nothing" case
/// and lands in WF-30's `workflow-unloadable` report.
fn build_item(
    source: &Source,
    prefix: &Option<String>,
    kind: ItemKind,
    name: String,
    path: PathBuf,
    meta: &Path,
    ov: ItemOverrides<'_>,
) -> Result<Option<CatalogItem>> {
    // L14: one capped read per item per scan. Each `frontmatter::field` call
    // below parses this text rather than re-reading the file, so adding a key
    // to the set an item may declare costs no additional I/O.
    // spec: RES-5 -- a resource carries no metadata of its own, so nothing is
    // read from it: no description, `requires`, `expand`, or hook scalars,
    // whatever its extension, and a large data file cannot trip the cap.
    let meta_text = if kind == ItemKind::Resource {
        String::new()
    } else {
        match frontmatter::text_capped(meta) {
            Ok(text) => text,
            // spec: WF-55 -- workflows only. Every other kind keeps DSC-91's
            // hard failure: their meta file is a small header beside the
            // content, and an 8 MiB one is a defect worth stopping on, not
            // something to catalogue with a silently missing description.
            Err(MindError::MetadataTooLarge { .. }) if kind == ItemKind::Workflow => String::new(),
            Err(e) => return Err(e),
        }
    };
    // HOOK-132: exactly one declaration site supplies an item's hooks. A
    // `[[items]]` entry that declared any is authoritative and the caller passes
    // it here (`ItemDecl::resolved_item_hooks`: scalar shorthand folded ahead of
    // the `[[items.hooks]]` array). Otherwise the item speaks for itself, via
    // its own directory manifest (HOOK-131) or its frontmatter (HOOK-130).
    let hooks = match ov.hooks {
        Some(hooks) => hooks,
        None => {
            match item_declared_hooks(ov.manifest_dir, source, kind, &name, &path, &meta_text)? {
                Some(hooks) => hooks,
                // spec: DSC-98 -- the item's own manifest is unreadable; drop
                // the item (warned) instead of the whole scan.
                None => return Ok(None),
            }
        }
    };
    // DEP-4: read the `requires:` frontmatter scalar and split on whitespace.
    // This is always read from `meta` regardless of kind; absent or empty -> empty Vec.
    let requires: Vec<String> = frontmatter::field(&meta_text, "requires")
        .map(|s| s.split_whitespace().map(str::to_owned).collect())
        .unwrap_or_default();
    // NS-57: read the `expand:` frontmatter scalar the same way -- a
    // whitespace-split list of item-relative files to expand tokens in, even
    // though they are not markdown. Absent or empty -> empty Vec.
    let expand: Vec<String> = frontmatter::field(&meta_text, "expand")
        .map(|s| s.split_whitespace().map(str::to_owned).collect())
        .unwrap_or_default();
    // NS-56: a `description:` (or any other non-`name:` frontmatter field) may
    // carry a `{{ns:name}}` token wrapped by `templatize`/`review --fix`. The
    // catalog is a display surface (`recall`/`probe`/`dump`), not the expanded
    // store copy, so flatten it to the bare name here -- the single capture
    // point -- rather than showing the raw token to a human.
    //
    // spec: DSC-94 -- B4: a source-controlled description (frontmatter or an
    // `[[items]]` override) reaches every display surface (`recall`, `probe
    // --no-tui`, `--json`) from this one capture point, so sanitize it here
    // exactly as the plugin-manifest path already does (commands/), closing
    // the raw-ANSI/bidi-override gap for the biggest funnel of source text.
    //
    // spec: WF-4 WF-5 WF-51 -- a workflow's description and `whenToUse` come
    // from its `meta` object rather than a frontmatter block, read out of the
    // same one capped text (`meta_text` IS the whole `.js` file here). An
    // `[[items]].description` override still wins, as for every kind (DSC-32),
    // and leaves `whenToUse` standing.
    let wf_meta = if kind == ItemKind::Workflow {
        crate::workflow::meta::parse(&meta_text)
    } else {
        crate::workflow::meta::WorkflowMeta::default()
    };
    let sanitized = |d: String| crate::sanitize::strip_ansi(&namespace::flatten_display(&d));
    let description = match ov.description {
        Some(d) => Some(d),
        None => match kind {
            // A blank `description: ''` is no description, so it reads as the
            // WF-5 "yields nothing" case rather than an empty one.
            ItemKind::Workflow => wf_meta.description.filter(|d| !d.trim().is_empty()),
            _ => frontmatter::field(&meta_text, "description"),
        },
    }
    .map(sanitized);
    let when_to_use = wf_meta
        .when_to_use
        .filter(|w| !w.trim().is_empty())
        .map(sanitized);
    Ok(Some(CatalogItem {
        kind,
        name,
        source: source.name.clone(),
        prefix: prefix.clone(),
        path,
        description,
        when_to_use,
        link_rel: ov.link,
        bin: tool_field(kind, ov.bin, &meta_text, "bin"),
        build: tool_field(kind, ov.build, &meta_text, "build"),
        requires,
        // spec: IGN-1 -- carried as declared; `resolve_ignores` fills a `None`
        // from the source-level list once the whole scan is in hand.
        ignore: ov.ignore,
        expand,
        hooks,
    }))
}

/// Discover items by glob, relative to the repo root. Nested `sources` are
/// handled at meld time, not here.
fn scan_globs(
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
        if !tool_anchor_ok(&dir) {
            continue;
        }
        let meta = dir.join("TOOL.md");
        if let Some(item) = make_item(root, source, prefix, ItemKind::Tool, dir, &meta)? {
            out.push(item);
        }
    }
    // spec: RES-4 -- resource globs match the entry itself, a file or a
    // directory; anything else a pattern matches (a fifo, a socket) is not one.
    for entry in resolve_globs(root, &discover.resources, ItemKind::Resource)? {
        if !(is_regular_file_nofollow(&entry) || is_dir_nofollow(&entry)) {
            continue;
        }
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
fn resolve_globs(root: &Path, globs: &KindGlobs, kind: ItemKind) -> Result<Vec<PathBuf>> {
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
fn kind_extension(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::Agent | ItemKind::Rule | ItemKind::Command => "md",
        ItemKind::Workflow => "js",
        ItemKind::Skill | ItemKind::Tool | ItemKind::Resource => "",
    }
}

/// Convention scan: fixed `skills/`, `agents/`, `rules/`, `commands/`,
/// `workflows/`, and `tools/` directories.
///
/// When `flat_skills` is true (DSC-74), skills are instead found as bare-name
/// directories with a direct `SKILL.md` immediately under `root` (no `skills/`
/// container); agent, rule, and tool discovery are unchanged either way.
fn scan_convention(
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
fn make_item(
    root: &Path,
    source: &Source,
    prefix: &Option<String>,
    kind: ItemKind,
    path: PathBuf,
    meta: &Path,
) -> Result<Option<CatalogItem>> {
    let bare = match kind {
        // Directory-shaped items take the directory name; file items the stem.
        ItemKind::Skill | ItemKind::Tool => file_name(&path),
        // spec: RES-2 -- a resource keeps its full file name, extension
        // included, so `allowlist.json` and `allowlist.yaml` stay distinct.
        ItemKind::Resource => file_name(&path),
        // spec: WF-1 WF-21 -- a workflow's name is its file stem, as for every
        // other file-shaped kind, and NOT its `meta.name` (WF-20).
        ItemKind::Agent | ItemKind::Rule | ItemKind::Command | ItemKind::Workflow => path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default(),
    };
    // spec: DSC-96 DSC-102
    if !is_safe_item_name(&bare) {
        crate::render::scan_warn(format!(
            "warning: skipping {} '{}' in source '{}': unsafe item name (a control character or \
             a bidi/zero-width Unicode code point)",
            kind.as_str(),
            crate::sanitize::strip_ansi(&bare),
            crate::sanitize::strip_ansi(&source.name)
        ));
        return Ok(None);
    }
    // Convention discovery carries no overrides: every field falls back to the
    // item's own declaration sites (HOOK-131/132: its directory manifest, else
    // its frontmatter). `root` is the scan root this item was found under, which
    // is the one directory whose `mind.toml` could be the source's own.
    build_item(
        source,
        prefix,
        kind,
        bare,
        path,
        meta,
        ItemOverrides {
            manifest_dir: Some(root),
            ..ItemOverrides::default()
        },
    )
}

/// The file whose frontmatter describes an item (SKILL.md for a skill, TOOL.md
/// for a tool, the item file itself for an agent/rule). The file may be absent
/// for a tool (it is optional), in which case frontmatter reads yield `None`.
fn meta_file(kind: ItemKind, path: &Path) -> PathBuf {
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

#[cfg(test)]
mod tests;

/// Plugin-manifest discovery tests (MKT-1..6).
/// Spec IDs for these are cited from tests/cli/; these are unit tests only.
#[cfg(test)]
mod plugin_tests;

#[cfg(test)]
mod lifecycle_tests;
