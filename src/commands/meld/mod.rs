//! `mind meld`, nested and curated sources, and source namespaces.

use std::collections::HashSet;

use super::hooks::DEFERRED_MELD_HOOKS;
use crate::discovery::mindfile::{AuthFailureAction, MindToml};
use crate::discovery::{catalog, plugin_manifest};
use crate::error::{MindError, Result};
use crate::git;
use crate::kind::ItemKind;
use crate::manifest::Manifest;
use crate::paths::Paths;
use crate::policy::Policy;
use crate::sanitize::{strip_ansi, strip_ansi_lines};
use crate::source::{HookOrigin, Pin, RecordedEvent, Registry, parse_spec, parse_spec_quiet};

use super::auto_update::{
    AutoUpdateGrant, ask_auto_update, grant_auto_update, parse_auto_update_grant,
};
use super::collisions::warn_link_conflicts;
use super::homes::{clone_dir_checked, move_to_home, relocate_clone};
use super::hooks::{
    DeferredMeldHooks, HookOutcome, InstallHookRun, MeldPlanScope, curated_source_hooks,
    defers_meld_hooks, meld_aborted, meld_hook_env, record_source_hook_entry, run_install_hooks,
};
use super::learn::{
    Clobber, InstallFlow, apply_local_scope, install_source_items, install_source_items_matching,
    install_source_items_subset, learn_preview, meld_can_ask, note_learn_ignores_recursive,
    set_lobe, validate_learn_patterns,
};
use super::link::{is_item_link_spec, note_ignored_link_ref, parse_link_kind};
use super::pin::{
    PinRequest, default_version_pin, filled_version_pin, fit_min_mind_version, honor_full_history,
    no_matching_release, parse_pin_flag, repin_source, resolve_checkout_pin, resolve_link_ref,
    resolve_version,
};
use super::profiles::{
    MeldProfiles, ProfileInstall, curated_install_item_patterns, curated_profile_selection,
    install_source_profiles, meld_uses_profiles, remeld_profile_selection,
    source_profile_leftovers,
};
use super::shared::{
    MeldSummary, MutationResult, SkippedEntry, ask_plan, confirm, hint_policy_path, json_mode,
    print_json, prompt_line, scan_one, short, single, source_error_json,
    unresolvable_managed_local_entry,
};
use super::warnings::{warn_forged_namespaces, warn_unguarded_references};

mod acquire;
mod curated;
mod diagnostics;
mod install;
mod nested;
mod remeld;
mod scan;
mod status;
mod verb;

pub(super) use acquire::check_policy;
use acquire::*;
pub(crate) use curated::*;
pub(super) use diagnostics::*;
use install::*;
use nested::register_and_walk;
pub(crate) use nested::unoffered_install_items;
pub(super) use nested::{ListedMeld, meld_listed};
pub use remeld::*;
use scan::*;
pub use status::*;
pub use verb::*;

/// `mind meld <repo> [--namespace <prefix>] [--root <dir>] [--pin <spec>]`
/// — register and clone a source.
///
/// If the source's `mind.toml` lists nested `[discover].sources`, each is melded
/// too (recursively), so a repo can act as a curated super-source. Nested
/// sources are skipped if already registered, and cycles are guarded by URL.
///
/// Returns a `MeldSummary` with the data needed for the caller to emit a combined
/// JSON object (CLI-156): the dispatcher folds the post-meld install outcome into
/// ONE JSON result rather than letting each step emit separately.
pub fn meld(paths: &Paths, repo: &str, opts: MeldOptions) -> Result<MeldSummary> {
    meld_with_profiles(paths, repo, opts, &mut MeldProfiles::None, false, false)
}

/// The consumer's choices for one `meld`; the default is a plain meld with no
/// overrides.
#[derive(Default)]
pub struct MeldOptions {
    pub alias: Option<String>,
    /// The consumer `--root` override (empty => no override).
    pub roots: Vec<String>,
    pub add_roots: Vec<String>,
    pub flat_skills: bool,
    pub pin: PinRequest,
    pub install_hook: Option<String>,
    pub accept: crate::hook::Accept,
    /// The consumer's `--kind` for a file link (CLI-239).
    pub item_kind: Option<ItemKind>,
}

