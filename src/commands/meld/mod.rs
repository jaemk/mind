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
use crate::sanitize::strip_ansi;
use crate::source::{
    HookOrigin, ManifestOrigin, Pin, RecordedEvent, Registry, parse_spec, parse_spec_quiet,
};

use super::auto_update::{apply_auto_update_grant, parse_auto_update_grant};
use super::homes::{clone_dir_checked, move_to_home, relocate_clone};
use super::hooks::{
    DeferredMeldHooks, HookOutcome, MeldPlanScope, defers_meld_hooks, meld_aborted, meld_hook_env,
    record_source_hook_entry, run_install_hooks,
};
use super::learn::{
    Clobber, InstallFlow, apply_local_scope, install_source_items, install_source_items_matching,
    install_source_items_subset, learn_preview, note_learn_ignores_recursive, set_lobe,
    validate_learn_patterns,
};
use super::link::{is_item_link_spec, parse_link_kind};
use super::pin::{
    PinRequest, default_version_pin, filled_version_pin, fit_min_mind_version, honor_full_history,
    no_matching_release, parse_pin_flags, repin_source, resolve_checkout_pin, resolve_version,
};
use super::profiles::{
    MeldProfiles, ProfileInstall, curated_install_item_patterns, curated_profile_selection,
    install_source_profiles, meld_uses_profiles, remeld_profile_selection,
    source_profile_leftovers,
};
use super::shared::{
    MeldSummary, MutationResult, SkippedEntry, ask_plan, confirm, json_mode, print_json,
    prompt_line, scan_one, short, single, unresolvable_managed_local_entry,
};
use super::warnings::{warn_agent_collisions, warn_forged_namespaces, warn_unguarded_references};

mod curated;
mod diagnostics;
mod remeld;
mod status;
mod verb;

pub(crate) use curated::*;
pub(super) use diagnostics::*;
pub use remeld::*;
pub use status::*;
pub use verb::*;

/// `mind meld <repo> [--as <prefix>] [--root <dir>] [--follow-branch|--pin-tag|--pin-ref]`
/// — register and clone a source.
///
/// If the source's `mind.toml` lists nested `[discover].sources`, each is melded
/// too (recursively), so a repo can act as a curated super-source. Nested
/// sources are skipped if already registered, and cycles are guarded by URL.
///
/// Returns a `MeldSummary` with the data needed for the caller to emit a combined
/// JSON object (CLI-156): the dispatcher folds the post-meld install outcome into
/// ONE JSON result rather than letting each step emit separately.
#[allow(clippy::too_many_arguments)]
pub fn meld(
    paths: &Paths,
    repo: &str,
    alias: Option<String>,
    roots: Vec<String>,
    add_roots: Vec<String>,
    flat_skills: bool,
    pin: PinRequest,
    install_hook: Option<String>,
    accept: crate::hook::Accept,
    item_kind: Option<ItemKind>,
) -> Result<MeldSummary> {
    meld_with_profiles(
        paths,
        repo,
        alias,
        roots,
        add_roots,
        flat_skills,
        pin,
        install_hook,
        accept,
        item_kind,
        &mut MeldProfiles::None,
        false,
        false,
    )
}

/// [`meld`] followed by a consumer profile install (HOOK-142): `profiles`
/// resolves the selection before the source's install hooks run.
/// `accept_newer_mind` is `meld --yes`: meld a source whose
/// `min-mind-version` this binary does not meet without asking (DSC-116).
#[allow(clippy::too_many_arguments)]
pub(crate) fn meld_with_profiles(
    paths: &Paths,
    repo: &str,
    alias: Option<String>,
    roots: Vec<String>,
    add_roots: Vec<String>,
    flat_skills: bool,
    pin: PinRequest,
    install_hook: Option<String>,
    accept: crate::hook::Accept,
    item_kind: Option<ItemKind>,
    profiles: &mut MeldProfiles<'_>,
    accept_newer_mind: bool,
    full_history: bool,
) -> Result<MeldSummary> {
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
    let mut visited = HashSet::new();
    // spec: STO-58 -- the reported identity includes the consumer alias, so the
    // deferred JSON install and the caller's post-meld steps target this instance.
    // spec: CLI-216 -- an identity-only parse: `meld_recursive` below performs
    // the parse that really decides which reading gets cloned, and that one
    // carries the CLI-215 note.
    let source_name = parse_spec_quiet(repo)
        .map(|mut s| {
            s.apply_alias(alias.clone());
            s.name
        })
        .unwrap_or_else(|_| repo.to_string());
    let mut meld_skipped: Vec<SkippedEntry> = Vec::new();
    // A top-level meld has no curator or curator configuration, and does not
    // yet thread --yes (non-TTY always fires NS-45).
    let added = meld_recursive(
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
    )?;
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

/// DSC-56: after melding a source that curates other sources (`[discover].sources`),
/// point the user at `mind probe` to browse what is now available. No-op for a
/// source with no nested sources, and silent under `--json`.
pub fn maybe_probe_hint(paths: &Paths, source_name: &str) -> Result<()> {
    let out = crate::render::ctx();
    if out.json {
        return Ok(());
    }
    let registry = Registry::load(paths)?;
    let Some(source) = registry.find(source_name) else {
        return Ok(());
    };
    // spec: LNK-8 -- an item-link instance adopts no curator layer, so the
    // browse hint would be misleading.
    if source.item_path.is_some() {
        return Ok(());
    }
    let clone_dir = source.clone_dir(paths);
    let curates = MindToml::load(&clone_dir)?
        .and_then(|m| m.discover)
        .is_some_and(|d| !d.sources.is_empty());
    // MKT-7: a marketplace source is also a curated super-source; fire the
    // probe hint so the user knows to browse what became available.
    let has_marketplace = plugin_manifest::find_marketplace_manifest(&clone_dir).is_some();
    if curates || has_marketplace {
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
            profiles,
            full_history: false,
        }
    }
}

