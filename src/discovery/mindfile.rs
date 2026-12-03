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

/// Repo-level metadata.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceMeta {
    pub description: Option<String>,
    /// An install hook (HOOK-1): a shell command the maintainer declares to build
    /// or install the tooling this source's items rely on. Run on `meld` after
    /// checkout, gated by a safety prompt (see spec/install-hooks.md). `None` when
    /// the source declares no hook.
    pub install: Option<String>,
    /// Namespace prefix applied to every item from this source (see
    /// [`crate::namespace`]). A consumer `meld --namespace` overrides it.
    /// `namespace` is the canonical key; the legacy `prefix` spelling still
    /// parses as a deprecated alias (DSC-82).
    #[serde(rename = "namespace", alias = "prefix")]
    pub prefix: Option<String>,
    /// The minimum `mind` version this repo expects. Enforced at scan/meld time:
    /// a source requiring a newer `mind` than the one running is rejected (see
    /// [`version_at_least`] and `catalog::scan`).
    #[serde(rename = "min-mind-version")]
    pub min_mind_version: Option<String>,
    /// Pin directive: track a named branch (DSC-41).
    #[serde(rename = "follow-branch")]
    pub follow_branch: Option<String>,
    /// Pin directive: fix to a tag (DSC-41).
    #[serde(rename = "pin-tag")]
    pub pin_tag: Option<String>,
    /// Pin directive: fix to a specific commit (DSC-41).
    #[serde(rename = "pin-ref")]
    pub pin_ref: Option<String>,
    /// Pin directive: follow release tags within a version range (VER-51).
    #[serde(rename = "pin-version")]
    pub pin_version: Option<String>,
    /// Convention scan roots (DSC-50). When set, convention discovery scans
    /// under each listed repo-root-relative directory instead of the repo root.
    #[serde(default)]
    pub roots: Option<Vec<String>>,
    /// Ignore patterns applied to every item of this source (IGN-1), matched
    /// against paths relative to each ITEM's own path, not the repo root. An
    /// item's own `[[items]].ignore` replaces this list for that item.
    #[serde(default)]
    pub ignore: Option<Vec<String>>,
    /// Flat skill layout (DSC-74). When true, convention discovery finds skills
    /// as bare-name directories with a direct `SKILL.md` under each scan root,
    /// with no `skills/` container. Default false (the DSC-10 container behavior).
    #[serde(rename = "flat-skills", default)]
    pub flat_skills: bool,
    /// Release tag template (VER-1): `true` for the default template, or a
    /// string with exactly one `{version}`. Metadata only: it does not make
    /// the file authoritative.
    #[serde(rename = "release-tags")]
    pub release_tags: Option<ReleaseTags>,
    /// Versions that version-pin resolution never selects (VER-46).
    pub yanked: Option<Vec<String>>,
    /// The highest auto-update level the maintainer wants (AUP-5): `true`,
    /// `"compatible"`, or `"breaking"`.
    #[serde(rename = "auto-update")]
    pub auto_update: Option<RawAutoUpdate>,
    /// How much git history the source's clone keeps (DSC-120): absent or
    /// `"shallow"` keeps the depth-1 clone (DSC-118); `"full"` deepens it.
    pub history: Option<History>,
    /// Remove the installed items a new commit no longer offers during an
    /// upgrade pass (LIFE-57). Read from the commit the source is on.
    #[serde(default)]
    pub prune: bool,
    /// The mind home this source is melded into (HOME-5), e.g. `"~/.mind"`.
    /// It must be one of the consumer's allowed homes, else the meld is
    /// refused; `meld --home` outranks it.
    // spec: HOME-5
    #[serde(rename = "mind-home")]
    pub mind_home: Option<String>,
    /// The lobe this source's items link into in place of the default lobe
    /// (LOBE-1), e.g. `"claude"` for `<home>/claude`. Relative to the
    /// source's mind home; it must lie under an allowed home (LOBE-2). Read
    /// from the commit the source is on.
    // spec: LOBE-1
    pub lobe: Option<String>,
}

/// `[source].history` (DSC-120). Any other value is a `MindToml` error.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum History {
    Shallow,
    Full,
}

/// The raw `[source].auto-update` value, before
/// [`SourceMeta::auto_update_level`] validates it.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum RawAutoUpdate {
    Flag(bool),
    Level(String),
}

/// The raw `[source].release-tags` value, before [`SourceMeta::release_template`]
/// validates it.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum ReleaseTags {
    Flag(bool),
    Template(String),
}

/// `[source].pin-version` as the range it means (VER-53): a source recommends
/// a range, so an exact version reads as its caret (`=1.2.3` is `^1.2.3`).
/// Holding one release is the consumer's call (`--pin version==X.Y.Z`).
// spec: VER-53
fn source_range(range: crate::version::Range) -> crate::version::Range {
    match range {
        crate::version::Range::Exact(v) => crate::version::Range::Caret {
            major: v.major,
            minor: Some(v.minor),
            patch: Some(v.patch),
            pre: v.pre,
        },
        caret => caret,
    }
}

impl SourceMeta {
    /// The declared release tag template, or `None` when `release-tags` is
    /// absent. A malformed template, or `release-tags = false`, is a
    /// `MindToml` error (VER-2).
    // spec: VER-1 VER-2
    pub fn release_template(&self, toml_path: &Path) -> Result<Option<Template>> {
        let bad = |msg: String| MindError::MindToml {
            path: toml_path.to_path_buf(),
            msg,
        };
        match &self.release_tags {
            None => Ok(None),
            Some(ReleaseTags::Flag(true)) => Ok(Some(Template::Default)),
            Some(ReleaseTags::Flag(false)) => Err(bad(
                "release-tags must be true or a template string such as \"v{version}\"".into(),
            )),
            Some(ReleaseTags::Template(s)) => Template::parse(s).map(Some).map_err(bad),
        }
    }

    /// The `[source].yanked` versions. An entry that is not a semver version
    /// is a `MindToml` error (VER-46).
    // spec: VER-46
    pub fn yanked_versions(&self, toml_path: &Path) -> Result<Vec<Version>> {
        self.yanked
            .iter()
            .flatten()
            .map(|s| {
                Version::parse(s).ok_or_else(|| MindError::MindToml {
                    path: toml_path.to_path_buf(),
                    msg: format!("yanked entry {s:?} is not a semver version (MAJOR.MINOR.PATCH)"),
                })
            })
            .collect()
    }