/// [`meld`] followed by a consumer profile install (HOOK-142): `profiles`
/// resolves the selection before the source's install hooks run.
/// `accept_newer_mind` is `meld --yes`: meld a source whose
/// `min-mind-version` this binary does not meet without asking (DSC-116).
pub(crate) fn meld_with_profiles(
    paths: &Paths,
    repo: &str,
    opts: MeldOptions,
    profiles: &mut MeldProfiles<'_>,
    accept_newer_mind: bool,
    full_history: bool,
) -> Result<MeldSummary> {
    let MeldOptions {
        alias,
        roots,
        add_roots,
        flat_skills,
        pin,
        install_hook,
        accept,
        item_kind,
    } = opts;
    // spec: HOME-3 -- a meld into another home scaffolds that home only.
    match crate::paths::meld_home().home {
        Some(home) => crate::paths::mkdir_p(&home)?,
        None => paths.ensure_layout()?,
    }
    // POL-3: the managed policy is authoritative over user intent. Load it once
    // (Err = invalid policy, fail closed via `?`; None = unmanaged, inert).
    let policy = paths.settings().policy()?;
    // CLI-19: prefer SSH for remotes when the user's config asks for it.
    let prefer_ssh = paths.settings().config()?.ssh;
    let mut registry = Registry::load(paths)?;
    let registered: HashSet<String> = registry.sources.iter().map(|s| s.name.clone()).collect();
    let mut visited = HashSet::new();
    // spec: STO-58 -- the reported identity includes the consumer alias, so the
    // deferred JSON install and the caller's post-meld steps target this instance.
    // spec: CLI-216 -- an identity-only parse: `meld_recursive` below performs
    // the parse that really decides which reading gets cloned, and that one
    // carries the CLI-215 note.
    let source_name = instance_name(paths, &registry, repo, alias.as_deref())
        .unwrap_or_else(|_| repo.to_string());
    let mut meld_skipped: Vec<SkippedEntry> = Vec::new();
    // A top-level meld has no curator or curator configuration, and does not
    // yet thread --yes (non-TTY always fires NS-45).
    let melded = meld_recursive(
        &mut MeldState {
            paths,
            registry: &mut registry,
            visited: &mut visited,
            policy: policy.as_ref(),
            accept,
            prefer_ssh,
            skipped: &mut meld_skipped,
            accept_newer_mind,
        },
        MeldRequest {
            alias,
            roots,
            add_roots,
            flat_skills,
            consumer_pin: pin,
            top_level: true,
            install_hook,
            item_kind,    // spec: CLI-239 -- the consumer's `--kind` for a file link
            full_history, // spec: DSC-121 -- the named source only, not what it curates
            ..MeldRequest::new(repo, profiles)
        },
    );
    let added = match melded {
        Ok(added) => added,
        Err(e) => {
            // spec: CLI-296 -- a failed walk registers none of the sources it
            // had already cloned.
            for source in registry.sources {
                if !registered.contains(&source.name) {
                    remove_clone(paths, source);
                }
            }
            return Err(e);
        }
    };
    registry.save(paths)?;
    // JSON emission is deferred to the dispatcher (main.rs) so the install
    // outcome can be folded into ONE object (CLI-156). Human output is still
    // printed here because it is unrelated to the install step.
    let out = crate::render::ctx();
    if !out.json && added > 1 {
        println!("melded {added} source(s)");
    }
    Ok(MeldSummary {
        source_name,
        added,
        skipped: meld_skipped,
    })
}

/// DSC-56: after melding a source that lists other sources, point the user at
/// `mind probe` to browse what is now available. Silent under `--json`.
pub fn maybe_probe_hint(paths: &Paths, source_name: &str) -> Result<()> {
    let out = crate::render::ctx();
    if out.json {
        return Ok(());
    }
    let registry = Registry::load(paths)?;
    let Some(source) = registry.find(source_name) else {
        return Ok(());
    };
    if listed_sources(paths, source)?
        .iter()
        .any(|listed| listed.source().is_ok())
    {
        println!(
            "note: this source curates other sources; run `mind probe` to browse and search what is available"
        );
    }
    Ok(())
}

/// Stamp a record's provenance after [`record_install_hook`] created it, for a
/// hook that did not come from the source's own manifest (HOOK-56, HOOK-127).
/// A no-op for an ordinary declared hook.
pub(super) fn stamp_origin(
    source: &mut crate::source::Source,
    hook: &crate::discovery::mindfile::ResolvedHook,
    event: RecordedEvent,
    origin: Option<HookOrigin>,
) {
    if origin.is_none() {
        return;
    }
    record_source_hook_entry(source, hook, event, None, origin, false);
}

