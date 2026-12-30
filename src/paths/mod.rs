//! The on-disk layout for `mind`.
//!
//! ```text
//! ~/.mind/
//!   sources.json                 registry of melded sources (see source/)
//!   manifest.json                installed-item manifest (see manifest.rs)
//!   sources/<host>/<owner>/<repo> bare-ish clones of each melded repo
//!   store/<kind>/<name>/          the installed copy of each item
//!
//! <agent home>/                     (one or more; default ~/.claude)
//!   skills/<name>  -> symlink into store/skill/<name>
//!   agents/<name>.md -> symlink into store/agent/<name>
//!   rules/<name>.md  -> symlink into store/rule/<name>
//! ```
//!
//! Items are linked into every configured agent home (see [`Paths::agent_homes`]).
//! Roots are overridable via environment variables so the test harness can point
//! them at temp dirs: `MIND_HOME`, `CLAUDE_HOME`, `MIND_AGENT_HOMES`.
//!
//! The default lobe (the home written into a fresh config, and the fallback when
//! no lobes are configured) is `MIND_DEFAULT_LOBE` if set, else `CLAUDE_HOME` if
//! set, else `~/.claude`. `MIND_DEFAULT_LOBE` therefore takes precedence over
//! `CLAUDE_HOME` (CLI-170); both `Paths::resolve` and `default_lobe` honor that
//! order. With neither set, `CLAUDE_CONFIG_DIR` can take the place of
//! `~/.claude` (CLI-307).
//!
//! `--local` on `learn`/`meld` narrows the install fan-out to a single project
//! lobe for one invocation (HARN-20); see [`Paths::scope_to_local_lobe`] and
//! [`Paths::detect_local_lobe`].
//!
//! A lobe is the parent of `skills/` / `agents/` / `rules/`; the default is
//! `~/.claude`, but a lobe may be any harness home (Gemini, Codex, Windsurf, Antigravity)
//! because the skill/agent layouts double as the cross-tool conventions
//! (spec/harness-lobes.md). A lobe may carry a `kinds` filter (HARN-1): only
//! items of a listed kind link into it. The [`PRESETS`] table maps a harness name
//! to its lobe path and kinds (HARN-4), and [`detect_homes`] reports which preset
//! dirs exist under the detection base (HARN-5), consulting `MIND_DETECT_HOME`
//! (else the home dir) so detection stays hermetic without mutating process HOME.

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use crate::config::Config;
use crate::error::{MindError, Result};
use crate::kind::ItemKind;
use crate::settings::Env;

thread_local! {
    /// The active `--local` install scope (HARN-20): when set, [`Paths::agent_homes`]
    /// returns exactly this lobe instead of the global fan-out set. Thread-local
    /// (not a process global) so it needs no locking and cannot leak across the
    /// TUI's worker threads; the guard that owns it clears it on drop.
    static LOCAL_LOBE: RefCell<Option<Lobe>> = const { RefCell::new(None) };
}

thread_local! {
    /// The `--lobe` of a meld or item-link learn in progress (LOBE-7), for
    /// the source it names, before that source's registry entry records it.
    static PENDING_LOBE: RefCell<Option<(String, String)>> = const { RefCell::new(None) };
}

mod agent_homes;
mod homes;
mod layout;
mod trees;

pub use agent_homes::PolicyLobes;
pub use layout::ScratchTree;
pub(crate) use trees::{remove_tree, rename_tree};

/// RAII scope for a pending `--lobe`; the previous value is restored on drop.
pub struct PendingLobeScope {
    prev: Option<(String, String)>,
}

impl PendingLobeScope {
    pub fn set(source: &str, lobe: &str) -> PendingLobeScope {
        let prev = PENDING_LOBE.with(|c| c.replace(Some((source.to_string(), lobe.to_string()))));
        PendingLobeScope { prev }
    }
}

impl Drop for PendingLobeScope {
    fn drop(&mut self) {
        let prev = self.prev.take();
        PENDING_LOBE.with(|c| *c.borrow_mut() = prev);
    }
}

/// The pending `--lobe` (see [`PendingLobeScope`]) when it names `source`.
fn pending_lobe(source: &str) -> Option<String> {
    PENDING_LOBE.with(|c| {
        c.borrow()
            .as_ref()
            .filter(|(s, _)| s == source)
            .map(|(_, l)| l.clone())
    })
}