    /// The declared auto-update level (AUP-5): `true` is `compatible`; `false`,
    /// `"off"`, or any other value is a `MindToml` error.
    // spec: AUP-5
    pub fn auto_update_level(&self, toml_path: &Path) -> Result<Option<crate::auto_update::Level>> {
        use crate::auto_update::Level;
        let bad = |shown: String| MindError::MindToml {
            path: toml_path.to_path_buf(),
            msg: format!("auto-update {shown} must be true, \"compatible\", or \"breaking\""),
        };
        match &self.auto_update {
            None => Ok(None),
            Some(RawAutoUpdate::Flag(true)) => Ok(Some(Level::Compatible)),
            Some(RawAutoUpdate::Flag(false)) => Err(bad("false".into())),
            Some(RawAutoUpdate::Level(s)) => match Level::parse(s) {
                Some(Level::Off) | None => {
                    Err(bad(format!("{:?}", crate::sanitize::strip_ansi(s))))
                }
                Some(level) => Ok(Some(level)),
            },
        }
    }

    /// The range the author recommends (VER-140): `pin-version`, when it
    /// parses, with an exact version read as its caret (VER-53). Read
    /// leniently, so a typo there never fails a `sync`.
    pub fn recommended_range(&self) -> Option<crate::version::Range> {
        self.pin_version
            .as_deref()
            .and_then(crate::version::Range::parse)
            .map(source_range)
    }

    /// Whether `pin-version` is an exact version, which reads as its caret
    /// (VER-53); `review` says so.
    pub fn pin_version_is_exact(&self) -> bool {
        self.pin_version
            .as_deref()
            .and_then(crate::version::Range::parse)
            .is_some_and(|r| matches!(r, crate::version::Range::Exact(_)))
    }

    /// Return the single pin declared by this `[source]` section, or `None`
    /// if none is declared. More than one declared pin, or a `pin-version`
    /// range that does not parse, is a `MindToml` error (DSC-41, VER-51).
    // spec: VER-51
    pub fn pin_directive(&self, toml_path: &Path) -> Result<Option<Pin>> {
        // Collect which directives are set so we can detect conflicts and give
        // a useful error message naming both conflicting keys.
        let mut set: Vec<(&str, Pin)> = Vec::new();
        if let Some(b) = &self.follow_branch {
            validate_ref_value(b)?;
            set.push(("follow-branch", Pin::FollowBranch(b.clone())));
        }
        if let Some(t) = &self.pin_tag {
            validate_ref_value(t)?;
            set.push(("pin-tag", Pin::Tag(t.clone())));
        }
        if let Some(r) = &self.pin_ref {
            validate_ref_value(r)?;
            set.push(("pin-ref", Pin::Ref(r.clone())));
        }
        if let Some(v) = &self.pin_version {
            let range = crate::version::Range::parse(v).ok_or_else(|| MindError::MindToml {
                path: toml_path.to_path_buf(),
                msg: format!("pin-version {v:?} is not a version range (such as \"^1.2\")"),
            })?;
            let range = source_range(range);
            set.push((
                "pin-version",
                Pin::Version(crate::source::VersionPin::unresolved(&range)),
            ));
        }
        match set.len() {
            0 => Ok(None),
            1 => Ok(Some(set.remove(0).1)),
            _ => {
                let names: Vec<&str> = set.iter().map(|(k, _)| *k).collect();
                Err(MindError::MindToml {
                    path: toml_path.to_path_buf(),
                    msg: format!(
                        "conflicting pin directives: {}; declare at most one of follow-branch, pin-tag, pin-ref, pin-version",
                        names.join(", ")
                    ),
                })
            }
        }
    }
}

/// One explicitly declared item.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ItemDecl {
    /// `skill`, `agent`, `rule`, `command` (CMD-4), `workflow` (WF-1), or
    /// `tool`.
    pub kind: String,
    pub name: String,
    /// Path to the item, relative to the repo root (a dir for skills/tools).
    ///
    /// Shape is checked against the kind where the path meets the filesystem,
    /// in `catalog::from_decl`, not here: this reader is a pure parse of the
    /// TOML and has no clone to look in. A `workflow` entry whose path names a
    /// directory is refused there (DSC-109), since a workflow is exactly one
    /// `.js` file.
    pub path: String,
    /// Optional override for where to link this item within each agent home
    /// (lobe). The value is a path relative to each lobe root
    /// (e.g. `rules/style.md`), and is applied uniformly to every lobe that
    /// admits this item's kind: the symlink lands at `<lobe-home>/<link>`.
    /// With cross-harness lobes (Claude, Gemini, Codex, etc.) the same
    /// relative path is resolved against every admitted lobe. Absent means
    /// use the default location for the kind in each lobe.
    pub link: Option<String>,
    /// Optional description override (else taken from frontmatter).
    pub description: Option<String>,
    /// A tool's entrypoint, relative to its dir (what `{{tools:name}}` resolves
    /// to). Tool items only; else a `mind.toml` schema error.
    pub bin: Option<String>,
    /// A tool's per-item build command, run in staging at install. Tool items
    /// only; else a `mind.toml` schema error.
    pub build: Option<String>,
    /// An item install hook (HOOK-80): a shell command run on the host as the
    /// final step of installing this item (after the store swap and links), for
    /// side effects (set up a venv, register a helper). Valid on any kind. `None`
    /// means no install hook.
    pub install: Option<String>,
    /// An item update hook (HOOK-120, HOOK-125): a shell command run in place of
    /// the item's install hooks when the item is re-installed over an existing
    /// install. Valid on any kind. `None` means no update hook.
    pub update: Option<String>,
    /// An item uninstall hook (HOOK-80): a shell command run when this item is
    /// removed (at `forget`/`unmeld`/rename-on-upgrade), before its store copy
    /// and links are removed. Valid on any kind. `None` means no uninstall hook.
    pub uninstall: Option<String>,
    /// Item lifecycle hooks declared as an array (HOOK-86), the per-item analog
    /// of the source `[[hooks]]` array (HOOK-50): the field is `[[items.hooks]]`
    /// in `mind.toml`. Same fields/semantics as a source hook. The scalar
    /// `install`/`update`/`uninstall` above are folded in ahead of these (see
    /// [`ItemDecl::resolved_item_hooks`]).
    #[serde(default)]
    pub hooks: Vec<Hook>,
    /// Ignore patterns for this item (IGN-1), matched against paths relative to
    /// the item's own path. When present this REPLACES `[source].ignore` for
    /// this item rather than adding to it, matching how `[[items]]` overrides
    /// `[source]` elsewhere. The built-in VCS set (IGN-2) applies either way.
    #[serde(default)]
    pub ignore: Option<Vec<String>>,
}