/// Curator-supplied configuration for a nested source, lifted from a parent
/// super-source's `[discover].sources` entry (DSC-59). Resolved by the parent
/// before recursing; the pin is always applied (DSC-65, authoritative); roots,
/// add-roots, flat-skills, and hooks are gated (DSC-60): applied only while
/// the nested source's own `mind.toml`, if any, declares no discovery or hooks
/// ([`crate::discovery::mindfile::MindToml::gates_curated_config`]).
#[derive(Default)]
pub(crate) struct CuratedConfig {
    /// The curator's `mind-home` for this entry (HOME-10). Not gated: it picks
    /// the home like `meld --home` does, before the clone.
    pub(super) mind_home: Option<String>,
    /// The curator pin directive (follow-branch, pin-tag, or pin-ref), if set.
    /// Authoritative: applied whether or not the nested source has a mind.toml
    /// (DSC-65). NOT included in the DSC-60 gating/warning.
    pub(super) pin: Option<Pin>,
    /// The curator `roots`, if set (an explicit empty list is preserved).
    /// Gated by DSC-60.
    pub(super) roots: Option<Vec<String>>,
    /// The curator `add-roots` (DSC-88), if set. Gated by DSC-60/DSC-88, same
    /// as `roots` -- an authoritative nested manifest is an export-control
    /// decision (DSC-60) and a curator's `add-roots` must not bypass it.
    pub(super) add_roots: Option<Vec<String>>,
    /// The curator `flat-skills` (DSC-77). Gated by DSC-60.
    pub(super) flat_skills: bool,
    /// The curator `[[discover.sources.hooks]]`, resolved in declaration order.
    /// Gated by DSC-60.
    pub(super) hooks: Vec<crate::discovery::mindfile::ResolvedHook>,
}

impl CuratedConfig {
    /// Whether any DSC-60-GATED values (roots, add-roots, or hooks) are
    /// present, so the "ignored" warning is warranted when the nested source
    /// has its own `mind.toml`. The pin is NOT gated (DSC-65) and does NOT
    /// participate.
    fn has_gated_values(&self) -> bool {
        self.roots.is_some()
            || self.add_roots.is_some()
            || self.flat_skills
            || !self.hooks.is_empty()
    }
}

/// Lift a `[discover].sources` entry's curator-supplied configuration (DSC-59)
/// into the shape `meld_recursive` applies.
///
/// One definition for all three readers of a curator's list: the nested loop in
/// `meld_recursive`, `sync`'s DSC-57 re-walk, and `curate`'s plan (curate.md
/// CUR-3). Without it, a key added to the entry shape has to be threaded into
/// each site by hand, and a site that forgets it silently drops the curator's
/// directive.
///
/// spec: DSC-88 -- `add-roots` is GATED (DSC-60), same as roots/flat-skills/
/// hooks: it must not bypass a nested source's authoritative export list
/// (DSC-3). Routed through `CuratedConfig` (not the consumer `--add-root`
/// slot) so `meld_recursive` applies it only while the DSC-60 gate is open.
pub(crate) fn curated_config_for(
    entry: &crate::discovery::mindfile::NestedSource,
    toml_path: &std::path::Path,
) -> Result<CuratedConfig> {
    Ok(CuratedConfig {
        mind_home: entry.mind_home.clone(),
        pin: entry.pin_directive(toml_path)?,
        roots: entry.roots.clone(),
        add_roots: entry.add_roots.clone(),
        flat_skills: entry.flat_skills,
        hooks: entry.resolved_hooks(toml_path)?,
    })
}

/// State shared by every frame of one [`meld_recursive`] walk: the registry
/// being built, the cycle guard, the skipped-entry report, and the settings
/// every nested source inherits from the meld that started the walk.
pub(crate) struct MeldState<'a> {
    pub(crate) paths: &'a Paths,
    pub(crate) registry: &'a mut Registry,
    /// Cycle guard keyed on `identity|url` (LNK-4).
    pub(crate) visited: &'a mut HashSet<String>,
    pub(crate) policy: Option<&'a Policy>,
    pub(crate) accept: crate::hook::Accept,
    /// CLI-19: rewrite https remotes to SSH.
    pub(crate) prefer_ssh: bool,
    /// Nested entries skipped with a reason (DSC-79).
    pub(crate) skipped: &'a mut Vec<SkippedEntry>,
    /// The consumer's `meld --yes` answer to the DSC-116 question, carried to
    /// the sources this meld curates.
    pub(crate) accept_newer_mind: bool,
}

