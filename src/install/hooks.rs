//! Reference expansion and the item install and uninstall hooks.

use super::*;

/// Rewrite reference tokens in every file under the staged copy that expands
/// them (`namespace::item_expands_tokens`, NS-53/NS-57/WF-25: a markdown file,
/// a workflow's own `.js`, or a file the item lists in `expand:`; a token
/// anywhere else is left literal): the `{{ns:name}}` name tokens, then the
/// `{{self}}` / `{{tools:name}}` / `{{path:ref}}` path tokens. Both resolve
/// against `siblings` (every item in the same source) and a bad reference in
/// either pass aborts the staged install.
/// An `expand:`-listed file renders path tokens absolute rather than in the
/// TOOL-16 `~` form (TOOL-20); the other two keep `~`.
/// Also validates the `requires` frontmatter entries (DEP-6): each must resolve
/// to exactly one sibling (not source-qualified, not ambiguous, not missing);
/// and each `expand:` entry must be a safe relative path naming a shipped file.
pub(super) fn expand_references(
    root: &Path,
    item: &CatalogItem,
    siblings: &[CatalogItem],
    store_root: &Path,
) -> Result<()> {
    let names: std::collections::HashSet<String> =
        siblings.iter().map(|s| s.name.clone()).collect();
    // spec: NS-42 -- agent referents expand bare even under a prefix. Compute the
    // set of agent bare names that are NOT also a non-agent sibling name (the
    // cross-kind shadow rule: if a name is both an agent and a skill/rule/tool, it
    // is NOT bare -- it keeps the prefix).
    let bare_names =
        namespace::bare_agent_names(siblings.iter().map(|s| (s.kind, s.name.as_str())));
    let path_siblings: Vec<namespace::PathSibling> =
        siblings.iter().map(CatalogItem::as_path_sibling).collect();
    // TOOL-16: render store paths with a leading `~` when the store is under
    // home, so a token expands to a value a Claude permission glob can match.
    let home = crate::settings::Env.home_dir();
    let ctx = namespace::PathCtx {
        store_root,
        home: home.as_deref(),
        prefix: &item.prefix,
        self_kind: item.kind,
        self_name: &item.name,
        siblings: &path_siblings,
    };
    // NS-57/TOOL-20: an `expand:`-listed non-markdown file renders path tokens
    // as an absolute store path (home = None), since it is program input read by
    // something that does not expand a leading `~` the way TOOL-16's markdown
    // form assumes.
    let ctx_abs = namespace::PathCtx { home: None, ..ctx };

    // DEP-6 NS-57: both lists are validated before staging touches a file, so a
    // bad entry aborts the staged install with the live copy untouched.
    validate_requires(item, siblings)?;
    validate_expand(root, item)?;

    let mut files = Vec::new();
    if root.is_dir() {
        collect_files(root, &mut files)?;
    } else {
        files.push(root.to_path_buf());
    }
    for file in files {
        // NS-53: all five token families expand only in a file the gate admits
        // -- a markdown one, a workflow's own `.js` (WF-25), or one the item
        // lists in `expand:` (NS-57). A token in any other file (a script,
        // data) is left exactly as written -- including one that would not
        // resolve, which retires the BadReference this loop used to raise for
        // it (NS-11/NS-12 are scoped accordingly).
        //
        // `namespace::item_expands_tokens` is that gate, and it is the same
        // one `review` and the dependency scan ask, so what install expands
        // and what they predict install expands cannot drift apart.
        //
        // A directory item (skill/tool) stages every file under its original
        // name, so `file` itself carries the right extension to check. A
        // single-file item (agent/rule/command/workflow) stages as a bare name
        // with no extension at all (matching its store form), so its
        // markdown-ness is read from the source path instead -- which the gate
        // does, given the staging `root`.
        //
        // spec: WF-25 -- and a workflow's own `.js` expands whatever its
        // extension, which is what makes the `{{ns:}}` in its `meta.name`
        // (WF-23) render as the name mind installed it under.
        let source_like: &Path = if root.is_dir() { &file } else { &item.path };
        let expands = namespace::expands_tokens(source_like, item.kind);
        // NS-57: a file listed in `expand:` is expanded like markdown even
        // though its extension is not, so a bundled script can reference a
        // sibling tool. Its relative path (under the staged dir) is what the
        // item's validated `expand:` list holds. Asked separately from
        // `expands` because the TOOL-20 path rendering below turns on the
        // difference between the two, not on the combined answer.
        let is_listed = namespace::item_lists_file(item, root, &file);
        if !namespace::item_expands_tokens(item, root, &file) {
            continue;
        }
        // Skip anything that is not valid UTF-8 text.
        let Ok(content) = crate::limits::read_text_capped(&file) else {
            continue;
        };
        if !content.contains("{{") {
            continue;
        }
        // TOOL-20: a listed non-markdown file renders path tokens absolute; a
        // markdown file keeps the TOOL-16 `~` form, and so does a workflow's
        // own `.js` (WF-26) -- it reaches here on its kind rather than on the
        // `expand:` list, so `expands` is true for it and the `~` branch is
        // the one it takes. A workflow never executes a path; its strings are
        // prompts, which is the reader the `~` form is for.
        let path_ctx = if is_listed && !expands {
            &ctx_abs
        } else {
            &ctx
        };
        let expanded = expand_content(&content, item, &names, &bare_names, path_ctx)
            .map_err(|e| in_file(e, item.locate(root, &file)))?;
        replace_staged(&file, &expanded).map_err(|e| MindError::io(&file, e))?;
    }
    Ok(())
}