impl ItemDecl {
    /// Resolve this item's lifecycle hooks (HOOK-86) in execution order.
    ///
    /// Mirrors [`MindToml::resolved_hooks`]: each scalar folds in as the first
    /// required hook of its event -- `install` (HOOK-80 shorthand), then
    /// `update` (HOOK-120), then `uninstall` -- all ahead of the
    /// `[[items.hooks]]` entries, which are then validated and appended in
    /// declaration order. An empty/whitespace `run` is dropped (HOOK-3) and an
    /// unknown `event` is a `mind.toml` schema error.
    pub fn resolved_item_hooks(&self, toml_path: &std::path::Path) -> Result<Vec<ResolvedHook>> {
        let mut out: Vec<ResolvedHook> = Vec::new();

        // HOOK-86: fold the scalar install/update/uninstall shorthand in first,
        // each as a required hook of its event.
        for (scalar, event) in [
            (&self.install, HookEvent::Install),
            (&self.update, HookEvent::Update),
            (&self.uninstall, HookEvent::Uninstall),
        ] {
            if let Some(cmd) = scalar {
                let trimmed = cmd.trim();
                if !trimmed.is_empty() {
                    out.push(ResolvedHook {
                        run: trimmed.to_owned(),
                        name: None,
                        optional: false,
                        event,
                    });
                }
            }
        }

        // HOOK-86: [[items.hooks]] entries in declaration order, validated the
        // same way as a source's [[hooks]].
        out.extend(self.resolved_item_array_hooks(toml_path)?);

        Ok(out)
    }

    /// Whether this declaration says anything at all about the item's hooks: a
    /// scalar `install`/`update`/`uninstall`, or an `[[items.hooks]]` entry.
    ///
    /// A declaration that does is authoritative for the item's hooks and
    /// suppresses the other two declaration sites (HOOK-132); one that does not
    /// leaves the item free to declare its own (an item-directory `mind.toml`,
    /// else frontmatter). Blank values do not count: they are absent (HOOK-3).
    // spec: HOOK-132
    pub fn declares_hooks(&self) -> bool {
        let scalar = [&self.install, &self.update, &self.uninstall]
            .into_iter()
            .flatten()
            .any(|c| !c.trim().is_empty());
        scalar || self.hooks.iter().any(|h| !h.run.trim().is_empty())
    }

    /// Resolve the `[[items.hooks]]` array entries (HOOK-86), validated in
    /// declaration order. Returns only the array-declared hooks; the scalar
    /// `install`/`uninstall` fold-in is handled by the caller
    /// (`resolved_item_hooks`), which prepends those scalars ahead of this
    /// result.
    fn resolved_item_array_hooks(&self, toml_path: &std::path::Path) -> Result<Vec<ResolvedHook>> {
        resolve_hook_array(
            &self.hooks,
            toml_path,
            &format!("item '{}'", self.name),
            HookSite::Item,
        )
    }
}

/// The optional per-item `mind.toml` a directory-backed item (a skill or a
/// tool) may ship in its own directory (HOOK-131).
///
/// A scoped-down manifest: `[[hooks]]` is the only table it accepts, with
/// exactly the fields and semantics of a source's `[[hooks]]` (HOOK-51). Any
/// other key is a schema error (`deny_unknown_fields`), so a source manifest
/// copied into an item directory fails loudly instead of being half-read.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ItemToml {
    #[serde(default)]
    pub hooks: Vec<Hook>,
    /// Accepted by the parser only so [`ItemToml::load`] can refuse it with a
    /// message naming the root-only rule (PROF-8), instead of the generic
    /// unknown-key error. Never read otherwise.
    #[serde(default)]
    profiles: Option<toml::Value>,
}