/// One source for [`meld_recursive`] to meld. [`MeldRequest::new`] gives the
/// defaults of a nested meld (no consumer overrides, not top-level); a caller
/// sets only the fields it supplies.
pub(crate) struct MeldRequest<'a, 'p> {
    pub(crate) repo: &'a str,
    pub(crate) alias: Option<String>,
    /// The consumer `--root` override (empty => no override).
    pub(crate) roots: Vec<String>,
    pub(crate) add_roots: Vec<String>,
    pub(crate) flat_skills: bool,
    /// The caller-supplied pin (CLI flags, or none for a nested source).
    pub(crate) consumer_pin: PinRequest,
    /// The user's own meld (errors on a duplicate) rather than a curated
    /// nested meld (skips a duplicate).
    pub(crate) top_level: bool,
    pub(crate) install_hook: Option<String>,
    /// Mirrors the CLI `--yes` flag (NS-45): forces non-interactive mode (the
    /// NS-43 collision prompt is skipped and hard-errors instead).
    pub(crate) yes: bool,
    /// The curator-supplied configuration from a parent super-source's
    /// `[discover].sources` entry (DSC-59): a pin, scan roots, and lifecycle
    /// hooks. The gated ones apply only while the nested source's `mind.toml`
    /// declares no discovery or hooks (DSC-60); otherwise they are ignored
    /// with a warning.
    pub(crate) curated: Option<CuratedConfig>,
    /// The consumer's or curator's explicit kind for a file link (CLI-239, DSC-100).
    pub(crate) item_kind: Option<ItemKind>,
    /// The curator whose list registered this source (STO-82).
    pub(crate) curated_by: Option<String>,
    /// The marketplace entry this source is melded for (MKT-7), which places
    /// and describes it.
    pub(crate) plugin: Option<&'a plugin_manifest::MarketplaceEntry>,
    pub(crate) profiles: &'a mut MeldProfiles<'p>,
    /// `--full-history` (DSC-121): the named source only, never what it curates.
    pub(crate) full_history: bool,
}

impl<'a, 'p> MeldRequest<'a, 'p> {
    pub(crate) fn new(repo: &'a str, profiles: &'a mut MeldProfiles<'p>) -> Self {
        MeldRequest {
            repo,
            alias: None,
            roots: vec![],
            add_roots: vec![],
            flat_skills: false,
            consumer_pin: PinRequest::None,
            top_level: false,
            install_hook: None,
            yes: false,
            curated: None,
            item_kind: None,
            curated_by: None,
            plugin: None,
            profiles,
            full_history: false,
        }
    }
}

/// The source a curator's entry for `repo` under `alias` registers. `None` when
/// it does not parse.
pub(crate) fn curated_source(repo: &str, alias: Option<String>) -> Option<crate::source::Source> {
    let mut source = parse_spec_quiet(repo).ok()?;
    source.apply_alias(alias);
    Some(source)
}

/// Meld one source and then its nested sources. Returns how many sources were
/// newly added to the registry.
pub(crate) fn meld_recursive(st: &mut MeldState<'_>, req: MeldRequest<'_, '_>) -> Result<usize> {
    meld_with_direct_sources(st, req, &HashSet::new())
}

fn meld_with_direct_sources(
    st: &mut MeldState<'_>,
    req: MeldRequest<'_, '_>,
    direct_sources: &HashSet<String>,
) -> Result<usize> {
    let accept = st.accept;
    let MeldRequest {
        repo,
        alias,
        roots,
        add_roots,
        flat_skills,
        consumer_pin,
        top_level,
        install_hook,
        yes,
        curated,
        item_kind,
        curated_by,
        plugin,
        profiles,
        full_history,
    } = req;
    let Some(mut acquired) = acquire(
        st,
        Acquire {
            repo,
            alias,
            item_kind,
            curated_by,
            plugin,
            full_history,
            top_level,
            curated,
            consumer_pin,
        },
    )?
    else {
        return Ok(0);
    };
    let refused = acquired.source.clone();
    let prepared = scan_and_report(
        st,
        &mut acquired,
        Overrides {
            roots,
            add_roots,
            flat_skills,
            top_level,
            yes,
        },
        plugin,
    )
    .and_then(|is_authoritative| {
        let gate = crate::hook::Gate::of(st.policy, st.registry, &acquired.source);
        let proceed = run_hooks_and_describe(
            &mut acquired,
            profiles,
            install_hook,
            accept,
            gate,
            top_level,
            plugin,
        )?;
        Ok(proceed.then_some(is_authoritative))
    });
    if !matches!(prepared, Ok(Some(_))) {
        remove_clone(st.paths, refused);
    }
    let Some(is_authoritative) = prepared? else {
        return Ok(0);
    };
    register_and_walk(st, acquired, direct_sources, top_level, is_authoritative)
}

