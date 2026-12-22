//! Explicitly declared items and per-item `mind.toml`.

use super::*;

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
            &format!("item '{}'", crate::sanitize::strip_ansi(&self.name)),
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
        let text = match crate::limits::read_capped_manifest(item_dir, &file) {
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
                crate::sanitize::strip_ansi_lines(&e.to_string())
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
pub(super) fn resolve_hook_array(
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