impl ItemToml {
    /// Read `<item_dir>/mind.toml`, or `Ok(None)` when the item ships none.
    ///
    /// Size-capped like every other metadata read (DSC-91). A parse failure or
    /// an unknown key is an error naming the file and the one-table rule: an
    /// item manifest exists only to declare code that will run on the host, so
    /// a malformed one must not degrade to "this item declares no hooks". The
    /// caller (`catalog::item_declared_hooks`) scopes that failure to the one
    /// item, dropping it from the catalog (DSC-98).
    ///
    /// spec: HOOK-131
    /// spec: DSC-95 -- the error carries the file's own path and the `toml`
    /// crate's annotated snippet, which quotes the offending input line
    /// verbatim. Both are source-controlled (a directory name, the file's
    /// bytes) and a raw ESC byte in a TOML file is itself a parse error, so the
    /// snippet is the path a hostile source would use; sanitize both here,
    /// where the message is composed, rather than at each print site.
    pub fn load(item_dir: &Path) -> Result<Option<ItemToml>> {
        let file = item_dir.join("mind.toml");
        let text = match crate::limits::read_capped_metadata(&file) {
            Ok(text) => text,
            Err(MindError::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {
                return Ok(None);
            }
            Err(err) => return Err(err),
        };
        let parsed: ItemToml = toml::from_str(&text).map_err(|e| MindError::MindToml {
            path: sanitized_path(&file),
            msg: format!(
                "not readable as an item manifest, whose only table is `[[hooks]]` (any other \
                 key is rejected): {}",
                crate::sanitize::strip_ansi(&e.to_string())
            ),
        })?;
        // spec: PROF-8 -- profiles select among a source's items, so only the
        // root mind.toml may declare them.
        if parsed.profiles.is_some() {
            return Err(MindError::MindToml {
                path: sanitized_path(&file),
                msg: "[profiles] is not allowed in an item manifest; profiles are read from the \
                      source's root mind.toml only"
                    .to_string(),
            });
        }
        Ok(Some(parsed))
    }

    /// This manifest's hooks, validated and in declaration order (HOOK-131).
    /// `path` is the item manifest's own path, so an error localizes to it.
    pub fn resolved_hooks(&self, path: &Path) -> Result<Vec<ResolvedHook>> {
        resolve_hook_array(&self.hooks, path, "item manifest", HookSite::Item)
    }
}

/// Validate and normalize a slice of raw `Hook` entries into `ResolvedHook`s
/// in declaration order. Used by `MindToml::resolved_hooks`,
/// `ItemDecl::resolved_item_array_hooks`, and `NestedSource::resolved_hooks`.
///
/// `location` names the `mind.toml` section the hooks belong to (e.g. `item
/// 'style'`, `[source]`, `nested source 'owner/repo'`) so a hook error localizes
/// which declaration is at fault instead of just naming the file.
///
/// Rules: default event is Install; "update" maps to Update (HOOK-120),
/// "uninstall" to Uninstall, and, on a source's hooks only, "items" to Items
/// (HOOK-190); any other event string is a `MindToml` error naming the events
/// legal at `site`. Empty/whitespace `run` entries are silently dropped
/// (HOOK-3). `run` is trimmed before storing.
fn resolve_hook_array(
    hooks: &[Hook],
    toml_path: &std::path::Path,
    location: &str,
    site: HookSite,
) -> Result<Vec<ResolvedHook>> {
    let mut out: Vec<ResolvedHook> = Vec::new();
    for hook in hooks {
        let run = hook.run.trim();
        if run.is_empty() {
            continue; // HOOK-3 generalized: skip blank run
        }
        let event = match hook.event.as_deref() {
            None | Some("install") => HookEvent::Install,
            // spec: HOOK-120
            Some("update") => HookEvent::Update,
            Some("uninstall") => HookEvent::Uninstall,
            // spec: HOOK-190
            Some("items") if site == HookSite::Source => HookEvent::Items,
            Some(e) => {
                // spec: DSC-95 -- the event string is source-controlled and is
                // echoed back here, on a message that reaches stderr (as a
                // scan error, or as the DSC-98 item-drop warning).
                let e = crate::sanitize::strip_ansi(e);
                let legal = match site {
                    HookSite::Source => "'install', 'update', 'uninstall', or 'items'",
                    HookSite::Item => "'install', 'update', or 'uninstall'",
                };
                return Err(MindError::MindToml {
                    path: sanitized_path(toml_path),
                    msg: format!("{location}: unknown hook event '{e}'; expected {legal}"),
                });
            }
        };
        out.push(ResolvedHook {
            run: run.to_owned(),
            name: hook.name.clone(),
            optional: hook.optional,
            event,
        });
    }
    Ok(out)
}

/// Glob-based discovery: per-kind include/exclude, plus nested sources.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Discover {
    #[serde(default)]
    pub skills: KindGlobs,
    #[serde(default)]
    pub agents: KindGlobs,
    #[serde(default)]
    pub rules: KindGlobs,
    /// Command globs match the command FILE (`commands/<name>.md`), as the agent
    /// and rule globs do (commands.md CMD-4).
    #[serde(default)]
    pub commands: KindGlobs,
    /// Workflow globs match the workflow FILE (`workflows/<name>.js`), as the
    /// agent, rule, and command globs do (workflows.md WF-6).
    #[serde(default)]
    pub workflows: KindGlobs,
    /// Tool globs match the tool DIRECTORY (e.g. `packages/*/tool`), not an
    /// anchor file: the matched directory is the tool.
    #[serde(default)]
    pub tools: KindGlobs,
    /// Resource globs match the resource entry itself, a file or a directory
    /// (resources.md RES-4).
    #[serde(default)]
    pub resources: KindGlobs,
    /// Other sources this repo curates. Melding this repo recursively melds each
    /// (see commands::meld), so a `mind.toml` can act as a registry / super-source.
    #[serde(default)]
    pub sources: Vec<NestedSource>,
}

/// Include/exclude glob patterns for one kind, relative to the repo root. An
/// item matched by `include` is kept unless it is also matched by `exclude`.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KindGlobs {
    #[serde(default)]
    pub include: Vec<String>,
    #[serde(default)]
    pub exclude: Vec<String>,
}

/// The action taken when a nested source's clone fails with an auth error (DSC-68).
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum AuthFailureAction {
    Skip,
    Error,
}

/// Auth-failure policy for a nested source (DSC-68). When the nested source's
/// clone fails with a credential-denial error, `action` (`"error"` or `"skip"`)
/// governs whether `meld` exits non-zero or warns and continues, and `message`
/// is an optional line shown to the user alongside the standard auth-failure line.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OnAuthFailure {
    pub action: AuthFailureAction,
    #[serde(default)]
    pub message: Option<String>,
}