/// The registry identity for a repo spec under a consumer alias (STO-58):
/// `host/owner/repo[#path]` plus a trailing `@<alias>`. This is the key
/// `is_melded`/`remeld` look up, so `--namespace <prefix>` selects (or creates) the
/// `host/owner/repo@<prefix>` instance rather than the bare repo. `Some("")`
/// (the `--namespace ''` no-prefix override) resolves to the bare identity, so it names
/// the same instance as `None`. A registered instance is named as it is registered,
/// whatever the letter case of `repo`, and another as `meld` would register it
/// (STO-105).
pub(super) fn instance_name(
    paths: &Paths,
    registry: &Registry,
    repo: &str,
    alias: Option<&str>,
) -> Result<String> {
    // spec: CLI-216 -- naming an instance answers a question ("which instance
    // does this spec select?"); it never clones. `meld_recursive`'s parse is the
    // one that decides a reading, and it carries the CLI-215 note. Without this,
    // the dispatcher's two identity calls (`instance_name` for the post-meld
    // steps and `is_melded` for the routing) printed the note twice more.
    let mut source = parse_spec_quiet(repo)?;
    source.apply_alias(alias.map(str::to_string));
    take_recorded_spelling(paths, registry, &mut source)?;
    Ok(registry.as_registered(source).name)
}

/// Give a source that is not registered the letter case its records have it in:
/// items kept when it was unmelded, and the sources it curated. They are matched
/// to it by name. A spelling the managed policy refuses is not taken over one it
/// allows.
// spec: STO-105
pub(super) fn take_recorded_spelling(
    paths: &Paths,
    registry: &Registry,
    source: &mut crate::source::Source,
) -> Result<()> {
    if source.is_local() || registry.find_same(source).is_some() {
        return Ok(());
    }
    let manifest = Manifest::load(paths)?;
    let kept = manifest.items.values().map(|item| item.source.as_str());
    let curators = registry
        .sources
        .iter()
        .filter_map(|s| s.curated_by.as_deref());
    let recorded: Vec<&str> = kept
        .chain(curators)
        .filter(|name| source.is_named(name))
        .collect();
    if let Some(name) = recorded.first()
        && !recorded.contains(&source.name.as_str())
    {
        let policy = paths.settings().policy()?;
        let admitted = |s: &crate::source::Source| {
            policy.as_ref().is_none_or(|p| p.admits(&s.base_identity()))
        };
        let mut respelled = source.clone();
        respelled.respell(name);
        if admitted(&respelled) || !admitted(source) {
            *source = respelled;
        }
    }
    Ok(())
}

/// True when the repo spec, under the given consumer alias, resolves to an
/// already-registered source instance (STO-58).
pub fn is_melded(paths: &Paths, repo: &str, alias: Option<&str>) -> Result<bool> {
    let registry = Registry::load(paths)?;
    let name = instance_name(paths, &registry, repo, alias)?;
    Ok(registry.find(&name).is_some())
}

/// The DSC-121 note for `--full-history` on a linked local source.
fn full_history_linked_note(name: &str) -> String {
    format!(
        "note: {} is your own working tree, so --full-history does not apply",
        strip_ansi(name)
    )
}

/// `meld --full-history` on an already-melded source (DSC-121): record the
/// setting and deepen the existing clone now, before the re-meld's hook and
/// install passes run. A linked local source is the user's own working tree,
/// which `mind` never fetches into, so it is left alone with a note.
// spec: DSC-121
fn enable_full_history(paths: &Paths, name: &str) -> Result<()> {
    let mut registry = Registry::load(paths)?;
    let Some(source) = registry.sources.iter_mut().find(|s| s.name == name) else {
        return Ok(());
    };
    if source.is_linked() {
        eprintln!("{}", full_history_linked_note(&source.name));
        return Ok(());
    }
    let dir = clone_dir_checked(paths, source)?;
    git::deepen(&source.url, &dir)?;
    if !source.full_history {
        source.full_history = true;
        registry.save(paths)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