/// Where a source's lobe was named, for messages (LOBE-2).
pub fn lobe_origin(source: &str, consumer: bool) -> String {
    if consumer {
        "--lobe".to_string()
    } else {
        format!(
            "the `lobe` in {}'s mind.toml",
            crate::sanitize::strip_ansi(source)
        )
    }
}

/// The mind home a source being melded goes into, unless its own
/// `[source] mind-home` says otherwise (HOME-4, HOME-5).
#[derive(Debug, Clone, Default)]
pub struct MeldHome {
    /// `None` is the default home.
    pub home: Option<PathBuf>,
    /// `meld --home` named it, so it outranks the source's `mind-home`.
    pub explicit: bool,
}

thread_local! {
    /// The home new sources are melded into on this thread: `meld --home` for
    /// the named source, then the curator's home for the sources it curates.
    static MELD_HOME: RefCell<MeldHome> = RefCell::new(MeldHome::default());
}

/// The home a source melded now goes into, absent its own `mind-home`.
pub fn meld_home() -> MeldHome {
    MELD_HOME.with(|c| c.borrow().clone())
}

/// RAII scope for [`meld_home`]; the previous value is restored on drop.
pub struct MeldHomeScope {
    prev: MeldHome,
}

impl MeldHomeScope {
    pub fn set(next: MeldHome) -> MeldHomeScope {
        let prev = MELD_HOME.with(|c| c.replace(next));
        MeldHomeScope { prev }
    }
}

impl Drop for MeldHomeScope {
    fn drop(&mut self) {
        let prev = std::mem::take(&mut self.prev);
        MELD_HOME.with(|c| *c.borrow_mut() = prev);
    }
}

/// The mind home a manifest `store` entry lives in: an absolute entry is
/// `<home>/store/<kind>/<name>` (HOME-7), a relative one is in the default
/// home (`None`).
pub fn home_of_store(store: &str) -> Option<PathBuf> {
    let p = Path::new(store);
    if !p.is_absolute() {
        return None;
    }
    p.ancestors().nth(3).map(Path::to_path_buf)
}