/// Give the staged `file` new contents and its old mode. The staged copy has
/// the source file's mode, which may not let its owner write to it, so the file
/// is made again.
// spec: LIFE-75
fn replace_staged(file: &Path, contents: &str) -> std::io::Result<()> {
    let mode = std::fs::metadata(file)?.permissions();
    std::fs::remove_file(file)?;
    std::fs::write(file, contents)?;
    std::fs::set_permissions(file, mode)
}

/// A [`MindError::BadReference`] raised by `item`.
// spec: DSC-95 -- `MindError::BadReference`'s `#[error(...)]` Display
// interpolates `item`, `referent`, and `in_source` verbatim, with no sanitizing
// step of its own, so every field handed to it here is sanitized at
// construction. `item.key()` was already validated by `is_safe_item_name`
// (DSC-96), so `.display()` there is defense-in-depth only; `referent` and
// `in_source` are NOT pre-validated (an `{{ns:}}` token's inner text, or a
// `requires`/`expand` entry, or a source name read from an arbitrary directory),
// so each is run through `sanitize::strip_ansi` at its call site, BEFORE it is
// composed into a larger wrapper string (sanitize.rs's doc:
// compose-then-sanitize lets one field's dangling escape eat its neighbors).
fn bad_ref(item: &CatalogItem, referent: String, reason: crate::error::BadRefReason) -> MindError {
    MindError::BadReference {
        item: item.key().display(),
        referent,
        reason,
        in_source: crate::sanitize::strip_ansi(&item.source),
    }
}

/// `e` with the item it names replaced by `at`, which names the file too.
// spec: CLI-290
fn in_file(mut e: MindError, at: String) -> MindError {
    if let MindError::BadReference { item, .. } = &mut e {
        *item = at;
    }
    e
}

/// DEP-6: every `requires` entry must resolve to exactly one sibling.
fn validate_requires(item: &CatalogItem, siblings: &[CatalogItem]) -> Result<()> {
    // A `requires` entry that fails to resolve names the specific cause (DEP-7),
    // mirroring what `review` reports, so the install-time error is not the blunt
    // "does not match any item" for a ref that in fact crosses sources, is
    // malformed, or is merely ambiguous.
    let bad_requires = |entry: &str, reason| {
        // spec: DSC-95 -- sanitize the raw mind.toml `requires` entry before
        // composing it into the `"requires: {entry}"` wrapper.
        let entry = crate::sanitize::strip_ansi(entry);
        bad_ref(item, format!("requires: {entry}"), reason)
    };
    for entry in &item.requires {
        // spec: DEP-6 DEP-7
        use crate::error::BadRefReason::{AmbiguousKind, CrossSource, InvalidRef};
        let r =
            crate::resolve::parse_item_ref(entry).map_err(|_| bad_requires(entry, InvalidRef))?;
        // Source-qualified entries cross sources, which is forbidden (DEP-5).
        if r.source.is_some() {
            return Err(bad_requires(entry, CrossSource));
        }
        // Resolve against siblings by bare name, narrowing by kind (DEP-5).
        let matches: Vec<&CatalogItem> = siblings
            .iter()
            .filter(|s| s.name == r.name && r.kind.is_none_or(|k| s.kind == k))
            .collect();
        if matches.is_empty() {
            // A genuine typo/unknown item (DEP-6).
            return Err(bad_requires(entry, NoMatch));
        }
        if matches.len() > 1 && r.kind.is_none() {
            // A bare name matching several kinds without a qualifier (DEP-6).
            return Err(bad_requires(entry, AmbiguousKind));
        }
    }
    Ok(())
}