/// A source referenced by a curated super-source.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NestedSource {
    /// A repo spec, parsed exactly like a `meld` argument.
    pub source: String,
    /// Canonical namespace key (DSC-78): namespace to impose on the nested source (like `meld --as`).
    #[serde(rename = "namespace", default)]
    pub namespace: Option<String>,
    /// Legacy alias key kept for backwards compatibility (DSC-78). Prefer `namespace`.
    #[serde(rename = "as", default)]
    pub alias: Option<String>,
    /// The kind of the item an item-link `source` names (DSC-100, LNK-21):
    /// `agent`, `rule`, or `command`. Read as a string here and parsed by
    /// [`NestedSource::item_kind`] so an unknown value is a `MindToml` error
    /// naming the entry, not an opaque deserialize failure.
    #[serde(default)]
    pub kind: Option<String>,
    /// When true, melding the super-source offers this nested source's items for
    /// install (the curator recommends installing it), instead of leaving them
    /// only registered and available. Default false (DSC-58).
    #[serde(default)]
    pub install: bool,
    /// A subset of the nested source's items to offer for install (DSC-62).
    /// Bare `kind:name` refs in source truth; a prefix in effect for the entry
    /// is applied at install time. `None` means this field is absent (fall back
    /// to the `install` boolean). `Some([])` is equivalent to `install = false`
    /// (offer nothing). Setting this alongside `install = true` is an error
    /// (DSC-64).
    #[serde(rename = "install-items", default)]
    pub install_items: Option<Vec<String>>,
    /// Profiles of the nested source to enable at install (PROF-26), as if
    /// given as `--profile`. Composes with `install-items` (the union is
    /// installed); setting it alongside `install = true` is an error.
    #[serde(default)]
    pub profiles: Option<Vec<String>>,
    /// `false` acts as `--no-default-profile` for the nested source (PROF-26).
    /// `None` and `Some(true)` keep `default` enabled.
    #[serde(rename = "default-profile", default)]
    pub default_profile: Option<bool>,
    /// Curator-supplied pin: track a named branch (DSC-59, DSC-41 one-of).
    #[serde(rename = "follow-branch", default)]
    pub follow_branch: Option<String>,
    /// Curator-supplied pin: fix to a named tag (DSC-59, DSC-41 one-of).
    #[serde(rename = "pin-tag", default)]
    pub pin_tag: Option<String>,
    /// Curator-supplied pin: fix to a specific commit sha (DSC-59, DSC-41
    /// one-of). Also emitted by `mind dump` (DUMP-1, DUMP-4, DSC-65).
    #[serde(rename = "pin-ref", default)]
    pub pin_ref: Option<String>,
    /// Curator-supplied pin: follow release versions in a range (VER-110,
    /// DSC-41 one-of).
    #[serde(rename = "pin-version", default)]
    pub pin_version: Option<String>,
    /// Curator-supplied convention scan roots (DSC-59 / DSC-50 shape): when
    /// set, convention discovery scans under each listed directory instead of
    /// the repo root.
    #[serde(default)]
    pub roots: Option<Vec<String>>,
    /// Curator-supplied `--add-root` convention roots (STO-55, DUMP-11): extra
    /// roots that compose with the nested source's discovery layer. Unlike
    /// `roots`, these are NOT gated by DSC-60 (add-root always composes, DSC-84);
    /// they are threaded to the nested meld as the consumer `--add-root` override.
    /// Emitted by `mind dump` (DUMP-11).
    #[serde(rename = "add-roots", default)]
    pub add_roots: Option<Vec<String>>,
    /// Curator-supplied flat skill layout (DSC-77): when true, the nested source
    /// uses the flat skill layout (DSC-74). Like `roots`, gated by DSC-60: applied
    /// only when the nested source ships no `mind.toml` of its own.
    #[serde(rename = "flat-skills", default)]
    pub flat_skills: bool,
    /// Curator-supplied lifecycle hooks (DSC-59). Addressed in mind.toml as
    /// `[[discover.sources.hooks]]` entries; validated the same way as a
    /// source-level `[[hooks]]` array.
    #[serde(default)]
    pub hooks: Vec<Hook>,
    /// Auth failure policy for this nested source (DSC-68). When set and the
    /// source's clone fails with credential-denial errors, `action` governs
    /// whether to skip or error, and `message` is shown to the user.
    #[serde(rename = "on-auth-failure", default)]
    pub on_auth_failure: Option<OnAuthFailure>,
    /// The mind home to meld this nested source into (HOME-10). Like `meld
    /// --home`, it must be an allowed home and outranks the nested source's
    /// own `[source] mind-home`.
    #[serde(rename = "mind-home", default)]
    pub mind_home: Option<String>,
}

impl NestedSource {
    /// Return the effective namespace alias for this nested source (DSC-78).
    ///
    /// `namespace` is the canonical key; `as` is the legacy alias. When both
    /// are set, `namespace` wins. Returns `None` when neither is set.
    pub fn effective_alias(&self) -> Option<String> {
        self.namespace.clone().or_else(|| self.alias.clone())
    }

    /// The parsed `kind =` of this entry (DSC-100), or `None` when absent.
    ///
    /// An unknown kind word is a `MindToml` error naming the entry and the
    /// legal set. Whether the kind FITS the entry's link shape (LNK-21) is
    /// decided later, against the clone.
    pub fn item_kind(&self, toml_path: &Path) -> Result<Option<ItemKind>> {
        let Some(raw) = self
            .kind
            .as_deref()
            .map(str::trim)
            .filter(|k| !k.is_empty())
        else {
            return Ok(None);
        };
        ItemKind::parse(raw)
            .map(Some)
            .ok_or_else(|| MindError::MindToml {
                path: toml_path.to_path_buf(),
                msg: format!(
                    "nested source '{}': unknown kind '{}'; expected agent, rule, or command",
                    crate::sanitize::strip_ansi(&self.source),
                    crate::sanitize::strip_ansi(raw)
                ),
            })
    }

    /// Validate this entry for mutual-exclusion constraints (DSC-64).
    ///
    /// `install = true` together with a non-empty `install_items` list is a
    /// `MindToml` error: offering all and offering a named subset are mutually
    /// exclusive.
    pub fn validate(&self, toml_path: &Path) -> Result<()> {
        if self.install
            && self
                .install_items
                .as_ref()
                .is_some_and(|items| !items.is_empty())
        {
            return Err(MindError::MindToml {
                path: toml_path.to_path_buf(),
                msg: format!(
                    "nested source '{}': install = true and install-items are mutually exclusive; \
                     use install-items alone to offer a subset, or install = true to offer all",
                    self.source
                ),
            });
        }
        // spec: PROF-26 -- `profiles` is a subset directive like
        // `install-items`, so it conflicts with `install = true` the same way
        // (DSC-64), and each name must be well formed (PROF-2).
        if let Some(profiles) = &self.profiles {
            if self.install && !profiles.is_empty() {
                return Err(MindError::MindToml {
                    path: toml_path.to_path_buf(),
                    msg: format!(
                        "nested source '{}': install = true and profiles are mutually exclusive; \
                         use profiles alone to offer those profiles, or install = true to offer \
                         the source's default",
                        crate::sanitize::strip_ansi(&self.source)
                    ),
                });
            }
            for name in profiles {
                if let Some(reason) = crate::profile::name_problem(name) {
                    return Err(MindError::MindToml {
                        path: toml_path.to_path_buf(),
                        msg: format!(
                            "nested source '{}': profile name '{}' {reason}",
                            crate::sanitize::strip_ansi(&self.source),
                            crate::sanitize::strip_ansi(name)
                        ),
                    });
                }
            }
        }
        Ok(())
    }