/// A home path in canonical comparable form: absolute, without `.`/`..` or a
/// trailing separator. Lexical only, so a home that does not exist yet still
/// compares equal to its later self.
pub(crate) fn normalize_home(path: &Path) -> PathBuf {
    let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut out = PathBuf::new();
    for c in abs.components() {
        match c {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

fn local_lobe_override() -> Option<Lobe> {
    LOCAL_LOBE.with(|c| c.borrow().clone())
}

/// RAII guard for a `--local` install scope (HARN-20). While it is alive,
/// [`Paths::agent_homes`] returns exactly the scoped lobe; dropping it restores
/// the normal (global fan-out) resolution. Created by
/// [`Paths::scope_to_local_lobe`].
#[must_use = "dropping the guard immediately ends the --local scope"]
pub struct LocalLobeGuard(());

impl Drop for LocalLobeGuard {
    fn drop(&mut self) {
        LOCAL_LOBE.with(|c| *c.borrow_mut() = None);
    }
}

/// A resolved agent home: an absolute path plus the kinds it admits (HARN-1).
/// `kinds == None` is "no filter": it admits every kind, the historical behavior
/// (so a tool with an explicit `link`, TOOL-4, still surfaces). `Some(list)`
/// admits only the listed kinds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lobe {
    pub path: PathBuf,
    pub kinds: Option<Vec<ItemKind>>,
}

impl Lobe {
    /// A lobe with no kinds filter (admits all kinds).
    pub fn all_kinds(path: PathBuf) -> Self {
        Lobe { path, kinds: None }
    }

    /// Whether this lobe accepts an item of `kind` (HARN-1). With no filter every
    /// kind is admitted (preserving the pre-feature behavior, including a tool
    /// with an explicit link); with a filter, only the listed kinds.
    pub fn admits(&self, kind: ItemKind) -> bool {
        match &self.kinds {
            None => true,
            Some(kinds) => kinds.contains(&kind),
        }
    }

    /// Whether this lobe's parent directory exists (STO-56). Returns `true` when
    /// the lobe has no parent (e.g. a root path) so it is treated as always
    /// reachable. A global home like `~/.claude` always has a parent (`~`) that
    /// exists; a project lobe like `<project>/.windsurf` requires `<project>` to
    /// be present.
    ///
    /// This gate must NOT be applied inside `agent_homes()` -- uninstall
    /// confinement and `~/.claude` auto-create-on-link both depend on the full
    /// list. Apply it only at the reachability-sensitive write sites (the install
    /// fan-out's `planned_links` and `relink`). It is intentionally NOT checked at
    /// `link_into_new_lobes`: that path backfills links into a newly added lobe
    /// (e.g. a preset base such as `base/.gemini/config`) whose parent may not
    /// exist yet, so gating there would suppress the very links it exists to
    /// create (STO-56).
    // spec: STO-56
    pub(crate) fn reachable(&self) -> bool {
        self.path.parent().is_none_or(|p| p.exists())
    }
}

/// Whether a lobe is global (linked under a harness home directory) or
/// project-scoped (linked under a per-project subdirectory).
///
/// Global lobes are auto-addable by `config lobes detect` when their marker is
/// found. Project-scoped lobes require an explicit project directory, so they
/// carry no markers and detection never offers them (HARN-5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// The lobe lives under a user-wide home directory (e.g. `~/.gemini/config`).
    Global,
    /// The lobe lives under a per-project directory (e.g. `<project>/.windsurf`).
    Project,
}

/// A known harness preset (HARN-4): the lobe path (relative to the detection
/// base / home) and the kinds it admits. `markers` are the on-disk signals
/// [`detect_homes`] checks to decide the harness is installed.
#[derive(Debug)]
pub struct Preset {
    /// The preset name used on the CLI (`--preset <name>`).
    pub name: &'static str,
    /// The lobe subdirectory, relative to the base directory (e.g. `.gemini/config`
    /// for Gemini). For a `Global` preset, the base is `~`; for a `Project` preset,
    /// the base is the project directory supplied by the caller.
    pub rel_path: &'static str,
    /// The kinds this preset's lobe admits.
    pub kinds: &'static [ItemKind],
    /// The directories whose presence signals this harness is installed,
    /// relative to the detection base (e.g. `.gemini` for Gemini, `.codex` for
    /// Codex); any one present is enough. Empty for a preset detection never
    /// offers: every project preset (`devin`, the legacy `windsurf`, HARN-24).
    pub markers: &'static [&'static str],
    /// Whether this preset is global (linked under a shared harness home) or
    /// project-scoped (linked under a per-project directory).
    pub scope: Scope,
}

/// The harness presets (HARN-4). Detection signals (HARN-5):
/// - `gemini`: `~/.gemini` exists (Gemini CLI / Antigravity shared home; lobe is `~/.gemini/config`).
/// - `codex`: `~/.codex` exists (Codex CLI's home; it reads `~/.agents`).
/// - `universal`: `~/.agents` exists (the vendor-neutral alias dir itself).
/// - `devin-cli`: any of `~/.config/devin`, `~/.devin`, `~/.codeium/windsurf`
///   exists (Devin Desktop, formerly Windsurf, and the Devin CLI). The lobe is
///   `~/.config/devin`, whose `skills/` both read for every workspace (HARN-25).
/// - `devin`: never detected. It is the opt-in project lobe
///   (`<project>/.devin`), for skills only one project should see (HARN-24).
/// - `windsurf`: never detected. It is the legacy name for the project lobe
///   (`<project>/.windsurf`), which Devin still reads as a fallback (HARN-24).
pub const PRESETS: &[Preset] = &[
    Preset {
        name: "gemini",
        rel_path: ".gemini/config",
        kinds: &[ItemKind::Skill],
        markers: &[".gemini"],
        scope: Scope::Global,
    },
    Preset {
        name: "codex",
        rel_path: ".agents",
        kinds: &[ItemKind::Skill],
        markers: &[".codex"],
        scope: Scope::Global,
    },
    Preset {
        name: "universal",
        rel_path: ".agents",
        kinds: &[ItemKind::Skill],
        markers: &[".agents"],
        scope: Scope::Global,
    },
    // spec: HARN-24 -- opt-in only: the global `devin-cli` lobe already
    // reaches every Devin workspace, so detection never offers a project one.
    Preset {
        name: "devin",
        rel_path: ".devin",
        kinds: &[ItemKind::Skill],
        markers: &[],
        scope: Scope::Project,
    },
    // spec: HARN-25
    Preset {
        name: "devin-cli",
        rel_path: ".config/devin",
        kinds: &[ItemKind::Skill],
        // The shared global config home, Devin Desktop's extensions dir, and
        // the Windsurf-era config home of a machine upgraded from Windsurf.
        markers: &[".config/devin", ".devin", ".codeium/windsurf"],
        scope: Scope::Global,
    },
    // spec: HARN-24 -- legacy: Devin still reads `<project>/.windsurf/skills`,
    // so the preset keeps working, but detection offers `devin` instead.
    Preset {
        name: "windsurf",
        rel_path: ".windsurf",
        kinds: &[ItemKind::Skill],
        markers: &[],
        scope: Scope::Project,
    },
];