/// NS-57: every `expand:` entry must be a safe relative path (no absolute, no
/// `..`) naming a file the item ships. A bad one is a BadReference, so a typo is
/// caught loudly rather than left as an un-expanded literal.
fn validate_expand(root: &Path, item: &CatalogItem) -> Result<()> {
    // spec: DSC-95 -- sanitize the raw mind.toml `expand` entry before
    // composing it into the `"expand: {entry}"` wrapper (same rationale as
    // `bad_requires` above).
    let bad_expand = |entry: &str, reason| {
        let entry = crate::sanitize::strip_ansi(entry);
        bad_ref(item, format!("expand: {entry}"), reason)
    };
    for entry in &item.expand {
        // spec: NS-57
        use crate::error::BadRefReason::InvalidRef;
        let rel = Path::new(entry);
        let unsafe_path = rel.components().any(|c| {
            matches!(
                c,
                std::path::Component::ParentDir
                    | std::path::Component::RootDir
                    | std::path::Component::Prefix(_)
            )
        });
        if unsafe_path {
            return Err(bad_expand(entry, InvalidRef));
        }
        // Must name a real file within the staged item. A single-file item
        // (agent/rule) has no bundled files, so any entry is a miss.
        if !(root.is_dir() && root.join(rel).is_file()) {
            return Err(bad_expand(entry, NoMatch));
        }
    }
    Ok(())
}

/// Expand the `{{ns:}}` name tokens in one file's content, then its path tokens.
fn expand_content(
    content: &str,
    item: &CatalogItem,
    names: &std::collections::HashSet<String>,
    bare_names: &std::collections::HashSet<String>,
    path_ctx: &namespace::PathCtx,
) -> Result<String> {
    let expanded = namespace::expand(content, &item.prefix, names, bare_names).map_err(|name| {
        // spec: DSC-95 -- `name` is the raw `{{ns:name}}` inner text
        // (`namespace::expand` enforces no character class on it), so
        // sanitize it BEFORE composing the `{{ns:...}}` wrapper below.
        let name = crate::sanitize::strip_ansi(&name);
        bad_ref(item, format!("{{{{ns:{name}}}}}"), NoMatch)
    })?;
    let expanded = namespace::expand_paths(&expanded, path_ctx).map_err(|(referent, reason)| {
        // spec: DSC-95 -- `referent` arrives already composed by
        // `namespace::expand_paths`; sanitize the whole (single, final)
        // value here since nothing further is appended to it afterward.
        bad_ref(item, crate::sanitize::strip_ansi(&referent), reason)
    })?;
    Ok(expanded)
}