    /// Return the curator-supplied pin directive, or `None` when not set.
    ///
    /// Accepts any of `follow-branch`, `pin-tag`, `pin-ref`, or `pin-version`
    /// (DSC-59, DSC-41 one-of rule, VER-110). Declaring more than one, or a
    /// `pin-version` that does not parse, is a `MindToml` error.
    pub fn pin_directive(&self, toml_path: &Path) -> Result<Option<Pin>> {
        // spec: DSC-59 DSC-65 DSC-66
        let mut set: Vec<(&str, Pin)> = Vec::new();
        if let Some(b) = &self.follow_branch {
            validate_ref_value(b)?;
            set.push(("follow-branch", Pin::FollowBranch(b.clone())));
        }
        if let Some(t) = &self.pin_tag {
            validate_ref_value(t)?;
            set.push(("pin-tag", Pin::Tag(t.clone())));
        }
        if let Some(r) = &self.pin_ref {
            validate_ref_value(r)?;
            set.push(("pin-ref", Pin::Ref(r.clone())));
        }
        if let Some(v) = &self.pin_version {
            let range = crate::version::Range::parse(v).ok_or_else(|| MindError::MindToml {
                path: toml_path.to_path_buf(),
                msg: format!(
                    "nested source '{}': pin-version {v:?} is not a version range (such as \"^1.2\" or \"=1.2.3\")",
                    self.source
                ),
            })?;
            set.push((
                "pin-version",
                Pin::Version(crate::source::VersionPin::unresolved(&range)),
            ));
        }
        match set.len() {
            0 => Ok(None),
            1 => Ok(Some(set.remove(0).1)),
            _ => {
                let names: Vec<&str> = set.iter().map(|(k, _)| *k).collect();
                Err(MindError::MindToml {
                    path: toml_path.to_path_buf(),
                    msg: format!(
                        "nested source '{}': conflicting pin directives: {}; declare at most one of follow-branch, pin-tag, pin-ref, pin-version",
                        self.source,
                        names.join(", ")
                    ),
                })
            }
        }
    }

    /// Resolve this nested source's curator-supplied lifecycle hooks in
    /// declaration order.
    ///
    /// Validation rules mirror the source-level `[[hooks]]` (see
    /// `MindToml::resolved_hooks`): the default event is Install, explicit
    /// "uninstall" maps to Uninstall, any other event string is a `MindToml`
    /// error naming the bad value and the legal set. Empty/whitespace `run`
    /// entries are silently dropped (HOOK-3). There is no legacy
    /// `[source].install` fold-in here; that is a MindToml-only concern.
    pub fn resolved_hooks(&self, toml_path: &std::path::Path) -> Result<Vec<ResolvedHook>> {
        resolve_hook_array(
            &self.hooks,
            toml_path,
            &format!("nested source '{}'", self.source),
            HookSite::Source,
        )
    }
}

impl Discover {
    /// Every per-kind glob list this section can carry, in kind order.
    ///
    /// The single enumeration of the kinds: `has_item_globs` and
    /// `validate_discover_patterns` both read it, so a kind added to
    /// [`Discover`] cannot be silently honored by one and skipped by the other
    /// (which is exactly how `commands` first landed: discovered by the scan,
    /// but neither authoritative nor validated).
    fn kind_globs(&self) -> [&KindGlobs; 7] {
        [
            &self.skills,
            &self.agents,
            &self.rules,
            &self.commands,
            &self.workflows,
            &self.tools,
            &self.resources,
        ]
    }

    /// Whether this section declares item globs (as opposed to only nested
    /// sources). Item globs turn off convention discovery; a bare `sources` list
    /// does not.
    pub fn has_item_globs(&self) -> bool {
        self.kind_globs().iter().any(|g| !g.include.is_empty())
    }
}

/// Validate every glob pattern in a `[discover]` section (DSC-81): patterns
/// must be relative (no leading `/` or `~`) and must not contain `..` components.
/// Called at parse time in [`MindToml::load`].
fn validate_discover_patterns(discover: &Discover, toml_path: &Path) -> Result<()> {
    let all_globs: Vec<&str> = discover
        .kind_globs()
        .into_iter()
        .flat_map(|g| g.include.iter().chain(g.exclude.iter()))
        .map(String::as_str)
        .collect();

    for pattern in all_globs {
        let pp = std::path::Path::new(pattern);
        // DSC-95: the pattern is source-controlled and this message reaches the
        // terminal, so echo it stripped. The rejection tests the RAW pattern;
        // only the rendering is sanitized.
        let shown = crate::sanitize::strip_ansi(pattern);
        if pp.is_absolute() || pattern.starts_with('~') {
            return Err(MindError::MindToml {
                path: toml_path.to_path_buf(),
                msg: format!(
                    "discover glob '{shown}' is absolute; globs must be relative to the repo root"
                ),
            });
        }
        use std::path::Component;
        if pp.components().any(|c| c == Component::ParentDir) {
            return Err(MindError::MindToml {
                path: toml_path.to_path_buf(),
                msg: format!(
                    "discover glob '{shown}' contains '..'; globs must not escape the repo root"
                ),
            });
        }
    }
    Ok(())
}

/// Returns `true` if `s` is a dotted numeric version string acceptable as a
/// version pin or `min-mind-version` value (e.g. "1", "0.7", "2.3.1").
/// Each dot-separated component must be a non-empty run of ASCII digits.
pub fn is_plausible_version(s: &str) -> bool {
    !s.is_empty()
        && s.split('.')
            .all(|c| !c.is_empty() && c.bytes().all(|b| b.is_ascii_digit()))
}

