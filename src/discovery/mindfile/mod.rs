//! The optional `mind.toml` a source repo may place at its root to declare its
//! inventory explicitly, instead of relying on convention scanning.
//!
//! Everything is optional. A repo with no `mind.toml` is scanned by convention.
//! A repo with only `[source]` metadata still gets convention scanning. A repo
//! that declares `[[items]]` or `[discover]` opts out of convention scanning and
//! becomes authoritative for its own inventory.

use std::path::Path;

use serde::Deserialize;

use crate::error::{MindError, Result};
use crate::git::validate_ref_value;
use crate::kind::ItemKind;
use crate::source::Pin;
use crate::version::{Template, Version};

mod items;
mod nested;
mod sourcemeta;
mod versions;

pub use items::*;
pub use nested::*;
pub use sourcemeta::*;
pub use versions::*;

/// The lifecycle event a hook is bound to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookEvent {
    Install,
    /// Runs at `upgrade` in place of the install hooks (HOOK-120..122), for a
    /// setup step that must differ when the thing it belongs to is updated
    /// rather than first installed.
    Update,
    Uninstall,
    /// Runs once per command with the source's installed set (HOOK-190). Valid
    /// only on a source's hooks, never on an item's.
    Items,
}

impl HookEvent {
    /// The event's spelling in `mind.toml`, in a disclosure, and in a note.
    pub fn as_str(self) -> &'static str {
        match self {
            HookEvent::Install => "install",
            HookEvent::Update => "update",
            HookEvent::Uninstall => "uninstall",
            HookEvent::Items => "items",
        }
    }
}

/// Which declaration site a hook array belongs to: a source's hooks may use
/// the `items` event, an item's may not (HOOK-190).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HookSite {
    Source,
    Item,
}

/// One raw `[[hooks]]` entry as deserialized from `mind.toml`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hook {
    pub run: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub optional: bool,
    /// Raw event string; validated by `resolved_hooks` ("install" | "update" |
    /// "uninstall", default "install"). Kept as a string so an unknown value is
    /// a clear mind.toml schema error rather than an opaque serde failure.
    #[serde(default)]
    pub event: Option<String>,
}

/// A validated, normalized hook ready for execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedHook {
    pub run: String,
    pub name: Option<String>,
    pub optional: bool,
    pub event: HookEvent,
}

impl ResolvedHook {
    /// The label shown in disclosures: the name if non-empty, else the command.
    /// An empty or whitespace-only name is treated as absent (HOOK-51).
    pub fn label(&self) -> &str {
        match self.name.as_deref() {
            Some(n) if !n.trim().is_empty() => n,
            _ => &self.run,
        }
    }
}

/// The parsed `mind.toml`.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MindToml {
    #[serde(default)]
    pub source: SourceMeta,
    /// Explicit inventory; authoritative when non-empty.
    #[serde(default)]
    pub items: Vec<ItemDecl>,
    /// Glob-based discovery; authoritative when present.
    pub discover: Option<Discover>,
    /// Declared hooks in declaration order (HOOK-51).
    #[serde(default)]
    pub hooks: Vec<Hook>,
    /// Install profiles (PROF-1): profile name to members. Metadata like
    /// `[source]`: it never makes the file authoritative. Validated at load
    /// (PROF-2..4) by [`crate::profile::validate_table`].
    pub profiles: Option<crate::profile::ProfileTable>,
}

/// A path with ANSI/control/bidi code points stripped, for a message that will
/// be printed (DSC-95). A clone directory carries source-controlled components
/// (an owner, a repo, an item directory name), so a path is not inherently
/// safe terminal output.
fn sanitized_path(path: &Path) -> std::path::PathBuf {
    std::path::PathBuf::from(crate::sanitize::strip_ansi(&path.display().to_string()))
}