/// Run an item's build hook in its staging directory. Disclosed and prompted on
/// a TTY (two-way: run, or skip and install unbuilt); a non-TTY context skips it
/// (HOOK-72); `accepted` runs it unattended (HOOK-74). A non-zero exit
/// is a hard stop (HOOK-71) the caller rolls back.
pub(super) fn run_build_hook(
    item: &CatalogItem,
    build: &str,
    staging: &Path,
    commit: &str,
    accepted: bool,
    hook_env: &crate::hook::HookEnv,
) -> Result<()> {
    // spec: HOOK-72 HOOK-74
    let key = item.key();
    let site = crate::hook::log::Site {
        item: Some(key.as_str()),
        commit: Some(commit),
        replaced: &[],
    };
    // spec: HOOK-181 HOOK-185 -- the unified plan's answer, when it listed
    // this build hook.
    let planned = crate::hook::consent::answer_for(&crate::hook::consent::HookKey::item_hook(
        &item.source,
        &item.display_key(),
        "build",
        build,
    ));
    let run = if accepted {
        true
    } else if !crate::hook::is_tty() {
        // spec: CLI-217
        crate::render::note(format!(
            "note: skipped build hook for {} in a non-interactive context; its tooling is not built",
            item.display_key()
        ));
        false
    } else if let Some(
        answer @ (crate::hook::consent::Answer::RunAll | crate::hook::consent::Answer::SkipAll),
    ) = planned
    {
        answer == crate::hook::consent::Answer::RunAll
    } else {
        let disclosure = crate::hook::disclosure_text(
            &item.source,
            "(per-item build)",
            commit,
            &staging.to_string_lossy(),
            build,
            None,
            None, // no browse URL for per-item build hooks (HOOK-24: local path only)
        );
        matches!(
            crate::hook::prompt_choice_optional(&disclosure)?,
            crate::hook::OptionalChoice::Run
        )
    };
    if run {
        // A progress line, not an aside: it belongs on stdout in text mode, and
        // under `--json` the whole run's fd 1 already points at stderr
        // (main.rs's `json_stdout`), so it cannot reach the result document.
        // spec: CLI-217
        println!("running build hook for {}", item.display_key());
        crate::hook::run_hook(
            build,
            staging,
            &item.source,
            "build",
            "build",
            hook_env,
            site,
        )?;
    } else {
        if crate::hook::is_tty() && !accepted {
            // spec: CLI-217
            crate::render::note(format!(
                "note: skipped build hook for {}; its tooling is not built",
                item.display_key()
            ));
        }
        // spec: HOOK-160
        crate::hook::log::not_run(&item.source, site, "build", "build", build);
    }
    Ok(())
}

/// The working directory for an item lifecycle hook: the item's store path when
/// it is a directory (a skill or tool), else its parent (an agent/rule store is a
/// single file, so the kind directory is the working dir).
pub(super) fn hook_cwd(store: &Path) -> std::path::PathBuf {
    if store.is_dir() {
        store.to_path_buf()
    } else {
        store
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| store.to_path_buf())
    }
}

/// Where and for which item [`run_item_hook`] runs a hook.
#[derive(Clone, Copy)]
pub(super) struct ItemHookSite<'a> {
    /// Display-only (DSC-95): already sanitized, never compared or used as a path.
    pub display_key: &'a str,
    pub source: &'a str,
    pub store: &'a Path,
    pub commit: &'a str,
    pub hook_env: &'a crate::hook::HookEnv,
}