/// The preset names, comma-separated, for messages listing them (HARN-4).
pub fn preset_names() -> String {
    PRESETS
        .iter()
        .map(|p| p.name)
        .collect::<Vec<_>>()
        .join(", ")
}

/// Look up a preset by name, erroring with [`MindError::UnknownPreset`] on a bad
/// name (HARN-4).
pub fn lookup_preset(name: &str) -> Result<&'static Preset> {
    PRESETS
        .iter()
        .find(|p| p.name == name)
        .ok_or_else(|| MindError::UnknownPreset {
            name: name.to_string(),
        })
}

/// Resolved filesystem roots for a `mind` invocation.
#[derive(Debug, Clone)]
pub struct Paths {
    /// `~/.mind` (or `$MIND_HOME`).
    pub mind_home: PathBuf,
    /// The default lobe: `~/.claude`, or what a variable names in its place
    /// ([`Paths::resolve`]).
    pub claude_home: PathBuf,
    /// What the registry knows about each source's placement, shared by every
    /// clone of these paths; see [`SourceIndex`].
    index: std::sync::Arc<std::sync::Mutex<SourceIndex>>,
}

/// Per-source placement facts, keyed by source identity, recorded by
/// `Registry::load`, `meld`, and the catalog scan, and read wherever only a
/// source *name* is held (a catalog item, a manifest entry).
#[derive(Debug, Default)]
struct SourceIndex {
    /// The extra mind home each source lives in (HOME-6). A source absent
    /// from the map lives in the default home. From the file a source was read
    /// from, or from `meld --home` / `[source] mind-home`.
    homes: std::collections::BTreeMap<String, PathBuf>,
    /// The `[source] lobe` each source declares (LOBE-1), as written in its
    /// `mind.toml` (`None`: it declares none). Filled by every catalog scan
    /// from the commit the clone is on, else read once from the clone in
    /// `clones`; resolved against the source's home by [`Paths::source_lobe`].
    lobes: std::collections::BTreeMap<String, Option<String>>,
    /// Each registered source's clone directory, for reading its `lobe` when
    /// no scan in this run has recorded it.
    clones: std::collections::BTreeMap<String, PathBuf>,
    /// The consumer's lobe for each source (LOBE-7), from `meld --lobe`, as
    /// recorded in the registry.
    consumer_lobes: std::collections::BTreeMap<String, String>,
}

impl Paths {
    /// Paths rooted at `mind_home` and `claude_home`, with an empty index.
    pub fn new(mind_home: PathBuf, claude_home: PathBuf) -> Self {
        Paths {
            mind_home,
            claude_home,
            index: Default::default(),
        }
    }

    fn index(&self) -> std::sync::MutexGuard<'_, SourceIndex> {
        self.index.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The extra home `source` lives in, or `None` for the default home.
    pub fn source_home(&self, source: &str) -> Option<PathBuf> {
        self.index().homes.get(source).cloned()
    }

    /// Record that `source` lives in `home` (`None`: the default home).
    pub fn set_source_home(&self, source: &str, home: Option<&Path>) {
        let mut index = self.index();
        match home {
            Some(h) => {
                index.homes.insert(source.to_string(), h.to_path_buf());
            }
            None => {
                index.homes.remove(source);
            }
        }
    }

