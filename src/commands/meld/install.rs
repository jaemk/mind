//! Phase three of a direct meld: run the source's install hooks and record
//! where its plugin manifest came from.

use super::*;

/// Run the install hooks (HOOK-50..60) and record the manifest origin.
/// Returns `false` when the user aborted at a hook prompt, in which case
/// nothing is registered.
pub(super) fn run_hooks_and_record_origin(
    acquired: &mut Acquired,
    profiles: &mut MeldProfiles<'_>,
    install_hook: Option<String>,
    accept: crate::hook::Accept,
    top_level: bool,
    is_authoritative: bool,
) -> Result<bool> {
    let curated_hooks = std::mem::take(&mut acquired.curated_hooks);
    let Acquired {
        source,
        dir,
        mindfile,
        toml_path,
        ..
    } = acquired;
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
        source,
        InstallHookRun {
            clone_dir: dir,
            mindfile,
            toml_path,
            install_override: install_hook.as_deref(),
            accept,
            force_rerun: false,
            // DSC-61: curator-supplied hooks (when applied) run through the same
            // disclosure/safety-prompt/non-TTY-skip path as a source's own hooks.
            extra_hooks: curated_hooks,
            hook_env: &hook_env,
            defer,
        },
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
            return Ok(false);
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
        if let Some(plugin_path) = plugin_manifest::find_plugin_manifest(dir) {
            source.origin = Some(ManifestOrigin::ClaudePlugin);
            if let Ok(pm) = plugin_manifest::load_plugin_manifest(&plugin_path) {
                source.plugin_version = pm.version;
                if source.description.is_none() {
                    source.description = pm.description.map(|d| strip_ansi(&d));
                }
            }
        } else if plugin_manifest::find_marketplace_manifest(dir).is_some() {
            // The marketplace-level origin; per-entry origins are set below (Section C)
            // after each sub-source is recursively melded.
            source.origin = Some(ManifestOrigin::ClaudeMarketplace);
        }
    }
    Ok(true)
}