/// Run a per-item lifecycle hook (`event` is "install", HOOK-81, "update",
/// HOOK-120/125, or "uninstall", HOOK-82) in the item's store directory: the
/// final step of an install/update, or the step before a removal. Disclosed and
/// prompted two-way (run / skip) on a TTY; a non-TTY context skips it;
/// `accepted` runs it unattended (HOOK-83). A non-zero exit is a
/// `HookFailed` hard stop the caller acts on (install/update rolls back;
/// uninstall leaves the item installed).
///
/// Returns whether the hook actually RAN (`true`) or was skipped (`false`),
/// so an install-hook caller can record the outcome (HOOK-110).
///
/// `display_key` is display-only (DSC-95): it lands straight in a
/// `println!`/[`crate::render::note`] below, never in an identity comparison
/// or a filesystem path, so a caller MUST pass an already-sanitized value
/// (e.g. [`CatalogItem::display_key`]/[`InstalledItem::display_key`]), never a
/// raw item key.
///
/// `label` and `optional` are the hook's own [`crate::discovery::mindfile::ResolvedHook`]
/// fields (its declared `name`/`run`, HOOK-51, and its `optional` flag), routed
/// through `hook::hook_disclosure_text` so the disclosure names the hook and
/// its lifecycle event on dedicated `Hook:`/`Event:` lines (HOOK-51, HOOK-120)
/// instead of smuggling the event into the `Pin:` field.
pub(super) fn run_item_hook(
    hook: &crate::discovery::mindfile::ResolvedHook,
    event: &'static str,
    accepted: bool,
    at: &ItemHookSite<'_>,
) -> Result<bool> {
    let ItemHookSite {
        display_key,
        source,
        store,
        commit,
        hook_env,
    } = *at;
    let label = hook.label();
    let optional = hook.optional;
    let cmd = hook.run.as_str();
    // The noun for the side effect the hook applies, per event: install and
    // update both apply a side effect; uninstall runs cleanup.
    let effect = match event {
        "install" | "update" => "its side effect is not applied",
        _ => "its cleanup is not run",
    };
    let cwd = hook_cwd(store);
    // spec: HOOK-181 HOOK-185 -- the unified plan's answer, when it listed
    // this hook.
    let planned = crate::hook::consent::answer_for(&crate::hook::consent::HookKey::item_hook(
        source,
        display_key,
        event,
        cmd,
    ));
    let run = if accepted {
        true
    } else if !crate::hook::is_tty() {
        // spec: CLI-217
        crate::render::note(format!(
            "note: skipped {event} hook for {display_key} in a non-interactive context; {effect}"
        ));
        false
    } else if let Some(
        answer @ (crate::hook::consent::Answer::RunAll | crate::hook::consent::Answer::SkipAll),
    ) = planned
    {
        answer == crate::hook::consent::Answer::RunAll
    } else {
        // spec: HOOK-120, HOOK-51 -- name the hook and its own lifecycle event
        // on dedicated lines, mirroring the source-hook disclosure, rather than
        // folding the event into the `Pin:` field (which is documented as the
        // resolved branch/tag/ref, HOOK-20) or dropping the hook's `name`.
        let disclosure = crate::hook::hook_disclosure_text(&crate::hook::HookDisclosure {
            label,
            event,
            optional,
            identity: source,
            pin_desc: "(per-item)",
            commit,
            clone_path: &cwd.to_string_lossy(),
            command: cmd,
            declared_override: None,
            // no browse URL for per-item lifecycle hooks (HOOK-24: local path only)
            browse_url: None,
        });
        matches!(
            crate::hook::prompt_choice_optional(&disclosure)?,
            crate::hook::OptionalChoice::Run
        )
    };
    // The frame and the record are headed with the event, as the frame always
    // was for an item hook (`HookFailed.label`).
    let site = crate::hook::log::Site {
        item: Some(display_key),
        commit: Some(commit),
        replaced: &[],
    };
    if run {
        // Same as the build-hook line above: a progress line on stdout in text
        // mode, unreachable from `--json` stdout by the process-wide redirect.
        // spec: CLI-217
        println!("running {event} hook for {display_key}");
        crate::hook::run_hook(cmd, &cwd, source, event, event, hook_env, site)?;
    } else {
        if crate::hook::is_tty() && !accepted {
            // spec: CLI-217
            crate::render::note(format!(
                "note: skipped {event} hook for {display_key}; {effect}"
            ));
        }
        // spec: HOOK-160
        crate::hook::log::not_run(source, site, event, event, cmd);
    }
    Ok(run)
}

/// Run one batch of an item's lifecycle hooks (HOOK-81, HOOK-86) as the final
/// step of installing it, in declaration order. Despite the name, `hooks` need
/// not all be install-event hooks: the callers in `commands/`
/// (`install_item`) and `commands/hooks_run.rs` (`hooks run`) also pass an item's
/// update-event batch here on `upgrade` (HOOK-120/125), since an update batch
/// is disclosed, prompted, and recorded exactly like an install one, just
/// under its own `Event:` line (HOOK-51, HOOK-120). Each entry is disclosed,
/// prompted, and fails exactly as the scalar shorthand does (HOOK-86): a
/// non-zero exit aborts the loop and the caller rolls the install back. An
/// empty list is a no-op.
///
/// Returns one [`crate::source::RecordedHook`] per hook offered, in the same
/// order, so the caller can persist the outcome on the item's manifest record
/// (HOOK-110): `ran_at = Some(commit)` for a hook that ran, `ran_at = None` for
/// one that was offered but skipped (mirrors the source-level mechanism,
/// HOOK-55). A hook whose failure aborts the loop is not represented in the
/// returned vec (its error propagates instead and the caller rolls the whole
/// install back, so there is nothing to record).
///
/// This is the entry point used by the `learn`/`upgrade` install path
/// (`commands::install_item`), where a hook failure rolls the whole
/// just-installed item back (HOOK-86): there is no manifest entry left to
/// attach a partial record to, so discarding the partial vec on error is
/// correct here. A caller that instead runs hooks against an item that stays
/// installed regardless of the outcome (`hooks run`, HOOK-102) needs the
/// hooks recorded before the failure too; see
/// [`run_item_install_hooks_partial`] for that shape.
pub fn run_item_install_hooks(
    item: &CatalogItem,
    hooks: &[&crate::discovery::mindfile::ResolvedHook],
    store: &Path,
    commit: &str,
    accept: crate::hook::Accept,
    hook_env: &crate::hook::HookEnv,
) -> Result<Vec<crate::source::RecordedHook>> {
    let mut recorded = Vec::with_capacity(hooks.len());
    run_item_install_hooks_recording(item, hooks, store, commit, accept, hook_env, &mut recorded)?;
    Ok(recorded)
}