    /// Record the `lobe` `source`'s `mind.toml` declares (`None`: none).
    // spec: LOBE-1
    pub fn set_source_lobe(&self, source: &str, lobe: Option<&str>) {
        let lobe = lobe
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_string);
        self.index().lobes.insert(source.to_string(), lobe);
    }

    /// Record where `source`'s clone is (`Registry::load`).
    pub fn set_source_clone(&self, source: &str, dir: &Path) {
        self.index()
            .clones
            .insert(source.to_string(), dir.to_path_buf());
    }

    fn source_lobe_decl(&self, source: &str) -> Option<String> {
        let clone = {
            let index = self.index();
            if let Some(known) = index.lobes.get(source) {
                return known.clone();
            }
            index.clones.get(source).cloned()?
        };
        // A `mind.toml` that will not load is reported by the verbs that scan
        // it; here it declares no lobe.
        let lobe = crate::discovery::mindfile::MindToml::load(&clone)
            .ok()
            .flatten()
            .and_then(|m| m.source.lobe);
        self.set_source_lobe(source, lobe.as_deref());
        lobe
    }

    /// Record the consumer's lobe for `source` (`None`: none).
    // spec: LOBE-7
    pub fn set_consumer_lobe(&self, source: &str, lobe: Option<&str>) {
        let mut index = self.index();
        match lobe.map(str::trim).filter(|l| !l.is_empty()) {
            Some(l) => {
                index
                    .consumer_lobes
                    .insert(source.to_string(), l.to_string());
            }
            None => {
                index.consumer_lobes.remove(source);
            }
        }
    }

    /// Forget every recorded consumer lobe (`Registry::load`, before it records
    /// the registry's own), so the map never outlives the registry entry.
    pub fn clear_consumer_lobes(&self) {
        self.index().consumer_lobes.clear();
    }

    /// The consumer's lobe for `source`: a pending `--lobe` for it, else the
    /// recorded one.
    pub(crate) fn consumer_lobe_decl(&self, source: &str) -> Option<String> {
        pending_lobe(source).or_else(|| self.index().consumer_lobes.get(source).cloned())
    }

    /// Resolve roots from the environment, falling back to the home directory.
    pub fn resolve() -> Result<Self> {
        let mind_home = match Env.mind_home() {
            Some(p) => absolute_root(p)?,
            None => home()?.join(".mind"),
        };
        // spec: CLI-170 - MIND_DEFAULT_LOBE takes precedence over CLAUDE_HOME.
        let claude_home = match Env.default_lobe() {
            Some(p) => absolute_root(PathBuf::from(p))?,
            None => home()?.join(".claude"),
        };
        let mut paths = Self::new(mind_home, claude_home);
        if let Some(dir) = Self::claude_config_dir()?
            && paths.config_admits_default(&dir)
        {
            paths.claude_home = dir;
        }
        Ok(paths)
    }

    /// The directory `$CLAUDE_CONFIG_DIR` has Claude Code read, as an absolute
    /// path. `None` when it is unset, or outranked (CLI-170).
    // spec: CLI-307
    pub fn claude_config_dir() -> Result<Option<PathBuf>> {
        Env.claude_config_dir().map(absolute_root).transpose()
    }

    /// Whether `dir` can be the default lobe in place of the present one: the
    /// config names no lobe, or names `dir` and not the present one. A setup
    /// whose config names the present one keeps it, with or without the
    /// variable. A config that does not parse is reported when it is used.
    // spec: CLI-307
    fn config_admits_default(&self, dir: &Path) -> bool {
        let Ok(config) = self.settings().config() else {
            return false;
        };
        let names = |lobe: &Path| {
            config
                .lobes
                .iter()
                .any(|e| absolute_home(e.path()).is_ok_and(|p| p == lobe))
        };
        config.lobes.is_empty() || (names(dir) && !names(&self.claude_home))
    }
}

/// A root given by a variable, with `~` expanded, as an absolute path: links
/// into the store name it, and they are read from other directories.
// spec: STO-98
fn absolute_root(path: PathBuf) -> Result<PathBuf> {
    let path = match path.to_str() {
        Some(s) => expand_home(s),
        None => path,
    };
    let path = std::path::absolute(&path).map_err(|e| MindError::io(&path, e))?;
    Ok(resolve_parents(&path))
}