/// The keys that choose a release, from a `mind.toml` that is not the one being
/// installed (VER-3). Every other key is ignored, known or not, so a tip
/// written for a newer mind still leads an older one to a release it can read
/// (VER-5). The whole file is validated when that tree is loaded for real.
#[derive(Deserialize)]
struct TipToml {
    #[serde(default)]
    source: TipSource,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
struct TipSource {
    follow_branch: Option<String>,
    pin_tag: Option<String>,
    pin_ref: Option<String>,
    pin_version: Option<String>,
    release_tags: Option<ReleaseTags>,
    yanked: Option<Vec<String>>,
    auto_update: Option<RawAutoUpdate>,
    mind_home: Option<String>,
}

impl From<TipSource> for SourceMeta {
    fn from(tip: TipSource) -> SourceMeta {
        SourceMeta {
            follow_branch: tip.follow_branch,
            pin_tag: tip.pin_tag,
            pin_ref: tip.pin_ref,
            pin_version: tip.pin_version,
            release_tags: tip.release_tags,
            yanked: tip.yanked,
            auto_update: tip.auto_update,
            mind_home: tip.mind_home,
            ..SourceMeta::default()
        }
    }
}

/// The `[source]` keys of `text` that choose a release.
// spec: VER-5
fn tip_source(text: &str, toml_path: &Path) -> Result<SourceMeta> {
    let parsed: TipToml =
        toml::from_str(text).map_err(|e| explain_version_gap(text, toml_error(toml_path, &e)))?;
    Ok(parsed.source.into())
}

/// A `mind.toml` parse failure. The `toml` crate's message quotes the offending
/// input line, which is source-controlled text, so it is sanitized (DSC-95).
fn toml_error(toml_path: &Path, e: &toml::de::Error) -> MindError {
    MindError::Toml {
        path: sanitized_path(toml_path),
        // Line by line: the message points at the input with a caret on the
        // line below it.
        msg: crate::sanitize::strip_ansi_lines(&e.to_string()),
    }
}

/// `err`, the refusal of the `mind.toml` body `text`, as `MindTomlTooNew` when
/// the file declares a `min-mind-version` this binary does not meet: it likely
/// uses a key or value this binary predates. Otherwise a refused key that an
/// earlier `mind` read is `RemovedKey`, which names what replaced it.
// spec: DSC-117 DSC-127
fn explain_version_gap(text: &str, err: MindError) -> MindError {
    match (err, unmet_min_version_in_text(text)) {
        (MindError::Toml { path, msg } | MindError::MindToml { path, msg }, Some(required)) => {
            MindError::MindTomlTooNew {
                path,
                required,
                running: env!("CARGO_PKG_VERSION").to_string(),
                msg,
            }
        }
        (MindError::Toml { path, msg }, None) if removed_key(text, &msg).is_some() => {
            let (key, instead) = removed_key(text, &msg).expect("checked by the guard");
            MindError::RemovedKey {
                path,
                key,
                instead,
                melded: None,
            }
        }
        // With no declared floor, an unknown key is as likely to be newer than
        // this binary as misspelled. A floor that is met rules the first out.
        (MindError::Toml { path, msg }, None)
            if names_unknown_field(&msg) && versions::probe_min_version(text).is_none() =>
        {
            let msg = format!(
                "{}\nthe key is misspelled, or the source needs a newer mind (run `mind evolve`)",
                msg.trim_end()
            );
            MindError::Toml { path, msg }
        }
        (err, _) => err,
    }
}

/// Whether a `toml` parse message reports an unknown key.
fn names_unknown_field(msg: &str) -> bool {
    unknown_field(msg).is_some()
}

/// The key a `toml` parse message reports as unknown. The reason is its last
/// line; the lines before it quote the input.
fn unknown_field(msg: &str) -> Option<&str> {
    let reason = msg.trim_end().lines().next_back()?;
    let (key, _) = reason.strip_prefix("unknown field `")?.split_once('`')?;
    Some(key)
}

/// The removed key a `toml` parse message refuses, as written in `text`, and
/// what to write instead. A key of the same name in another table is not it.
// spec: DSC-127
fn removed_key(text: &str, msg: &str) -> Option<(&'static str, &'static str)> {
    let key = unknown_field(msg)?;
    let file: toml::Table = text.parse().ok()?;
    let in_source = || file.get("source").is_some_and(|s| s.get(key).is_some());
    let in_nested = || {
        file.get("discover")
            .and_then(|d| d.get("sources"))
            .and_then(toml::Value::as_array)
            .is_some_and(|entries| entries.iter().any(|e| e.get(key).is_some()))
    };
    match key {
        "prefix" if in_source() => Some(("[source] prefix", "rename it to `namespace`")),
        "install" if in_source() => Some((
            "[source] install",
            "declare the command in a `[[hooks]]` entry, `run = \"...\"`",
        )),
        "as" if in_nested() => Some(("[[discover.sources]] as", "rename it to `namespace`")),
        _ => None,
    }
}

/// What a default-branch `mind.toml` says about releases (VER-3): the tag
/// template, the yanked list (VER-46), and the range it recommends (VER-140).
#[derive(Debug, Default)]
pub struct ReleaseMeta {
    pub template: Option<Template>,
    pub yanked: Vec<Version>,
    pub recommended: Option<String>,
    /// The declared auto-update level (AUP-5).
    pub auto_update: Option<crate::auto_update::Level>,
}

impl ReleaseMeta {
    /// The release metadata `meta` declares. A malformed template, yanked
    /// entry, or auto-update level is a `MindToml` error; a `pin-version` that
    /// does not parse recommends nothing.
    pub fn from_source(meta: &SourceMeta, toml_path: &Path) -> Result<ReleaseMeta> {
        Ok(ReleaseMeta {
            template: meta.release_template(toml_path)?,
            yanked: meta.yanked_versions(toml_path)?,
            recommended: meta.recommended_range().map(|r| r.to_string()),
            auto_update: meta.auto_update_level(toml_path)?,
        })
    }
}

/// The release metadata declared by `text`, a `mind.toml` read from the
/// default branch (VER-3, VER-46, VER-140).
pub fn release_meta_from_text(text: &str, toml_path: &Path) -> Result<ReleaseMeta> {
    ReleaseMeta::from_source(&tip_source(text, toml_path)?, toml_path)
        .map_err(|e| explain_version_gap(text, e))
}

impl MindToml {
    /// Load `mind.toml` from a repo root, returning `None` if absent.
    ///
    /// Validates `[source].min-mind-version` format at parse time (DSC-40):
    /// the field, when present, must be a dotted purely-numeric version string.
    pub fn load(root: &Path) -> Result<Option<MindToml>> {
        let file = root.join("mind.toml");
        let Some(text) = Self::read(root, &file)? else {
            return Ok(None);
        };
        // spec: DSC-117 -- a file written for a newer mind likely fails on a
        // key or value this binary predates; name the version gap and the
        // update rather than leaving a bare schema error.
        Self::parse(&text, root, &file)
            .map(Some)
            .map_err(|e| explain_version_gap(&text, e))
    }