fn curated_identity(repo: &str, alias: Option<String>) -> Option<String> {
    let mut source = parse_spec_quiet(repo).ok()?;
    source.apply_alias(alias);
    Some(source.name)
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
    let paths = st.paths;
    let policy = st.policy;
    let accept = st.accept;
    let prefer_ssh = st.prefer_ssh;
    let accept_newer_mind = st.accept_newer_mind;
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
        profiles,
        full_history,
    } = req;
    let out = crate::render::ctx();
    let mut source = parse_spec(repo)?;
    // spec: DSC-121 -- the consumer's `--full-history`, honored at the clone
    // below and by every later sync.
    source.full_history = full_history;
    // spec: DSC-100 -- a `kind` on an entry whose `source` is not an item link
    // is a mismatch, caught before any clone: `kind` only ever describes a
    // file link's item. The CLI's own `--kind` cannot reach here with a
    // non-link spec (`parse_link_kind` already refused it as `BadKindFlag`);
    // this is what closes the same gap for a curator's `kind =`, which has no
    // such upfront check of its own.
    if let Some(kind) = item_kind
        && source.item_path.is_none()
    {
        return Err(MindError::LinkKindMismatch {
            source_name: source.name.clone(),
            path: repo.to_string(),
            kind: kind.as_str().to_string(),
            reason: "the source is not an item link; `kind` only applies to a deep \
                     tree/blob URL entry"
                .to_string(),
        });
    }
    // spec: LNK-22 CLI-239 DSC-100 -- the consumer's (or curator's) explicit
    // kind for a file link, recorded on the instance and read by every later
    // scan. Applied before the catalog scan below, which resolves the kind.
    source.item_kind = item_kind;
    // spec: STO-82 -- provenance: which curator's list this registration came
    // from. Recorded unconditionally (it is not curator CONFIGURATION, so the
    // DSC-60 gate that gags roots/hooks/flat-skills does not apply to it), and
    // read back by `curate` to tell an unlisted source from a directly melded
    // one (curate.md CUR-7).
    source.curated_by = curated_by;
    // NS-25: reject a reserved-kind-word prefix at the chokepoint where any alias
    // (top-level `--as`, or a nested source's `as =`) is applied. An empty alias
    // ("no prefix") is accepted by validate_prefix.
    if let Some(a) = &alias {
        crate::namespace::validate_prefix(a)?;
    }
    // spec: STO-58 -- the alias is part of the source identity, so applying it
    // folds `@<alias>` into `name` (composing with an item-link `#<path>`). This
    // is what makes `meld <repo> --as <prefix>` a distinct instance that coexists
    // with the bare repo and with other aliases.
    source.apply_alias(alias);
    // CLI-19: rewrite an https remote to its SSH form when SSH is preferred, so
    // the clone uses the user's key (no https username/password prompt). Done
    // before the cycle guard so the recorded URL is the one we actually clone.
    source.prefer_ssh(prefer_ssh);

    // spec: LNK-3 -- an item link carries its pin in the URL ref; lift it so
    // the standard pin resolution below can layer a consumer flag over it and
    // the pre-pin code sees the default (a link is never a linked local tree).
    let url_pin = if source.item_path.is_some() && source.pin != Pin::DefaultBranch {
        Some(std::mem::replace(&mut source.pin, Pin::DefaultBranch))
    } else {
        None
    };

    // Cycle guard: don't process the same source twice in one meld run. Keyed
    // on identity + URL: item-link instances share their repo's URL but are
    // distinct sources (LNK-4), while a same-name re-spec still reaches the
    // registry check below for its "already melded" warning.
    if !st.visited.insert(format!("{}|{}", source.name, source.url)) {
        return Ok(0);
    }

    if let Some(existing) = st.registry.find(&source.name) {
        if top_level {
            return Err(MindError::SourceExists {
                name: source.name.clone(),
                url: existing.url.clone(),
            });
        }
        if existing.url != source.url {
            eprintln!(
                "warning: source name '{}' already melded from {}; skipping {}",
                source.name, existing.url, source.url
            );
        }
        return Ok(0);
    }

    // spec: HOME-4 HOME-6 -- a new source goes into the home `meld --home`
    // named, or its curator's home; its own `[source] mind-home` may move it
    // once the clone is read (below). A curated source follows its curator's
    // home on every path that registers it: the first meld, `sync`'s DSC-57
    // re-walk, and `curate`.
    // spec: HOME-10 -- a curator entry's `mind-home` picks the home the way
    // `meld --home` does: checked before the clone, outranking the source's
    // own `[source] mind-home`.
    let entry_home = curated.as_ref().and_then(|c| c.mind_home.as_deref());
    let meld_home = match (entry_home, source.curated_by.as_deref()) {
        (Some(h), curator) => {
            let origin = format!(
                "the `mind-home` of the entry for {} in {}'s mind.toml",
                strip_ansi(&source.name),
                strip_ansi(curator.unwrap_or("its curator"))
            );
            crate::paths::MeldHome {
                home: paths.allowed_home(h, &origin)?,
                explicit: true,
            }
        }
        (None, Some(curator)) => crate::paths::MeldHome {
            home: paths.source_home(curator),
            explicit: false,
        },
        (None, None) => crate::paths::meld_home(),
    };
    paths.set_source_home(&source.name, meld_home.home.as_deref());
    // spec: HOME-15 -- a home the consumer chose is kept on `upgrade`.
    source.chosen_home = meld_home.explicit;

    // `source.pin` is still the default here, so `clone_dir` resolves a local
    // source to its working tree. A consumer/directive pin (resolved below) can
    // still switch a local source to a cloned snapshot.
    let mut dir = clone_dir_checked(paths, &source)?;
    let is_local = source.is_local();

    if !out.json {
        println!(
            "{} melding {} from {}",
            out.bullet(),
            source.name,
            out.dim(&source.url)
        );
    }

    // spec: POL-36 -- the allow/lock check requires only the parsed source
    // identity (available now, before any clone). Hoisting it here ensures no
    // git network call or directory creation occurs for a refused source (E14).
    // The pinned check (POL-20) stays post-clone because it needs the effective
    // pin, which may come from the source's mind.toml (read after the clone).
    if let Some(policy) = policy {
        // spec: LNK-11 -- allowlist matching uses the base repo identity, so a
        // policy that allows the repo allows links into it.
        let identity = source.base_identity();

        // spec: POL-56 -- when allow-local is false under a lock, local-path
        // and file:// melds are refused regardless of allow patterns. This check
        // precedes the allow-pattern check so the error message names the
        // allow-local reason rather than a pattern miss.
        if policy.lock() && !policy.allow_local() && is_local {
            if let Some(path) = paths.settings().policy_path() {
                // spec: POL-37 (same hint pattern as SourceNotAllowed)
                eprintln!("hint: managed policy at {}", path.display());
            }
            return Err(MindError::LocalMeldForbidden { identity });
        }

        // spec: POL-70 -- a cleartext transport is refused before any clone,
        // with or without `lock`.
        if !policy.allow_insecure_transport()
            && let Some(scheme) = source.insecure_scheme()
        {
            if let Some(path) = paths.settings().policy_path() {
                // spec: POL-37
                eprintln!("hint: managed policy at {}", path.display());
            }
            return Err(MindError::InsecureTransportForbidden {
                identity,
                scheme: scheme.to_string(),
            });
        }

        let allowed = policy.allow_matches(&identity);
        if policy.lock() && !allowed {
            // spec: POL-11, POL-36 -- refused before any clone or dir creation.
            // Print the policy file path so the developer knows where to look.
            if let Some(path) = paths.settings().policy_path() {
                // spec: POL-37
                eprintln!("hint: managed policy at {}", path.display());
            }
            return Err(MindError::SourceNotAllowed { identity });
        }
        if !policy.lock() && !allowed {
            // POL-13: with lock off, allow is advisory; warn but proceed.
            eprintln!(
                "warning: source '{identity}' is not in the managed policy's allowlist (advisory; not enforced because [sources].lock is false)"
            );
        }
    }

    // A local source with no pin is read straight from its working tree (CLI-27):
    // no clone, and `mind` never touches the directory. Any other source is cloned
    // into the sources tree (default branch first so we can read mind.toml, then
    // re-cloned at the resolved pin if needed).
    if is_local {
        if !dir.is_dir() {
            return Err(MindError::NotADirectory {
                path: dir.display().to_string(),
            });
        }
    } else {
        if dir.exists() {
            std::fs::remove_dir_all(&dir).map_err(|e| MindError::io(&dir, e))?;
        }
        if let Some(parent) = dir.parent() {
            crate::paths::mkdir_p(parent)?;
        }
        // spec: CLI-177, CLI-178, CLI-180 -- for a top-level meld, intercept
        // clone failures to lead with git's stderr and emit auth/proxy hints.
        git::clone(&source.url, &dir).map_err(|e| {
            if top_level {
                let ssh = (!source.is_local()).then(|| source.ssh_url());
                handle_top_level_clone_err(e, ssh, &dir, out)
            } else {
                e
            }
        })?;
    }
    let mut mindfile = MindToml::load(&dir)?;
    // spec: HOME-5 -- the source's own `[source] mind-home`, unless `meld
    // --home` named one. It must be an allowed home; otherwise the meld is
    // refused and the clone removed.
    let declared_home = mindfile.as_ref().and_then(|m| m.source.mind_home.clone());
    if let Some(declared) = declared_home.filter(|_| !meld_home.explicit) {
        let origin = format!(
            "the `mind-home` in {}'s mind.toml",
            strip_ansi(&source.name)
        );
        let target = match paths.allowed_home(&declared, &origin) {
            Ok(t) => t,
            Err(e) => {
                if !is_local {
                    let _ = std::fs::remove_dir_all(&dir);
                }
                return Err(e);
            }
        };
        if target != meld_home.home {
            paths.set_source_home(&source.name, target.as_deref());
            if !is_local {
                dir = relocate_clone(paths, &source, &dir)?;
            }
        }
    }
    // spec: LOBE-2 -- a lobe that is not allowed refuses the meld before
    // anything is registered or installed, and the clone is removed. It is
    // checked against the home just settled: the consumer's `--lobe`, which
    // outranks the source's own (LOBE-7), else the source's `lobe`.
    let consumer_lobe = paths.consumer_lobe_decl(&source.name);
    let in_effect = match consumer_lobe.as_deref() {
        Some(l) => Some((l, true)),
        None => mindfile
            .as_ref()
            .and_then(|m| m.source.lobe.as_deref())
            // An empty `lobe` declares none, as everywhere else (LOBE-1).
            .filter(|l| !l.trim().is_empty())
            .map(|l| (l, false)),
    };
    if let Some((declared, consumer)) = in_effect
        && let Err(e) = paths.resolve_lobe(
            &source.name,
            declared,
            &crate::paths::lobe_origin(&source.name, consumer),
        )
    {
        if !is_local {
            let _ = std::fs::remove_dir_all(&dir);
        }
        return Err(e);
    }
    // spec: HOME-6 -- the sources this one curates default to its home.
    let _home_scope = crate::paths::MeldHomeScope::set(crate::paths::MeldHome {
        home: paths.source_home(&source.name),
        explicit: false,
    });
    // spec: DSC-94 -- B4: a `mind.toml [source].description` is source-
    // controlled text, sanitized here at the store point exactly like the
    // plugin-manifest path above (line ~1181), closing the frontmatter-path
    // gap for the biggest funnel of raw-ANSI/bidi-override source text.
    source.description = mindfile
        .as_ref()
        .and_then(|m| m.source.description.clone())
        .map(|d| strip_ansi(&d));

    // DSC-60: the curator-supplied roots, add-roots, flat-skills, and hooks
    // apply only while the nested source's own mind.toml (if any) declares
    // none of its own discovery or hooks. A mind.toml that does suppresses all
    // four. `as` (DSC-39) and `install` (DSC-58) are not gated. DSC-65: the
    // curator's pin directive is NOT gated -- it is authoritative regardless
    // of the nested mind.toml.
    let curated = curated.unwrap_or_default();
    let apply_curated = !mindfile.as_ref().is_some_and(|m| m.gates_curated_config());
    // The curator pin is always extracted (DSC-65: authoritative, not gated).
    let curated_pin = curated.pin.clone();
    if !apply_curated && curated.has_gated_values() {
        // spec: DSC-60/DSC-88 — warn only when gated fields (roots/
        // add-roots/flat-skills/hooks) are present and suppressed. A pin-only
        // entry must NOT trigger this warning. `add-roots` specifically has a
        // consumer-side escape (`meld --add-root`, DSC-84) that is NOT gated,
        // so a curator's suppressed `add-roots` need not silently install
        // fewer items than before: point the consumer at applying it
        // themselves.
        let add_root_hint = if curated.add_roots.is_some() {
            // spec: CLI-225 -- `source.name` is source-influenced (derived
            // from the repo spec / `--as` alias) and lands in a pasteable
            // `mind meld <name> --add-root <dir>` remedy, so it is
            // shell-quoted before printing.
            format!(
                "; to apply add-roots yourself, run `mind meld {} --add-root <dir>` \
                 (that flag is not gated by a nested mind.toml)",
                crate::sanitize::shell_quote(&source.name)
            )
        } else {
            String::new()
        };
        eprintln!(
            "warning: {} declares its own discovery or hooks in its mind.toml; curator-supplied roots/add-roots/flat-skills/hooks are ignored{add_root_hint}",
            source.name
        );
    }
    let curated_hooks = if apply_curated {
        curated.hooks.clone()
    } else {
        Vec::new()
    };

    // Step 2: resolve the pin (CLI-17, DSC-41, DSC-65, CLI-200..202).
    // Lower-precedence layers select a floating base point:
    //   curator pin (DSC-65, authoritative) > item-link URL ref (LNK-3) >
    //   [source] directive (DSC-41) > DefaultBranch.
    let toml_path = dir.join("mind.toml");
    let directive_pin = mindfile
        .as_ref()
        .map(|m| m.source.pin_directive(&toml_path))
        .transpose()?
        .flatten();
    let base_pin = curated_pin.or(url_pin).or(directive_pin);

    // spec: VER-50 -- with no pin from any layer, a remote source whose
    // default-branch mind.toml declares release-tags pins the caret of its
    // highest stable release. A local path stays linked to its working tree.
    let mut default_release = false;
    let base_pin = match base_pin {
        Some(p) => p,
        None if consumer_pin == PinRequest::None && !is_local => {
            match default_version_pin(&source, mindfile.as_ref(), &toml_path, &dir) {
                Ok(Some(p)) => {
                    default_release = true;
                    p
                }
                Ok(None) => Pin::DefaultBranch,
                Err(e) => {
                    let _ = std::fs::remove_dir_all(&dir);
                    return Err(e);
                }
            }
        }
        None => Pin::DefaultBranch,
    };

    // The consumer flag layers over the base: `--pin branch=`/`tag=` overrides the
    // point (follow), a `--pin` freeze value fixes a point to its current commit
    // (CLI-200/201). `checkout_pin` is what we actually check out; `freeze` records
    // whether the resolved commit is then persisted as an immutable ref.
    //   - `--pin HEAD` freezes the base the lower layers chose;
    //   - `--pin <ref>` names its own point (branch, tag, or sha), checked out via
    //     the ref path (`git checkout <ref>` accepts all three) and frozen.
    let (checkout_pin, freeze) = resolve_checkout_pin(consumer_pin, base_pin);

    // spec: VER-42 -- a version pin resolves now, against the default branch's
    // release-tags (VER-3, VER-4), and fails the meld when nothing is in range.
    // The VER-50 default arrives already resolved.
    let checkout_pin = match checkout_pin {
        Pin::Version(vp) if vp.resolved.is_none() => {
            let cleanup = |dir: &std::path::Path| {
                if !is_local {
                    let _ = std::fs::remove_dir_all(dir);
                }
            };
            let meta = mindfile.as_ref().map(|m| {
                crate::discovery::mindfile::ReleaseMeta::from_source(&m.source, &toml_path)
            });
            let meta = match meta.transpose() {
                Ok(m) => m.unwrap_or_default(),
                Err(e) => {
                    cleanup(&dir);
                    return Err(e);
                }
            };
            let template = meta.template.unwrap_or(crate::version::Template::Default);
            let yanked = meta.yanked;
            let vp = crate::source::VersionPin {
                recommended: meta.recommended,
                auto_update: meta.auto_update,
                ..vp
            };
            let res = resolve_version(&source.name, &source.url, &vp, &template, &yanked).and_then(
                |mut res| {
                    fit_min_mind_version(&source.name, &source.url, &dir, !is_local, &mut res)?;
                    Ok(res)
                },
            );
            let res = match res {
                Ok(r) => r,
                Err(e) => {
                    cleanup(&dir);
                    return Err(e);
                }
            };
            match &res.selected {
                Some(rel) => Pin::Version(filled_version_pin(&vp, rel, &res)),
                None => {
                    cleanup(&dir);
                    return Err(no_matching_release(&source.name, &vp, &res));
                }
            }
        }
        other => other,
    };

    // spec: POL-20 -- pinned check stays post-clone because it needs the effective
    // pin, which may come from the source's mind.toml. Evaluated on the FINAL
    // persisted kind: a `--pin` freeze persists a ref, so it satisfies
    // require-pinned even when the point it freezes is an otherwise-floating branch.
    // spec: VER-100 -- an exact version is pinned; a range only under
    // `allow-version-ranges`.
    if let Some(policy) = policy {
        let identity = source.name.clone();
        if !freeze && policy.forbids_unpinned(&checkout_pin) {
            // POL-20: pinned policy forbids a floating branch (default branch or
            // follow-branch); only a tag / ref / frozen pin is permitted.
            if !is_local {
                let _ = std::fs::remove_dir_all(&dir);
            }
            return Err(MindError::UnpinnedSourceForbidden { identity });
        }
    }

    // spec: VER-52 -- once the policy admits it, say that the meld follows
    // releases rather than the default branch, and how later releases arrive.
    if default_release && let Pin::Version(vp) = &checkout_pin {
        eprintln!(
            "note: {} follows releases {} (now {}); `mind upgrade` takes compatible releases and asks before a new major",
            strip_ansi(&source.name),
            vp.range,
            vp.resolved.as_deref().unwrap_or("?")
        );
    }

    // Step 3: if the checkout point is not DefaultBranch, the source is a clone at
    // that point -- including a *pinned local* source, which is snapshotted into
    // the sources tree (so pinning still works) WITHOUT touching the working tree.
    // A pin that does not resolve is a `Git` error that must leave nothing behind
    // (CLI-18); the clone target is always under the sources tree, never the user's
    // working tree.
    if checkout_pin != Pin::DefaultBranch {
        // Setting the pin makes `clone_dir` resolve to the sources-tree path even
        // for a local source.
        source.pin = checkout_pin.clone();
        let target = clone_dir_checked(paths, &source)?;
        if target.exists() {
            std::fs::remove_dir_all(&target).map_err(|e| MindError::io(&target, e))?;
        }
        if let Some(parent) = target.parent() {
            crate::paths::mkdir_p(parent)?;
        }
        if let Err(e) = git::clone_at(&source.url, &target, &checkout_pin) {
            let _ = std::fs::remove_dir_all(&target);
            // spec: CLI-177, CLI-178, CLI-180 -- apply the same top-level clone
            // error handling (lead with stderr, auth/proxy hints, strip store path)
            // for the re-clone-at-pin step.
            let e = if top_level {
                let ssh = (!source.is_local()).then(|| source.ssh_url());
                handle_top_level_clone_err(e, ssh, &target, out)
            } else {
                e
            };
            return Err(e);
        }
        dir = target;
        // The pin may land on a different mind.toml than the working tree / default
        // branch. Reload it so downstream in-memory reads see the pinned content.
        mindfile = MindToml::load(&dir)?;
        // spec: DSC-94 -- B4: sanitize at every re-read of the pinned mind.toml too.
        source.description = mindfile
            .as_ref()
            .and_then(|m| m.source.description.clone())
            .map(|d| strip_ansi(&d));
    }

    // Resolve the recorded commit at the checkout point. A linked (no-pin) local
    // source records its working-tree HEAD (best-effort; a non-git local dir
    // simply records no commit). Everything else records the cloned commit. A
    // freeze always needs a concrete commit, so it never takes the best-effort path.
    let linked_default = is_local && checkout_pin == Pin::DefaultBranch && !freeze;
    let commit = if linked_default {
        git::head_commit(&source.url, &dir).ok()
    } else {
        Some(git::head_commit(&source.url, &dir)?)
    };

    // Step 4: a freeze persists the resolved commit as an immutable ref (CLI-200).
    // When the frozen point is a *local* source's default branch, Step 3 did not
    // clone (the working tree was read live), so snapshot it into the sources tree
    // now -- a ref-pinned local source is a clone, never a live working tree (CLI-27).
    let final_pin = if freeze {
        let sha = commit.clone().expect("a freeze reads a concrete commit");
        let ref_pin = Pin::Ref(sha);
        if is_local && checkout_pin == Pin::DefaultBranch {
            source.pin = ref_pin.clone();
            let target = clone_dir_checked(paths, &source)?;
            if target.exists() {
                std::fs::remove_dir_all(&target).map_err(|e| MindError::io(&target, e))?;
            }
            if let Some(parent) = target.parent() {
                crate::paths::mkdir_p(parent)?;
            }
            // spec: CLI-18 -- a failed snapshot must leave nothing behind, same as
            // the Step-3 clone. The source (local) is not a network remote, so the
            // top-level stderr/auth handling does not apply here.
            if let Err(e) = git::clone_at(&source.url, &target, &ref_pin) {
                let _ = std::fs::remove_dir_all(&target);
                return Err(e);
            }
            dir = target;
            mindfile = MindToml::load(&dir)?;
            // spec: DSC-94 -- B4: sanitize at the freeze-snapshot re-read too.
            source.description = mindfile
                .as_ref()
                .and_then(|m| m.source.description.clone())
                .map(|d| strip_ansi(&d));
        }
        ref_pin
    } else {
        checkout_pin
    };

    source.pin = final_pin;
    source.commit = commit;
    // spec: DSC-121 -- deepen before anything (a hook, DSC-121's motivating
    // case) runs against the clone. A linked local source is the user's own
    // working tree: say so rather than silently doing nothing.
    if source.full_history && source.is_linked() {
        eprintln!("{}", full_history_linked_note(&source.name));
    }
    honor_full_history(&source, &dir)?;

    // spec: DSC-116 -- a source that declares a newer `min-mind-version` may
    // not work under this binary. Warn and ask before registering it; with no
    // terminal to ask on, only an explicit `--yes` carries on.
    if let Some(required) = crate::discovery::mindfile::unmet_min_version(mindfile.as_ref()) {
        let required = required.to_string();
        // `--json` is non-interactive (LIFE-45): a prompt would corrupt its stdout.
        let interactive = !yes && !json_mode() && crate::hook::is_tty();
        if accept_newer_mind || interactive {
            eprintln!("{}", catalog::newer_mind_warning(&source.name, &required));
            catalog::first_version_warning(&source.name);
        }
        let proceed = accept_newer_mind
            || (interactive && confirm(&format!("continue melding {} anyway?", source.name))?);
        if !proceed {
            if !source.is_linked() {
                let _ = std::fs::remove_dir_all(&dir);
            }
            return Err(MindError::IncompatibleVersion {
                source_name: source.name.clone(),
                required,
                running: env!("CARGO_PKG_VERSION").to_string(),
            });
        }
    }

    // Persist the consumer's --root override (STO-17, DSC-51).
    // DSC-52: if --root is given for an authoritative source, print a note.
    let is_authoritative = mindfile.as_ref().is_some_and(|m| m.is_authoritative());

    // MKT-2/MKT-15: when an own-item source-discovery directive is in effect, the
    // plugin-manifest's own-item layer is suppressed. Emit an advisory note so the
    // user is not surprised to find the manifest ignored. Both plugin.json and
    // marketplace.json trigger the note; catalog/ stays quiet and leaves
    // reporting here. Three distinct cases:
    //   - authoritative `[[items]]`/`[discover]` globs (MKT-2): the manifest is
    //     wholly ignored (its external curator entries are not walked either).
    //   - a mind.toml `[source].roots`/`flat-skills` scan layout (MKT-15): only the
    //     manifest's own-item layer is ignored; convention discovery supplies the
    //     repo's items and any marketplace external entries still compose.
    //   - a consumer `--root`/`--flat-skills` override (MKT-15, DSC-51/DSC-75):
    //     same as the scan-layout case, so the flag is not a silent no-op on a
    //     manifest source.
    // A bare `[discover].sources` list is NOT an own-item directive and prints no
    // note: the manifest still defines the immediate source (MKT-16).
    let declares_scan_layout = mindfile.as_ref().is_some_and(|m| m.declares_scan_layout());
    let consumer_scan_layout = !roots.is_empty() || flat_skills;
    if !out.json && (is_authoritative || declares_scan_layout || consumer_scan_layout) {
        let has_plugin = plugin_manifest::find_plugin_manifest(&dir).is_some();
        let has_marketplace = plugin_manifest::find_marketplace_manifest(&dir).is_some();
        if has_plugin || has_marketplace {
            if is_authoritative {
                println!(
                    "note: {} uses an authoritative mind.toml; its .claude-plugin/ manifest is ignored",
                    source.name
                );
            } else {
                // spec: MKT-15 — the manifest's own-item layer is suppressed; name
                // where the convention layout came from (consumer flag vs mind.toml).
                let via = if declares_scan_layout {
                    "mind.toml [source].roots/flat-skills"
                } else {
                    "--root/--flat-skills"
                };
                println!(
                    "note: {} discovers its own items by convention ({via}); \
                     the .claude-plugin/ manifest's plugin components are ignored",
                    source.name
                );
            }
        }
    }

    if !roots.is_empty() {
        if is_authoritative {
            // spec: DSC-52
            if !out.json {
                println!(
                    "note: {} uses an authoritative mind.toml; --root is ignored",
                    source.name
                );
            }
        } else {
            source.roots = Some(roots);
        }
    } else if apply_curated && curated.roots.is_some() {
        // DSC-61: with no consumer --root override, curator-supplied roots govern
        // convention discovery just like a source's own [source].roots (DSC-50).
        // An open gate means the source is not authoritative.
        source.roots = curated.roots.clone();
    }

    // Persist the consumer's --flat-skills override (STO-44, DSC-75), mirroring
    // the --root handling above.
    // DSC-76: if --flat-skills is given for an authoritative source, print a note
    // (it affects convention discovery only).
    if flat_skills {
        if is_authoritative {
            // spec: DSC-76
            if !out.json {
                println!(
                    "note: {} uses an authoritative mind.toml; --flat-skills is ignored",
                    source.name
                );
            }
        } else {
            source.flat_skills = true;
        }
    } else if apply_curated && curated.flat_skills {
        // spec: DSC-77 / DSC-60 — with no consumer override, curator-supplied
        // flat-skills governs convention discovery, applied only because the
        // gate is open (so the source cannot be authoritative).
        source.flat_skills = true;
    }

    // spec: DSC-84 / STO-55 -- persist the consumer's --add-root roots. They
    // compose with whatever layer is authoritative (manifest, authoritative
    // mind.toml, or convention), so unlike --root there is no ignored/suppressed
    // note to print for a direct consumer `--add-root`. Root validation happens
    // in the scan (InvalidRoot).
    if !add_roots.is_empty() {
        source.add_roots = Some(add_roots);
    } else if apply_curated && curated.add_roots.is_some() {
        // spec: DSC-88 -- unlike a direct consumer `--add-root`, a CURATOR's
        // `add-roots` (from a `[discover].sources` entry) is gated by DSC-60
        // exactly like `roots`/`flat-skills`/hooks: it composes only while the
        // gate is open. Without this gate a
        // curator could reach into a nested source's authoritative export list
        // (DSC-3) and surface everything it deliberately did not export.
        source.add_roots = curated.add_roots.clone();
    }

    // Scan before registering. If the source is rejected here (e.g. the
    // version gate, DSC-40), remove the clone so no orphan is left on disk.
    // Use `!source.is_linked()` (not `!is_local`) so that a pinned-local clone
    // (which is NOT a linked working tree) is also cleaned up on failure (CLI-18,
    // CLI-27).
    let mut items = match catalog::scan(paths, &single(&source)) {
        Ok(items) => items,
        Err(e) => {
            if !source.is_linked() {
                let _ = std::fs::remove_dir_all(&dir);
            }
            return Err(e);
        }
    };

    // CLI-24: a source that declares `[source].prefix` and was not melded with an
    // explicit `--as` prefix prompts (interactively) whether to namespace its
    // items under that prefix. The items were scanned with no alias, so their
    // effective names already reflect the declared prefix; show them so the choice
    // is concrete (the names the items will install as). The choice becomes the
    // source alias; if it differs from the declared prefix, re-scan so the recorded
    // names, the warning, and the count match. Non-interactive runs accept the
    // declared prefix as-is (alias stays None).
    if top_level
        && source.alias.is_none()
        && crate::hook::is_tty()
        && let Some(declared) = mindfile.as_ref().and_then(|m| m.source.prefix.clone())
        && !declared.is_empty()
    {
        let preview = if items.is_empty() {
            String::new()
        } else {
            // spec: DSC-95 -- sanitize each name before joining (not the
            // composed preview afterward): an unterminated escape in one name
            // would otherwise consume the rest of the joined list.
            let names: Vec<String> = items.iter().map(|it| it.display_key()).collect();
            format!("\n  items would install as: {}", names.join(", "))
        };
        let answer = prompt_line(&format!(
            "{} suggests the prefix '{declared}'.{preview}\n  use it? [Y]es / type a different prefix / [n]o prefix: ",
            source.name
        ))?;
        let chosen = crate::namespace::prefix_choice(&answer);
        // NS-25: a custom prefix typed at the prompt is held to the same rule.
        if let Some(c) = &chosen {
            crate::namespace::validate_prefix(c)?;
        }
        if chosen != source.alias {
            source.alias = chosen;
            items = match catalog::scan(paths, &single(&source)) {
                Ok(items) => items,
                Err(e) => {
                    if !source.is_linked() {
                        let _ = std::fs::remove_dir_all(&dir);
                    }
                    return Err(e);
                }
            };
        }
    }

    // NS-43: Cross-source skill/rule/tool collision check. Only runs for a
    // top-level `meld` (not for curated nested sources which the caller controls).
    if top_level {
        let manifest = crate::manifest::Manifest::load(paths)?;
        let mut conflicts: Vec<(String, String, String)> = Vec::new();
        for entry in manifest.items.values() {
            // Agents are handled separately by NS-41.
            if entry.kind == crate::kind::ItemKind::Agent {
                continue;
            }
            // Skip items from the same source (re-meld / upgrade).
            if entry.source == source.name {
                continue;
            }
            // Collision: same (kind, effective_name) pair from a different source.
            let eff_name = entry.name.as_str();
            if items
                .iter()
                .any(|it| it.kind == entry.kind && it.effective_name() == eff_name)
            {
                conflicts.push((
                    entry.kind.as_str().to_string(),
                    eff_name.to_string(),
                    entry.source.clone(),
                ));
            }
        }
        if !conflicts.is_empty() {
            let suggested = suggested_namespace(&source.url);
            // spec: NS-44 NS-45 — interactive only on a real TTY AND without --yes.
            if crate::hook::is_tty() && !yes {
                // NS-44: interactive TTY path — prompt for a namespace prefix.
                // spec: NS-44
                let answer = prompt_line(&format!(
                    "name collision detected -- the following items conflict with \
                     already-installed items:\n{}\n\
                     enter a namespace prefix [{suggested}] (. to abort): ",
                    format_conflicts_display(&conflicts),
                ))?;
                // spec: NS-44 — parse the collision answer:
                //   empty  → accept the suggested prefix
                //   "."    → abort (SkillCollision, same as non-interactive)
                //   other  → use as custom prefix
                match parse_collision_answer(&answer, &suggested) {
                    CollisionAnswer::Abort => {
                        if !source.is_linked() {
                            let _ = std::fs::remove_dir_all(&dir);
                        }
                        return Err(MindError::SkillCollision {
                            conflicts,
                            suggested,
                        });
                    }
                    CollisionAnswer::Prefix(chosen_str) => {
                        let chosen = if chosen_str.is_empty() {
                            None
                        } else {
                            Some(chosen_str)
                        };
                        if let Some(c) = &chosen {
                            crate::namespace::validate_prefix(c)?;
                        }
                        if chosen != source.alias {
                            source.alias = chosen;
                            items = match catalog::scan(paths, &single(&source)) {
                                Ok(items) => items,
                                Err(e) => {
                                    if !source.is_linked() {
                                        let _ = std::fs::remove_dir_all(&dir);
                                    }
                                    return Err(e);
                                }
                            };
                        }
                    }
                }
            } else {
                // spec: NS-43 NS-45 — non-interactive (no TTY or --yes): hard error.
                if !source.is_linked() {
                    let _ = std::fs::remove_dir_all(&dir);
                }
                return Err(MindError::SkillCollision {
                    conflicts,
                    suggested,
                });
            }
        }
    }

    warn_forged_namespaces(&items); // spec: DSC-99 advisory
    warn_unguarded_references(&items);
    warn_agent_collisions(paths, &items); // spec: NS-41 advisory
    if !out.json {
        // spec: CLI-205 -- a top-level meld that discovers zero items by
        // convention scanning gets a non-success glyph plus explicit guidance
        // (the convention paths and the escapes), rather than a "0 item(s))"
        // line that reads identically to a legitimate empty source. Suppressed
        // for a nested/curated meld (noise the caller doesn't control), an
        // authoritative mind.toml (roots/--add-root/--flat-skills don't apply
        // there, DSC-52/76), a pure super-source that only curates other
        // sources (zero own items is expected), and a plugin/marketplace
        // manifest source (which has its own guidance path above).
        let curates_other_sources = mindfile
            .as_ref()
            .and_then(|m| m.discover.as_ref())
            .is_some_and(|d| !d.sources.is_empty());
        let has_manifest = plugin_manifest::find_plugin_manifest(&dir).is_some()
            || plugin_manifest::find_marketplace_manifest(&dir).is_some();
        if items.is_empty()
            && top_level
            && !is_authoritative
            && !curates_other_sources
            && !has_manifest
        {
            println!("{} melded {} (0 item(s))", out.warn(), source.name);
            println!(
                "  no items found by convention scanning \
                 (skills/<name>/SKILL.md, agents/<name>.md, rules/<name>.md, \
                 commands/<name>.md, workflows/<name>.js, \
                 tools/<name>/); if your layout differs, use --root <dir>, \
                 --add-root <dir>, or --flat-skills"
            );
        } else {
            println!(
                "{} melded {} ({} item(s))",
                out.ok(),
                source.name,
                items.len()
            );
        }
        // spec: STO-60 -- when this meld forks a NEW aliased instance (STO-58) of
        // a repo that already has one or more melded instances, say so plainly:
        // the trailing `@<alias>` is otherwise the sole signal that a coexisting
        // instance (a second clone) was registered rather than an existing
        // source's prefix being changed. The registry does not yet contain this
        // source (pushed below), so a prior entry sharing the base identity means
        // a genuine fork.
        if source.as_alias.as_deref().is_some_and(|a| !a.is_empty()) {
            let base = source.base_identity();
            // spec: STO-63 -- name the actual registered instance(s) sharing this
            // base identity, not the bare base itself: when every pre-existing
            // instance is aliased, the bare `host/owner/repo` never appears in the
            // registry and is not a name `unmeld` (or anything else) can resolve.
            let existing: Vec<&str> = st
                .registry
                .sources
                .iter()
                .filter(|s| s.base_identity() == base)
                .map(|s| s.name.as_str())
                .collect();
            if !existing.is_empty() {
                let (subject, verb) = if existing.len() == 1 {
                    (format!("the existing {}", existing[0]), "remains")
                } else {
                    (
                        format!("the existing instances {}", existing.join(", ")),
                        "remain",
                    )
                };
                println!(
                    "note: registered a new instance {}; {subject} {verb}",
                    source.name
                );
            }
        }
    }

    // MKT-4: for a single-plugin source, report any unsupported component kinds
    // (hooks, mcp servers, etc.) that were silently dropped. This is advisory and
    // never a silent drop: the user sees a count so they are not misled into
    // thinking the plugin is fully represented. Only for plugin.json sources
    // (not marketplace catalogs, not convention-discovered sources).
    if !is_authoritative && !out.json && plugin_manifest::find_plugin_manifest(&dir).is_some() {
        let skipped_comps = catalog::plugin_skipped_components(&dir);
        if let Some(summary) = skipped_comps.summary() {
            println!("note: {summary}");
        }
    }

    // spec: HOOK-142 -- resolve the selection the meld applies (asking the
    // PROF-13 picker now) so the install hooks see it. An item link has no
    // profiles (PROF-8).
    let hook_env = profiles.hook_env(
        &source.name,
        mindfile
            .as_ref()
            .filter(|_| source.item_path.is_none())
            .and_then(|m| m.profiles.as_ref()),
    )?;
    // Install hooks (HOOK-50..60): the working tree is now checked out at the
    // resolved pin, so hooks run in the right tree. A fresh meld runs every
    // (as-yet-unrun) install hook.
    //
    // spec: HOOK-180 HOOK-183 -- an interactive top-level meld holds them back
    // and lists them in the plan it asks before installing, so no hook runs
    // before the user has seen what will install. A nested source registered
    // by a curator keeps its own prompt here.
    let defer = top_level && defers_meld_hooks(accept);
    if defer {
        DEFERRED_MELD_HOOKS.with(|d| {
            *d.borrow_mut() = Some(DeferredMeldHooks {
                source: source.name.clone(),
                clone_dir: dir.clone(),
                install_override: install_hook.clone(),
                accept,
                force_rerun: false,
                extra_hooks: curated_hooks.clone(),
                hook_env: hook_env.clone(),
                fresh: true,
            })
        });
    }
    match run_install_hooks(
        &mut source,
        &dir,
        &mindfile,
        &toml_path,
        install_hook.as_deref(),
        accept,
        false,
        // DSC-61: curator-supplied hooks (when applied) run through the same
        // disclosure/safety-prompt/non-TTY-skip path as a source's own hooks.
        curated_hooks,
        &hook_env,
        defer,
    ) {
        Ok(HookOutcome::Proceed) => {}
        Ok(HookOutcome::Abort) => {
            // HOOK-21: aborting installs nothing; the source is not registered.
            // Use `!source.is_linked()` so a pinned-local clone is removed on
            // abort, while a linked working tree is never touched (CLI-27).
            if !source.is_linked() {
                let _ = std::fs::remove_dir_all(&dir);
            }
            println!("aborted; nothing installed");
            return Ok(0);
        }
        Err(e) => {
            // HOOK-30/HOOK-53: a hook failure fails the meld; remove the clone.
            // Same guard: remove a pinned-local clone but not the working tree.
            if !source.is_linked() {
                let _ = std::fs::remove_dir_all(&dir);
            }
            return Err(e);
        }
    }

    // MKT-6/MKT-10: record plugin/marketplace provenance and metadata when the
    // source came from a Claude plugin manifest (not suppressed by an authoritative
    // mind.toml). The description from plugin.json fills in only when mind.toml
    // [source].description has not already set it (DSC-32 precedence). Strings
    // from the manifest are passed through strip_ansi to prevent terminal injection
    // (MKT-9/DSC-69).
    // An item-link instance bypasses any plugin manifest (LNK-7), so it never
    // records a manifest origin.
    if !is_authoritative && source.item_path.is_none() {
        if let Some(plugin_path) = plugin_manifest::find_plugin_manifest(&dir) {
            source.origin = Some(ManifestOrigin::ClaudePlugin);
            if let Ok(pm) = plugin_manifest::load_plugin_manifest(&plugin_path) {
                source.plugin_version = pm.version;
                if source.description.is_none() {
                    source.description = pm.description.map(|d| strip_ansi(&d));
                }
            }
        } else if plugin_manifest::find_marketplace_manifest(&dir).is_some() {
            // The marketplace-level origin; per-entry origins are set below (Section C)
            // after each sub-source is recursively melded.
            source.origin = Some(ManifestOrigin::ClaudeMarketplace);
        }
    }

    // Capture the super-source name before moving `source` into the registry,
    // so DSC-63 error messages can reference it.
    let super_source_name = source.name.clone();
    // spec: LNK-8 -- an item-link instance registers no nested sources: the
    // [discover].sources and marketplace-external walks below are skipped.
    let is_link = source.item_path.is_some();
    st.registry.sources.push(source);

    let mut added = 1;
    // DSC-80: count nested entries that failed to register for a non-auth reason,
    // so the curator-empty guard below can distinguish "curator with all nested
    // sources gone" from an ordinary curator that simply has nothing nested.
    let mut nested_clone_failures = 0usize;
    let nested = mindfile
        .as_ref()
        .filter(|_| !is_link) // spec: LNK-8
        .and_then(|m| m.discover.as_ref())
        .map(|d| &d.sources);
    // The install walk already handles direct entries before descendants.
    // Reserve the same identities here so their registration uses the same
    // entries, including any pins recorded by `dump` (DSC-38).
    let top_level_sources: Option<HashSet<String>> = nested.filter(|_| top_level).map(|entries| {
        entries
            .iter()
            .filter_map(|entry| curated_identity(&entry.source, entry.effective_alias()))
            .collect()
    });
    let direct_sources = top_level_sources.as_ref().unwrap_or(direct_sources);
    if let Some(nested) = nested {
        for entry in nested {
            // DSC-64: install = true and a non-empty install-items list are
            // mutually exclusive; error before we register anything.
            entry.validate(&toml_path)?;

            // spec: DSC-93 -- the absolute entry wins. DSC-92 resolves a
            // relative local `source` against the directory the `mind.toml` was
            // read from; for a CLONED curator that directory sits inside mind's
            // own managed sources tree, so `../nested` names a sibling clone dir
            // mind never created. Attempting it is a guaranteed clone failure,
            // and for a curator with no items of its own DSC-80 escalates that
            // into a hard error that aborts the whole meld -- even when the
            // caller (a `dump` reproduction, say) ALSO carries a correct
            // absolute entry for that very source, which the walk simply had not
            // reached yet. Skip it with a warning so the absolute reading gets
            // its turn. A LINKED curator is unaffected: its `mind.toml` is read
            // from the user's own working tree, so its relative entries never
            // resolve into the sources tree, and a genuine typo there still
            // fails exactly as before (DSC-79/DSC-80).
            if let Some(missing) = unresolvable_managed_local_entry(paths, &entry.source) {
                eprintln!(
                    "warning: skipping nested source '{}' curated by '{super_source_name}': it \
                     resolves inside mind's own sources tree ({}) where nothing was cloned, so \
                     it is a relative path that only meant something in the curator's own \
                     working tree; meld that source by an absolute path or a URL instead",
                    missing.display(),
                    paths
                        .all_homes()
                        .iter()
                        .map(|h| h.join("sources"))
                        .find(|s| missing.starts_with(s))
                        .unwrap_or_else(|| paths.sources_dir())
                        .display()
                );
                st.skipped.push(SkippedEntry {
                    source: entry.source.clone(),
                    reason: "unresolvable_local_path".into(),
                });
                continue;
            }
            if !top_level
                && !direct_sources.is_empty()
                && curated_identity(&entry.source, entry.effective_alias())
                    .is_some_and(|name| direct_sources.contains(&name))
            {
                continue;
            }

            // DSC-59 DSC-65: lift this entry's curator-supplied configuration.
            // The pin directive is authoritative (DSC-65). Hooks and roots are
            // gated (DSC-60). All are resolved here against the super-source's
            // mind.toml path; the gate lives in the recursive call.
            // spec: DSC-100 -- an item-link entry's declared kind. Parsed here
            // (a bad word is a MindToml error naming the entry) and threaded
            // through as the instance's explicit kind, NOT through
            // `CuratedConfig`: that carries the DSC-60-gated configuration,
            // while a link's kind is what makes the entry installable at all.
            let entry_kind = entry.item_kind(&toml_path)?;
            let curated = curated_config_for(entry, &toml_path)?;
            // Nested sources from a curated super-source get no consumer pin or
            // root override; the curator config (when applied) supplies them.
            // No consumer roots, add-roots (DSC-88: the curator's is gated),
            // flat-skills, pin, install hook, or --yes for a nested source; it
            // inherits the walk's SSH preference and DSC-116 answer.
            match meld_with_direct_sources(
                st,
                MeldRequest {
                    alias: entry.effective_alias(), // spec: DSC-78 -- prefer `namespace`, fall back to `as`
                    curated: Some(curated),
                    // spec: DSC-100 -- the entry's own `kind =`, for an item-link entry.
                    item_kind: entry_kind,
                    // spec: STO-82 -- provenance for `curate` (CUR-7).
                    curated_by: Some(super_source_name.clone()),
                    // spec: HOOK-142
                    ..MeldRequest::new(&entry.source, &mut MeldProfiles::Curated(entry))
                },
                direct_sources,
            ) {
                Ok(n) => added += n,
                // DSC-68/DSC-69: an auth failure is governed by on-auth-failure
                // when present; without it, it stays a generic git error.
                Err(e) if git::is_auth_failure(&e) => {
                    // spec: STO-58 -- the nested source registers under its
                    // effective alias, so resolve its identity with that alias to
                    // match the DSC-70 "already registered" guard correctly.
                    // spec: CLI-216 -- quiet: the clone this entry names has
                    // already been attempted and failed; re-deriving its name is
                    // answering a question, not deciding a reading.
                    let entry_name = parse_spec_quiet(&entry.source)
                        .map(|mut s| {
                            s.apply_alias(entry.effective_alias());
                            s.name
                        })
                        .unwrap_or_else(|_| entry.source.clone());
                    // spec: DSC-70 -- on-auth-failure only covers the entry's own
                    // clone failure. If the entry is already in the registry, it
                    // cloned successfully and the failure came from a descendant;
                    // propagate it unchanged so it is not misattributed to this entry.
                    if st.registry.find(&entry_name).is_some() {
                        return Err(e);
                    }
                    let Some(cfg) = &entry.on_auth_failure else {
                        return Err(e);
                    };
                    // spec: DSC-69 -- always warn to stderr regardless of --json mode;
                    // --json controls the outer result format, not warning visibility.
                    for line in auth_failure_lines(&entry_name, cfg) {
                        eprintln!("{line}");
                    }
                    if cfg.action == AuthFailureAction::Skip {
                        st.skipped.push(SkippedEntry {
                            source: entry_name,
                            reason: "auth_failure".into(),
                        });
                        // The source is not registered; its transitive chain is
                        // unreachable and therefore also skipped.
                        continue;
                    }
                    return Err(e);
                }
                // spec: HOOK-172 -- the nested source's own install hook
                // failing (or a Ctrl-C in it) is not a clone failure: it
                // stops the meld, before the source is registered.
                Err(e) if e.is_hook_stop() => return Err(e),
                // spec: DSC-79 -- a non-auth clone failure (network error,
                // not-found, etc.) of a nested entry is skipped with a warning
                // rather than hard-failing the whole meld.
                Err(e) => {
                    // spec: STO-58 -- the nested source registers under its
                    // effective alias, so resolve its identity with that alias to
                    // match the DSC-70 "already registered" guard correctly.
                    // spec: CLI-216 -- quiet, same as the auth-failure arm above.
                    let entry_name = parse_spec_quiet(&entry.source)
                        .map(|mut s| {
                            s.apply_alias(entry.effective_alias());
                            s.name
                        })
                        .unwrap_or_else(|_| entry.source.clone());
                    // spec: DSC-79/DSC-70 -- if the entry is already registered it
                    // cloned fine and the error came from a descendant; propagate
                    // it unchanged rather than misattributing it to this entry.
                    // The primary's own clone failure exits before this loop is
                    // reached (parse/clone of the primary happens in the top-level
                    // meld_recursive call), so this arm only sees nested failures.
                    if st.registry.find(&entry_name).is_some() {
                        return Err(e);
                    }
                    for line in clone_failure_lines(&entry_name, &e) {
                        eprintln!("{line}");
                    }
                    st.skipped.push(SkippedEntry {
                        source: entry_name,
                        reason: nested_skip_reason(&e),
                    });
                    nested_clone_failures += 1;
                    continue;
                }
            }

            // DSC-63: validate each install_items ref against the nested source's
            // offered bare names. A ref that names a non-existent item is an error
            // at meld, not a silent skip.
            if let Some(refs) = &entry.install_items
                && !refs.is_empty()
                // spec: CLI-216 -- an identity lookup for the DSC-63 validation,
                // not a decision to clone: quiet.
                && let Ok(mut spec) = parse_spec_quiet(&entry.source)
                // spec: STO-58 -- the nested source is registered under its
                // effective alias; resolve against that identity to find it.
                && {
                    spec.apply_alias(entry.effective_alias());
                    true
                }
                && let Some(nested_src) = st.registry.find(&spec.name)
            {
                let nested_items = catalog::scan(paths, &single(nested_src))?;
                for item_ref in refs {
                    // Each ref must be a bare kind:name (DSC-63).
                    let parsed = crate::resolve::parse_item_ref(item_ref).map_err(|_| {
                        MindError::BadReference {
                            item: format!("install-items in '{super_source_name}'"),
                            referent: item_ref.clone(),
                            reason: crate::error::BadRefReason::NoMatch,
                            in_source: spec.name.clone(),
                        }
                    })?;
                    // The ref must name an item the nested source offers
                    // (by bare name, not effective/prefixed name).
                    let found = nested_items.iter().any(|it| {
                        parsed.kind.is_none_or(|k| it.kind == k) && it.name == parsed.name
                    });
                    if !found {
                        return Err(MindError::BadReference {
                            item: format!("install-items in '{super_source_name}'"),
                            referent: item_ref.clone(),
                            reason: crate::error::BadRefReason::NoMatch,
                            in_source: spec.name.clone(),
                        });
                    }
                }
            }
        }
    }

    // MKT-7/MKT-8: marketplace catalog as a curated super-source. When the
    // melded source has a .claude-plugin/marketplace.json (and no authoritative
    // mind.toml), iterate its entries and meld each as a sub-source, reusing the
    // same [discover].sources machinery. This is an additive pass that runs after
    // the mind.toml nested-source loop above.
    if !is_authoritative
        && !is_link // spec: LNK-8
        && let Some(marketplace_path) = plugin_manifest::find_marketplace_manifest(&dir)
    {
        let manifest = plugin_manifest::load_marketplace_manifest(&marketplace_path)?;
        for entry in manifest.into_entries() {
            // MKT-14: in-repo plugins are catalog items of the parent source
            // (handled by catalog::scan_source_at); only external entries
            // need a recursive sub-meld here.
            if matches!(entry.source, plugin_manifest::PluginSource::InRepo { .. }) {
                continue; // spec: MKT-14
            }
            // belt-and-suspenders: into_entries() already validates
            // in-repo paths, so this is a redundant safety check.
            if let plugin_manifest::PluginSource::InRepo { ref path } = entry.source
                && !plugin_manifest::is_safe_manifest_path(path)
            {
                return Err(MindError::MindToml {
                    path: marketplace_path.clone(),
                    msg: format!("marketplace.json: in-repo plugin path {:?} is unsafe", path),
                });
            }
            let repo_spec = marketplace_entry_spec(&entry, &dir);
            let entry_name = entry.name.clone();
            if !direct_sources.is_empty()
                && curated_identity(&repo_spec, Some(entry_name.clone()))
                    .is_some_and(|name| direct_sources.contains(&name))
            {
                continue;
            }
            let entry_version = entry.version;
            let entry_description = entry.description;
            // spec: MKT-9 -- the entry's pin applies like a curator pin
            // (DSC-65), whether or not the plugin ships a mind.toml.
            let entry_pin = match &entry.source {
                plugin_manifest::PluginSource::External { pin, .. } => pin.clone(),
                plugin_manifest::PluginSource::InRepo { .. } => None,
            };
            // Recurse exactly like [discover].sources: cycle-safe
            // via visited, no consumer pin or roots, no install hook.
            match meld_with_direct_sources(
                st,
                MeldRequest {
                    alias: Some(entry_name.clone()),
                    curated: entry_pin.map(|pin| CuratedConfig {
                        pin: Some(pin),
                        ..CuratedConfig::default()
                    }),
                    // spec: STO-82 -- a marketplace catalog curates too (MKT-7).
                    curated_by: Some(super_source_name.clone()),
                    ..MeldRequest::new(&repo_spec, &mut MeldProfiles::None)
                },
                direct_sources,
            ) {
                Ok(n) => {
                    added += n;
                    // MKT-8: marketplace entry fields are authoritative
                    // over the sub-source's own plugin.json. After the
                    // recursive meld, find the just-registered sub-source
                    // by its computed name and overwrite any fields the
                    // entry supplies (entry wins when both supply a value).
                    // spec: CLI-216 -- the sub-meld above already took its
                    // reading; this only re-derives the name to find it.
                    if let Ok(mut sub_spec) = parse_spec_quiet(&repo_spec)
                        && {
                            // spec: STO-58 -- the sub-source was melded under the
                            // entry name as its alias, so its identity is `@<name>`.
                            sub_spec.apply_alias(Some(entry_name.clone()));
                            true
                        }
                        && let Some(sub) = st
                            .registry
                            .sources
                            .iter_mut()
                            .find(|s| s.name == sub_spec.name)
                    {
                        // Always tag as ClaudeMarketplace regardless of
                        // what the sub-source's own plugin.json says.
                        sub.origin = Some(ManifestOrigin::ClaudeMarketplace);
                        if entry_version.is_some() {
                            sub.plugin_version = entry_version;
                        }
                        if entry_description.is_some() {
                            sub.description = entry_description.map(|d| strip_ansi(&d));
                        }
                    }
                }
                Err(e) if git::is_auth_failure(&e) => {
                    // No on_auth_failure is defined for marketplace
                    // entries (no curator config); an auth failure
                    // propagates as a generic error.
                    return Err(e);
                }
                // spec: HOOK-172 -- as in the loop above, a hook stop is not
                // a clone failure.
                Err(e) if e.is_hook_stop() => return Err(e),
                // spec: DSC-79 -- a non-auth clone failure of a marketplace
                // sub-source is skipped with a warning, mirroring the
                // [discover].sources loop above.
                Err(e) => {
                    // spec: STO-58 -- the sub-source registers under the entry
                    // name as its alias, so resolve its identity with that alias.
                    // spec: CLI-216 -- quiet: naming a clone that already failed.
                    let sub_name = parse_spec_quiet(&repo_spec)
                        .map(|mut s| {
                            s.apply_alias(Some(entry_name.clone()));
                            s.name
                        })
                        .unwrap_or_else(|_| entry_name.clone());
                    // spec: DSC-79/DSC-70 -- a failure after the sub-source is
                    // already registered originates from a descendant; propagate.
                    if st.registry.find(&sub_name).is_some() {
                        return Err(e);
                    }
                    for line in clone_failure_lines(&sub_name, &e) {
                        eprintln!("{line}");
                    }
                    st.skipped.push(SkippedEntry {
                        source: sub_name,
                        reason: nested_skip_reason(&e),
                    });
                    nested_clone_failures += 1;
                    continue;
                }
            }
        }
    }

    // spec: DSC-80 -- when the primary source is exclusively a curator (a catalog
    // scan of its own directory yields zero items) and every nested source failed
    // to register, registering a source with no discoverable items is not useful;
    // hard-fail. Only relevant when at least one nested source failed to clone; a
    // primary with its own items, or with any nested source that registered
    // (added > 1), succeeds. The primary/top-level source's own clone failure is a
    // separate hard error handled before the nested loop.
    if nested_clone_failures > 0
        && added == 1
        && let Some(primary) = st.registry.find(&super_source_name)
        // spec: CLI-213 -- a single-source lookup, so it must not degrade: a
        // `LinkedSourceGone` primary would scan as empty here and be reported as
        // "every nested source failed and the curator has nothing of its own",
        // which names the wrong cause.
        && scan_one(paths, primary)?.is_empty()
    {
        return Err(MindError::CuratorAllNestedFailed {
            super_source: super_source_name.to_string(),
        });
    }

    Ok(added)
}