/// `path` with its `..` components resolved. One that follows a symlink leads
/// to the parent of the directory the link names; other symlinks stay as they
/// are spelled.
// spec: STO-98
pub(crate) fn resolve_parents(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        if c == std::path::Component::ParentDir {
            if out.is_symlink()
                && let Ok(real) = out.canonicalize()
            {
                out = real;
            }
            out.pop();
        } else {
            out.push(c);
        }
    }
    out
}

fn home() -> Result<PathBuf> {
    Env.home_dir().ok_or(MindError::HomeDirNotFound)
}

/// Expand a leading `~` / `~/` to the home directory; other paths pass through.
fn expand_home(path: &str) -> PathBuf {
    Env.expand_tilde(path)
}

/// Expand `~` and then resolve a relative agent-home path to an absolute one.
/// Compare the results as `Path`s, which ignores `.` components and a trailing
/// slash.
// spec: HARN-27
pub(crate) fn absolute_home(path: &str) -> Result<PathBuf> {
    make_absolute(expand_home(path))
}

/// Resolve a path to absolute against the current directory, leaving an
/// already-absolute path unchanged. Does not touch the filesystem (no symlink
/// resolution), so it works for a home that does not exist yet.
fn make_absolute(path: PathBuf) -> Result<PathBuf> {
    if path.is_absolute() {
        return Ok(path);
    }
    let cwd = std::env::current_dir().map_err(|e| MindError::io(".", e))?;
    Ok(cwd.join(path))
}

/// Canonicalize as much of `path` as exists on disk, re-appending the
/// non-existent trailing components lexically.
///
/// `Path::canonicalize` fails outright when the full path does not yet exist,
/// leaving symlinked ancestors unresolved. This resolves the deepest existing
/// ancestor (so e.g. macOS `/var` -> `/private/var` is applied) and rejoins the
/// remaining components, so containment checks compare like-for-like even for a
/// path that has not been created yet (a registered project lobe dir before its
/// first link). Falls back to the lexical path when nothing resolves.
pub(crate) fn canonicalize_existing(path: &Path) -> PathBuf {
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    let mut cur: &Path = path;
    loop {
        if let Ok(resolved) = cur.canonicalize() {
            let mut out = resolved;
            for name in tail.iter().rev() {
                out.push(name);
            }
            return out;
        }
        match (cur.file_name(), cur.parent()) {
            (Some(name), Some(parent)) => {
                tail.push(name.to_owned());
                cur = parent;
            }
            _ => return path.to_path_buf(),
        }
    }
}

/// Deduplicate a `Vec<Lobe>` by path, preserving first-seen order. When the same
/// path appears twice, the first-seen lobe (and its kinds) wins.
fn dedup_lobes(lobes: Vec<Lobe>) -> Vec<Lobe> {
    let mut seen = std::collections::HashSet::new();
    lobes
        .into_iter()
        .filter(|l| seen.insert(l.path.clone()))
        .collect()
}

