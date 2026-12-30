//! Phase three of a direct meld: run the source's install hooks and record
//! its metadata.

use super::*;
use crate::commands::source_meta::SourceMeta;

/// Run the install hooks (HOOK-50..60) and record the source's metadata.
/// Returns `false` when the user aborted at a hook prompt, in which case
/// nothing is registered. Then, and on error, the caller removes the clone.
pub(super) fn run_hooks_and_describe(
    acquired: &mut Acquired,
    profiles: &mut MeldProfiles<'_>,
    install_hook: Option<String>,
    accept: crate::hook::Accept,
    gate: crate::hook::Gate,
    top_level: bool,
    plugin: Option<&plugin_manifest::MarketplaceEntry>,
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
    // PROF-13 picker now) so the install hooks see it. An item link or a
    // plugin in a directory of its repo has no profiles (PROF-8, MKT-19).
    let hook_env = profiles.hook_env(
        &source.name,
        mindfile
            .as_ref()
            .filter(|_| source.is_whole_repo())
            .and_then(|m| m.profiles.as_ref()),
        gate,
    )?;
    // Install hooks (HOOK-50..60): the working tree is now checked out at the
    // resolved pin, so hooks run in the right tree. A fresh meld runs every
    // (as-yet-unrun) install hook.
    //
    // spec: HOOK-180 HOOK-183 -- an interactive top-level meld holds them back
    // and lists them in the plan it asks before installing, so no hook runs
    // before the user has seen what will install. A nested source registered
    // by a curator keeps its own prompt here.
    let defer = top_level && defers_meld_hooks(accept, gate);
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
            println!("aborted; nothing installed");
            return Ok(false);
        }
        // HOOK-30/HOOK-53: a hook failure fails the meld.
        Err(e) => return Err(e),
    }

    // spec: DSC-94 MKT-6 MKT-8 MKT-10
    SourceMeta::read(source, dir, plugin, true)?.apply(source);
    Ok(true)
}