/// Returns `true` if `s` is safe to interpolate as a single URL path segment
/// naming a resolved `evolve` release tag (STO-76): a dotted numeric version
/// (as accepted by [`is_plausible_version`]) optionally followed by a
/// semver-shaped prerelease suffix (`-...`) and/or build-metadata suffix
/// (`+...`), e.g. `"1.2.3"`, `"1.2.3-rc1"`, `"1.2.3-rc.2"`, `"1.2.3+build.5"`.
///
/// This is a DIFFERENT question from [`is_plausible_version`], which answers
/// "is this a valid `min-mind-version` / policy version pin" and correctly
/// excludes a prerelease suffix there (meaningless for those fields). Reusing
/// that validator for a resolved `evolve` target refuses a legitimate
/// `evolve --to 1.2.3-rc1` outright -- testing a prerelease before promoting
/// it is a legitimate thing to want, and since GitHub's `releases/latest`
/// excludes prereleases, an explicit `--to` is the only way to reach one. This
/// validator accepts that shape while still rejecting anything that could
/// escape or split a URL path segment: `/`, `\`, whitespace, control
/// characters, and -- critically -- a run of two or more consecutive `.`
/// characters ANYWHERE in the string, including inside the suffix (e.g.
/// `1.0.0-../..`), which would otherwise smuggle a `..` traversal segment into
/// the release-asset or `SHA256SUMS` URL once curl normalizes it.
///
/// The `-`/`+` suffixes are validated the same way as the base version: split
/// on `.`, every component must be non-empty. A `..` produces an empty
/// component between the two dots, so it is rejected there exactly as it is
/// in the base version, and any character outside `[0-9A-Za-z-]` (in
/// particular `/` and `\`) fails the per-component check regardless of `.`
/// placement.
///
/// Grammar (informally, an IDENTIFIER LIST, not a bare character class): the
/// base is `\d+(\.\d+)*`; each optional suffix is `ident(\.ident)*` with
/// `ident = [0-9A-Za-z-]+` (one or more of that charset, so EVERY
/// dot-separated identifier must itself be non-empty). This is deliberately
/// NOT the same shape as `(-[0-9A-Za-z.-]+)?` (a single run of the charset
/// including `.`): that looser reading would also "accept" a suffix built
/// entirely of dots (e.g. `..`, `-[dot][dot]`), since `.` is itself a member
/// of the charset -- it says nothing about a component between two dots
/// being non-empty. The identifier-list form is what the implementation
/// above actually enforces (`is_valid_semver_identifiers` splits on `.` and
/// rejects any empty piece), and it is what excludes STO-76's traversal
/// payload smuggled inside a suffix (e.g. `1.0.0-../..`).
pub fn is_plausible_release_tag(s: &str) -> bool {
    let (rest, build) = match s.split_once('+') {
        Some((rest, build)) => (rest, Some(build)),
        None => (s, None),
    };
    let (base, prerelease) = match rest.split_once('-') {
        Some((base, pre)) => (base, Some(pre)),
        None => (rest, None),
    };
    if !is_plausible_version(base) {
        return false;
    }
    if let Some(pre) = prerelease
        && !is_valid_semver_identifiers(pre)
    {
        return false;
    }
    if let Some(build) = build
        && !is_valid_semver_identifiers(build)
    {
        return false;
    }
    true
}

/// Whether `s` is a valid dot-separated run of semver identifiers: every
/// component (as split by `.`) must be non-empty and consist solely of ASCII
/// alphanumerics and `-`. An empty component (from a leading/trailing/doubled
/// `.`, as in `..`) is rejected, and so is any other character -- in
/// particular `/`, `\`, whitespace, and control characters -- wherever it
/// appears, even inside a single dot-free component. Used by
/// [`is_plausible_release_tag`] to validate the prerelease and build-metadata
/// suffixes.
fn is_valid_semver_identifiers(s: &str) -> bool {
    !s.is_empty()
        && s.split('.')
            .all(|c| !c.is_empty() && c.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
}

/// Validate that `val` is a well-formed dotted numeric version string, as
/// required for `min-mind-version` (DSC-40). A valid string is non-empty, and
/// every dot-separated component is itself non-empty and consists solely of
/// ASCII decimal digits (e.g. `"1"`, `"0.7"`, `"2.3.1"`). Returns a
/// `MindToml` error naming `field` and the bad value when validation fails.
///
/// This validator applies to the *field value* in `mind.toml`. The running
/// binary's version string (from the build environment) may carry a
/// pre-release segment (e.g. `0.2.0-rc1`); such a segment is stripped from
/// the whole string (not per dotted component) before parsing in
/// [`version_at_least`], so `0.2.0-rc1` compares as `0.2.0`, not `0`.
fn validate_version_string(val: &str, field: &str, path: &Path) -> Result<()> {
    let bad = |reason: &str| {
        Err(MindError::MindToml {
            path: path.to_path_buf(),
            msg: format!(
                "field '{field}' must be a dotted numeric version \
                 (e.g. \"1\", \"0.7\", \"2.3.1\"); got {val:?} ({reason})"
            ),
        })
    };
    if val.is_empty() {
        return bad("empty string");
    }
    for component in val.split('.') {
        if component.is_empty() {
            return bad("empty component");
        }
        if !component.bytes().all(|b| b.is_ascii_digit()) {
            return bad(&format!(
                "component {component:?} is not a non-negative integer"
            ));
        }
    }
    Ok(())
}

/// Whether `running` satisfies `>= required`, comparing dotted numeric version
/// components (a missing component counts as 0, so `0.2` == `0.2.0`). A
/// trailing prerelease (`-suffix`) or build (`+suffix`) tag is stripped from
/// the WHOLE string, before splitting on `.`, so `0.22.1-dev` compares as
/// `0.22.1`, not `0.22.0`; a component with no leading digits at all still
/// compares as 0.
///
/// The strip happens once, on the whole string, rather than per dotted
/// component: stripping per-component would mis-parse a dotted prerelease
/// like `1.0.0-rc.2` as `[1, 0, 0, 2]` (the `.2` surviving as a spurious
/// fourth component), which reads as numerically ABOVE the plain `1.0.0` it
/// should tie with. Whole-string stripping instead parses `1.0.0-rc.2` as
/// `[1, 0, 0]`, tying with `1.0.0` in both directions, which is what lets
/// `commands::evolve::decision` treat a dotted prerelease as offering the same-numbered
/// release rather than silently reporting up to date.
pub fn version_at_least(running: &str, required: &str) -> bool {
    let parse = |v: &str| -> Vec<u64> {
        let end = v.find(['-', '+']).unwrap_or(v.len());
        v[..end]
            .split('.')
            .map(|c| c.trim().parse::<u64>().unwrap_or(0))
            .collect()
    };
    let r = parse(running);
    let req = parse(required);
    for i in 0..r.len().max(req.len()) {
        let a = r.get(i).copied().unwrap_or(0);
        let b = req.get(i).copied().unwrap_or(0);
        if a != b {
            return a > b;
        }
    }
    true
}

/// The running binary's version without its pre-release or build suffix
/// (`0.31.0-dev` -> `0.31.0`), the form `init-source` writes as a fresh
/// `min-mind-version` (INIT-13) and the validator accepts (DSC-40).
pub fn running_release_version() -> &'static str {
    let v = env!("CARGO_PKG_VERSION");
    &v[..v.find(['-', '+']).unwrap_or(v.len())]
}