/// Resolve a lobe from the combination of an optional base directory, an
/// optional harness preset name, and an optional relative subdirectory.
///
/// This is the single resolution entry point for `config lobes add` and the
/// planned `link-project` command. Three dispatch cases:
///
/// - **preset given** (`preset.is_some()`): subdir and kinds come from the
///   preset. `base` provides the root; when absent it defaults to `~` for a
///   [`Scope::Global`] preset or the cwd for a [`Scope::Project`] preset. The
///   resolved lobe path is `base / preset.rel_path`.
///
/// - **`subdir` given, no preset**: `base` defaults to the cwd when absent.
///   The resolved lobe path is `base / subdir`. kinds = `[Skill]`.
///
/// - **neither preset nor subdir** (bare path add): the lobe path is `base`
///   (required; if also absent, returns `MindError::LobeTargetRequired`).
///   kinds = None (all kinds).
///
/// In all cases the resolved path is made absolute (STO-16).
///
/// When `base` is explicitly given as the container of a preset or `subdir`
/// lobe and that path does not exist, returns `MindError::LobeBaseMissing`
/// (STO-56). The home directory is not statted, and neither is a bare path.
// spec: STO-16
// spec: STO-56
pub(crate) fn resolve_lobe(
    base: Option<&str>,
    preset: Option<&str>,
    subdir: Option<&str>,
) -> Result<(Lobe, Option<&'static Preset>)> {
    // Helper: check that an explicit base directory exists before using it.
    // We skip the stat when the expanded path is the home directory (always
    // present, and the caller may legitimately supply "~").
    let check_base = |base_str: &str| -> Result<PathBuf> {
        let expanded = expand_home(base_str);
        let is_home = Env.home_dir().is_some_and(|h| expanded == h);
        if !is_home && !expanded.exists() {
            return Err(MindError::LobeBaseMissing { path: expanded });
        }
        make_absolute(expanded)
    };

    // The path is recorded in `config.toml` and shown, so `.` components and a
    // trailing slash are dropped. `..` is kept: it can cross a symlink.
    let plain =
        |path: PathBuf| -> Result<PathBuf> { Ok(make_absolute(path)?.components().collect()) };

    if let Some(name) = preset {
        // --- Case 1: preset given ---
        let p = lookup_preset(name)?;
        let base_path: PathBuf = match base {
            Some(b) => check_base(b)?,
            None => match p.scope {
                Scope::Global => make_absolute(home()?)?,
                Scope::Project => {
                    make_absolute(std::env::current_dir().map_err(|e| MindError::io(".", e))?)?
                }
            },
        };
        let lobe_path = plain(base_path.join(p.rel_path))?;
        Ok((
            Lobe {
                path: lobe_path,
                kinds: Some(p.kinds.to_vec()),
            },
            Some(p),
        ))
    } else if let Some(rel) = subdir {
        // --- Case 2: subdir given, no preset ---
        let base_path: PathBuf = match base {
            Some(b) => check_base(b)?,
            None => make_absolute(std::env::current_dir().map_err(|e| MindError::io(".", e))?)?,
        };
        let lobe_path = plain(base_path.join(rel))?;
        Ok((
            Lobe {
                path: lobe_path,
                kinds: Some(vec![ItemKind::Skill]),
            },
            None,
        ))
    } else {
        // --- Case 3: neither preset nor subdir (bare path add) ---
        match base {
            Some(b) => {
                // Not statted: the path IS the lobe, not a container, and a
                // lobe directory is created on its first link.
                Ok((Lobe::all_kinds(plain(expand_home(b))?), None))
            }
            None => Err(MindError::LobeTargetRequired),
        }
    }
}

/// `mkdir -p` that tags failures with the offending path.
// spec: HARN-23
pub fn mkdir_p(path: &Path) -> Result<()> {
    std::fs::create_dir_all(path).map_err(|e| classify_mkdir_error(path, e))
}

/// Turn a raw `create_dir_all(path)` failure into a [`MindError`], substituting
/// the [`MindError::BrokenSymlinkPath`] diagnosis only for its exact known
/// signature (HARN-23). Split out from [`mkdir_p`] so the classification rule
/// can be exercised directly with a synthetic `io::Error` (a real
/// `create_dir_all` call cannot be made to report an arbitrary error kind
/// on demand).
///
/// `create_dir_all` reports a dangling-symlink component as a bare `File
/// exists` (`ErrorKind::AlreadyExists`; the link itself exists, so the
/// directory create refuses), which names neither the link nor what it points
/// at. That is reachable through a configured agent home whose path is a
/// broken symlink. Only substitute the diagnosis for exactly that error kind:
/// any other kind -- a permission or read-only-filesystem failure at some
/// deeper component, say -- keeps its real cause rather than being
/// misreported as a broken link just because a dangling symlink happens to
/// sit elsewhere in the same path.
fn classify_mkdir_error(path: &Path, e: std::io::Error) -> MindError {
    if e.kind() == std::io::ErrorKind::AlreadyExists {
        match broken_symlink_component(path) {
            Ok(Some((link, target))) => {
                return MindError::BrokenSymlinkPath {
                    path: path.to_path_buf(),
                    link,
                    target,
                };
            }
            // The broken component was identified, but its target could not
            // be read back (`read_link` itself failed); propagate that real
            // I/O error rather than rendering an empty target.
            Err(read_err) => return read_err,
            Ok(None) => {}
        }
    }
    MindError::io(path, e)
}