/// Same hook batch as [`run_item_install_hooks`] (install- or update-event,
/// per that function's doc), but for a caller whose item is already installed
/// and stays installed regardless of the batch's outcome (`hooks run`,
/// HOOK-102). Returns the hooks recorded before an abort
/// alongside the error, mirroring `run_source_hooks`'s "save whatever was
/// recorded so far before propagating the error" (HOOK-53): the caller can
/// persist the partial vec to the manifest before returning the error, so a
/// hook that already ran its side effect is not offered again on retry
/// (HOOK-110).
pub fn run_item_install_hooks_partial(
    item: &CatalogItem,
    hooks: &[&crate::discovery::mindfile::ResolvedHook],
    store: &Path,
    commit: &str,
    accept: crate::hook::Accept,
    hook_env: &crate::hook::HookEnv,
) -> (Vec<crate::source::RecordedHook>, Result<()>) {
    let mut recorded = Vec::with_capacity(hooks.len());
    let result = run_item_install_hooks_recording(
        item,
        hooks,
        store,
        commit,
        accept,
        hook_env,
        &mut recorded,
    );
    (recorded, result)
}

/// Shared loop backing [`run_item_install_hooks`] and
/// [`run_item_install_hooks_partial`] (install- or update-event batch, per
/// their docs): runs each hook in order, pushing its outcome onto `recorded`
/// as it goes (not only on overall success), so a caller holding a `&mut`
/// into `recorded` sees every hook that ran or was offered before an abort
/// even though this function returns early via `?`.
pub(super) fn run_item_install_hooks_recording(
    item: &CatalogItem,
    hooks: &[&crate::discovery::mindfile::ResolvedHook],
    store: &Path,
    commit: &str,
    accept: crate::hook::Accept,
    hook_env: &crate::hook::HookEnv,
    recorded: &mut Vec<crate::source::RecordedHook>,
) -> Result<()> {
    let display_key = item.display_key();
    let at = ItemHookSite {
        display_key: &display_key,
        source: &item.source,
        store,
        commit,
        hook_env,
    };
    for hook in hooks {
        // spec: HOOK-120, HOOK-51 -- the disclosure and every note name the
        // hook's own event and label, so an update hook is never announced as
        // an install one, and a named hook is never shown anonymously.
        let ran = run_item_hook(hook, hook.event.as_str(), accept.event(hook.event), &at)?;
        recorded.push(crate::source::RecordedHook {
            command: hook.run.clone(),
            ran_at: if ran { Some(commit.to_string()) } else { None },
        });
    }
    Ok(())
}

/// Run an item's uninstall hooks (HOOK-82, HOOK-86) before its store copy and
/// links go, in declaration order. A non-zero exit aborts the loop and the caller
/// leaves the item installed. An empty list is a no-op.
pub fn run_item_uninstall_hooks(
    item: &InstalledItem,
    hooks: &[&crate::discovery::mindfile::ResolvedHook],
    store: &Path,
    commit: &str,
    accept: crate::hook::Accept,
    hook_env: &crate::hook::HookEnv,
) -> Result<()> {
    let display_key = item.display_key();
    let at = ItemHookSite {
        display_key: &display_key,
        source: &item.source,
        store,
        commit,
        hook_env,
    };
    for hook in hooks {
        run_item_hook(hook, "uninstall", accept.uninstall, &at)?;
    }
    Ok(())
}