/// The registry identity for a repo spec under a consumer alias (STO-58):
/// `host/owner/repo[#path]` plus a trailing `@<alias>`. This is the key
/// `is_melded`/`remeld` look up, so `--as <prefix>` selects (or creates) the
/// `host/owner/repo@<prefix>` instance rather than the bare repo. `Some("")`
/// (the `--as ''` no-prefix override) resolves to the bare identity, so it names
/// the same instance as `None`.
pub fn instance_name(repo: &str, alias: Option<&str>) -> Result<String> {
    // spec: CLI-216 -- naming an instance answers a question ("which instance
    // does this spec select?"); it never clones. `meld_recursive`'s parse is the
    // one that decides a reading, and it carries the CLI-215 note. Without this,
    // the dispatcher's two identity calls (`instance_name` for the post-meld
    // steps and `is_melded` for the routing) printed the note twice more.
    let mut source = parse_spec_quiet(repo)?;
    source.apply_alias(alias.map(str::to_string));
    Ok(source.name)
}

/// True when the repo spec, under the given consumer alias, resolves to an
/// already-registered source instance (STO-58).
pub fn is_melded(paths: &Paths, repo: &str, alias: Option<&str>) -> Result<bool> {
    let name = instance_name(repo, alias)?;
    Ok(Registry::load(paths)?.find(&name).is_some())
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