    /// The `mind.toml` at `root` reduced to the `[source]` keys that choose a
    /// release (VER-5), for a tip [`Self::load`] refused as too new. `None` if
    /// absent.
    pub fn load_tip(root: &Path) -> Result<Option<MindToml>> {
        let file = root.join("mind.toml");
        let Some(text) = Self::read(root, &file)? else {
            return Ok(None);
        };
        Ok(Some(MindToml {
            source: tip_source(&text, &file)?,
            ..MindToml::default()
        }))
    }

    /// The text of `file`, the `mind.toml` under `root`; `None` if absent.
    // spec: DSC-91 -- size-capped: refuses an oversized mind.toml with
    // MindError::MetadataTooLarge before allocating the whole file.
    fn read(root: &Path, file: &Path) -> Result<Option<String>> {
        match crate::limits::read_capped_manifest(root, file) {
            Ok(text) => Ok(Some(text)),
            Err(MindError::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {
                Ok(None)
            }
            Err(err) => Err(err),
        }
    }

    fn parse(text: &str, root: &Path, file: &Path) -> Result<MindToml> {
        let mut parsed: MindToml = toml::from_str(text).map_err(|e| toml_error(file, &e))?;
        // spec: DSC-40 — validate format of min-mind-version at parse time.
        if let Some(v) = &parsed.source.min_mind_version {
            validate_version_string(v, "min-mind-version", file)?;
        }
        // spec: VER-2 VER-46 -- a malformed release-tags template or yanked
        // entry fails the load, not the later resolution.
        parsed.source.release_template(&sanitized_path(file))?;
        parsed.source.yanked_versions(&sanitized_path(file))?;
        // spec: AUP-5
        parsed.source.auto_update_level(&sanitized_path(file))?;
        // spec: NS-25 — a declared `[source].namespace` that is a reserved
        // item-kind word is rejected at load, before it can reach the
        // effective-prefix resolution.
        //
        // spec: DSC-112 -- the reserved list is append-only, so this refusal
        // can also strike a source that melded cleanly before the word was
        // reserved (`workflow`, once the kind shipped). `catalog::scan_source_at`
        // re-words the `ReservedPrefix` it gets from here into
        // `MeldedSourceReservedPrefix`, which names the source and `mind unmeld`;
        // this load site has neither the source identity nor the registry to
        // know it is looking at one.
        if let Some(p) = &parsed.source.prefix {
            crate::namespace::validate_prefix(p)?;
        }
        // spec: DSC-81 — validate [discover] glob patterns at parse time:
        // reject absolute patterns and patterns with `..` components before
        // they can reach `glob_paths` and the filesystem.
        if let Some(discover) = &parsed.discover {
            validate_discover_patterns(discover, file)?;
        }
        // spec: PROF-2 PROF-3 PROF-4 -- the profile table's syntax, members,
        // and inclusion graph are checked here; an exact member's referent
        // needs the catalog and is checked at expansion (PROF-5).
        if let Some(profiles) = &parsed.profiles {
            crate::profile::validate_table(profiles, &sanitized_path(file))?;
        }
        // spec: DSC-92 -- a curated `[discover].sources` entry's relative local
        // `source` (`./rel/path`, `../rel/path`) is resolved against the
        // directory THIS mind.toml was read from, not against whatever
        // directory the consumer running `meld`/`sync` happens to be in.
        // Fixed here (the one read site) rather than at each use site, so it
        // covers meld's curated-source walk, sync's re-walk, and dump
        // uniformly. `root` itself is absolutized first in case a caller
        // passed a relative root.
        if let Some(discover) = &mut parsed.discover {
            let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
            let root_abs = std::path::PathBuf::from(crate::source::absolutize_against(
                &cwd,
                &root.to_string_lossy(),
            ));
            for ns in &mut discover.sources {
                if crate::source::is_relative_local_spec(&ns.source) {
                    ns.source = crate::source::absolutize_against(&root_abs, &ns.source);
                }
            }
        }
        Ok(parsed)
    }

    /// Whether this file takes over item discovery (vs. leaving it to
    /// convention). Nested `[discover].sources` alone does not.
    pub fn is_authoritative(&self) -> bool {
        !self.items.is_empty() || self.discover.as_ref().is_some_and(|d| d.has_item_globs())
    }

    /// The DSC-60 gate: whether this file declares its own discovery or hooks
    /// (an authoritative inventory, `[source].roots`, `[source].flat-skills`,
    /// or `[[hooks]]`), so a curator's roots, add-roots, flat-skills, and hooks
    /// for the repo are ignored. A file with only `[source]` metadata (a
    /// prefix, a description) leaves them in effect.
    pub fn gates_curated_config(&self) -> bool {
        self.is_authoritative()
            || self.source.roots.is_some()
            || self.source.flat_skills
            || !self.hooks.is_empty()
    }

    /// Whether the file relocates or reshapes convention discovery of the repo's
    /// OWN items via `[source].roots` or `[source].flat-skills` (as opposed to the
    /// authoritative `[[items]]`/`[discover]`-glob inventory, [`is_authoritative`]).
    ///
    /// This is the non-authoritative half of an "own-item source-discovery
    /// directive" (MKT-15): when set, the author is defining the repo's own items
    /// through convention at a chosen layout, which suppresses a co-present
    /// `.claude-plugin/` manifest's own-item layer (alongside the authoritative
    /// case, [`is_authoritative`]). A bare `[discover].sources` list is a curator
    /// directive over OTHER repos, not an own-item directive, so it deliberately
    /// does not count here (MKT-16).
    pub fn declares_scan_layout(&self) -> bool {
        // spec: MKT-15
        self.source.roots.is_some() || self.source.flat_skills
    }

    /// Return all hooks in resolved, normalized form.
    ///
    /// Each `[[hooks]]` entry is validated and kept in declaration order
    /// (HOOK-51). Entries with an empty/whitespace `run` are silently dropped
    /// (HOOK-3).
    pub fn resolved_hooks(&self, toml_path: &std::path::Path) -> Result<Vec<ResolvedHook>> {
        resolve_hook_array(&self.hooks, toml_path, "[source]", HookSite::Source)
    }
}

#[cfg(test)]
mod tests;