/// The first component of `path` (itself included) that is a symlink whose
/// target does not resolve, paired with that target resolved against the
/// link's own parent directory for display (so a relative target like
/// `../gone` renders as an interpretable path instead of a bare relative
/// string with nothing to resolve it against). `Ok(None)` when every existing
/// component resolves cleanly (or does not exist yet, a normal to-be-created
/// component). `Err(..)` when a broken-symlink component IS found but its
/// target cannot be read back at all (`read_link` failing is itself an I/O
/// error, distinct from a target that reads back but does not exist). Used to
/// explain a `create_dir_all` failure in terms of the broken link rather than
/// the `File exists` the OS reports.
///
/// Classification of "broken" is `ErrorKind::NotFound` specifically
/// (HARN-23): following a symlink via `std::fs::metadata` can also fail with
/// e.g. `PermissionDenied` or a symlink-loop error, neither of which means
/// "the target does not exist" -- misreporting either as a dangling link
/// would assert something false about a path that may well exist. A
/// non-`NotFound` failure is not treated as this component being broken; the
/// scan continues past it in case a later component is the genuine dangling
/// link.
fn broken_symlink_component(path: &Path) -> Result<Option<(PathBuf, PathBuf)>> {
    let mut prefix = PathBuf::new();
    for comp in path.components() {
        prefix.push(comp);
        // `symlink_metadata` succeeds on a dangling link; `metadata` follows it
        // and fails. That pair is exactly the broken-symlink signature.
        let Ok(md) = std::fs::symlink_metadata(&prefix) else {
            continue; // does not exist yet: a normal to-be-created component
        };
        if !md.file_type().is_symlink() {
            continue;
        }
        let Err(follow_err) = std::fs::metadata(&prefix) else {
            continue; // the symlink resolves fine: not the broken component
        };
        if follow_err.kind() != std::io::ErrorKind::NotFound {
            // Exists but is unreadable for some other reason (permission, a
            // symlink loop, ...): not "does not exist", so don't misreport it.
            continue;
        }
        return resolve_broken_link_display(&prefix, std::fs::read_link(&prefix)).map(Some);
    }
    Ok(None)
}

/// Turn a `read_link` result for a confirmed-broken symlink at `prefix` into
/// either the display-resolved `(link, target)` pair, or the I/O error
/// `read_link` itself produced (HARN-23). A `read_link` failure is a genuine
/// I/O error distinct from "the target does not exist" (which is what got
/// `prefix` classified as broken in the first place), so it propagates rather
/// than the caller rendering an empty target. A relative target is resolved
/// against `prefix`'s own parent directory before being returned, so it
/// displays as an interpretable path (e.g. `<parent>/../gone`) instead of a
/// bare relative string with nothing to resolve it against; an absolute
/// target is returned unchanged. Split out from [`broken_symlink_component`]
/// so this step can be exercised directly with a synthetic `read_link`
/// result -- a real dangling symlink's `read_link` call essentially cannot be
/// made to fail on demand once `symlink_metadata`/`metadata` already
/// succeeded/failed as required.
fn resolve_broken_link_display(
    prefix: &Path,
    target: std::io::Result<PathBuf>,
) -> Result<(PathBuf, PathBuf)> {
    let target = target.map_err(|e| MindError::io(prefix, e))?;
    let display_target = if target.is_absolute() {
        target
    } else {
        prefix
            .parent()
            .map(|parent| parent.join(&target))
            .unwrap_or(target)
    };
    Ok((prefix.to_path_buf(), display_target))
}

/// Crate-wide lock serializing every test (in any module) that mutates a
/// process-global environment variable (`MIND_POLICY_FILE`, `MIND_AGENT_HOMES`,
/// `MIND_HOME`, `CLAUDE_HOME`, `GITHUB_TOKEN`, `GH_TOKEN`, `PATH`, ...).
///
/// `std::env::set_var`/`remove_var` soundness is process-wide, not
/// module-wide: this crate's test binary runs `src/paths/`, `src/commands/`,
/// and `src/commands/evolve.rs` tests concurrently on multiple threads, and several
/// of them spawn a real `git`/`curl` child process, which snapshots `environ` at
/// spawn time. A per-module lock only protects a module's tests against
/// themselves, not against a concurrently running test in a different module
/// that is also mutating env vars — that is unsound in the general case even
/// though it has not been observed to misbehave. Hoisting a single lock here
/// (rather than one static per module) makes every env-mutating test in the
/// crate serialize against every other one. Test-only (`#[cfg(test)]`): it must
/// never be reachable from non-test code.
#[cfg(test)]
pub(crate) static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests;