/// The `[source].min-mind-version` a source declares when the running binary
/// is older than it, else `None` (DSC-40).
pub fn unmet_min_version(mindfile: Option<&MindToml>) -> Option<&str> {
    mindfile
        .and_then(|m| m.source.min_mind_version.as_deref())
        .filter(|required| !version_at_least(env!("CARGO_PKG_VERSION"), required))
}

/// Pull a plausible `[source].min-mind-version` out of a `mind.toml` the
/// strict parse rejected (DSC-117). Lenient on purpose: the file may use keys
/// or tables this binary predates, which is the case worth explaining.
fn probe_min_version(text: &str) -> Option<String> {
    let table: toml::Table = toml::from_str(text).ok()?;
    let v = table.get("source")?.get("min-mind-version")?.as_str()?;
    is_plausible_version(v).then(|| v.to_string())
}

/// The `[source].min-mind-version` declared by `text`, when the running binary
/// does not meet it (VER-41). Read leniently, since a release's file may use
/// keys this binary predates.
pub fn unmet_min_version_in_text(text: &str) -> Option<String> {
    probe_min_version(text)
        .filter(|required| !version_at_least(env!("CARGO_PKG_VERSION"), required))
}

/// A path with ANSI/control/bidi code points stripped, for a message that will
/// be printed (DSC-95). A clone directory carries source-controlled components
/// (an owner, a repo, an item directory name), so a path is not inherently
/// safe terminal output.
fn sanitized_path(path: &Path) -> std::path::PathBuf {
    std::path::PathBuf::from(crate::sanitize::strip_ansi(&path.display().to_string()))
}

/// Only the `[source]` table of a `mind.toml`, for reading release metadata
/// from a file that is not checked out (VER-3). The rest of the file is
/// validated when that tree is loaded for real.
#[derive(Deserialize)]
struct SourceOnly {
    #[serde(default)]
    source: SourceMeta,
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
    let parsed: SourceOnly = toml::from_str(text).map_err(|e| MindError::Toml {
        path: sanitized_path(toml_path),
        msg: crate::sanitize::strip_ansi(&e.to_string()),
    })?;
    ReleaseMeta::from_source(&parsed.source, toml_path)
}

impl MindToml {
    /// Load `mind.toml` from a repo root, returning `None` if absent.
    ///
    /// Validates `[source].min-mind-version` format at parse time (DSC-40):
    /// the field, when present, must be a dotted purely-numeric version string.
    pub fn load(root: &Path) -> Result<Option<MindToml>> {
        let file = root.join("mind.toml");
        // spec: DSC-91 -- size-capped read: refuses an oversized mind.toml with
        // MindError::MetadataTooLarge before allocating the whole file, instead
        // of the earlier unconditional `std::fs::read_to_string`.
        let text = match crate::limits::read_capped_metadata(&file) {
            Ok(text) => text,
            Err(MindError::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {
                return Ok(None);
            }
            Err(err) => return Err(err),
        };
        // spec: DSC-95 -- same sanitizing as the item-manifest read above: the
        // `toml` crate's parse error quotes the offending input line, which is
        // source-controlled text, and a raw ESC byte in a TOML file is always a
        // parse error, so this snippet is always reachable from `meld`/`recall`.
        let mut parsed: MindToml = toml::from_str(&text).map_err(|e| {
            let msg = crate::sanitize::strip_ansi(&e.to_string());
            // spec: DSC-117 -- a file written for a newer mind likely fails
            // here on a key this binary predates; name the version gap and
            // the update rather than leaving a bare schema error.
            match probe_min_version(&text) {
                Some(required) if !version_at_least(env!("CARGO_PKG_VERSION"), &required) => {
                    MindError::MindTomlTooNew {
                        path: sanitized_path(&file),
                        required,
                        running: env!("CARGO_PKG_VERSION").to_string(),
                        msg,
                    }
                }
                _ => MindError::Toml {
                    path: sanitized_path(&file),
                    msg,
                },
            }
        })?;
        // spec: DSC-40 — validate format of min-mind-version at parse time.
        if let Some(v) = &parsed.source.min_mind_version {
            validate_version_string(v, "min-mind-version", &file)?;
        }
        // spec: VER-2 VER-46 -- a malformed release-tags template or yanked
        // entry fails the load, not the later resolution.
        parsed.source.release_template(&sanitized_path(&file))?;
        parsed.source.yanked_versions(&sanitized_path(&file))?;
        // spec: AUP-5
        parsed.source.auto_update_level(&sanitized_path(&file))?;
        // spec: NS-25 — a declared `[source].prefix` that is a reserved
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
            validate_discover_patterns(discover, &file)?;
        }
        // spec: PROF-2 PROF-3 PROF-4 -- the profile table's syntax, members,
        // and inclusion graph are checked here; an exact member's referent
        // needs the catalog and is checked at expansion (PROF-5).
        if let Some(profiles) = &parsed.profiles {
            crate::profile::validate_table(profiles, &sanitized_path(&file))?;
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
        Ok(Some(parsed))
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
    /// The legacy `[source].install` (HOOK-50 back-compat) folds in as the
    /// first required install hook when non-empty after trimming. Then each
    /// `[[hooks]]` entry is validated and appended in declaration order.
    /// Entries with an empty/whitespace `run` are silently dropped (HOOK-3).
    pub fn resolved_hooks(&self, toml_path: &std::path::Path) -> Result<Vec<ResolvedHook>> {
        let mut out: Vec<ResolvedHook> = Vec::new();

        // HOOK-50: fold legacy [source].install into a required install hook.
        if let Some(cmd) = &self.source.install {
            let trimmed = cmd.trim();
            if !trimmed.is_empty() {
                out.push(ResolvedHook {
                    run: trimmed.to_owned(),
                    name: None,
                    optional: false,
                    event: HookEvent::Install,
                });
            }
        }

        // HOOK-51: [[hooks]] entries in declaration order.
        out.extend(resolve_hook_array(
            &self.hooks,
            toml_path,
            "[source]",
            HookSite::Source,
        )?);

        Ok(out)
    }
}

#[cfg(test)]
mod tests;
