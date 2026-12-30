//! Re-pinning a registered source.

use super::*;
use crate::commands::source_meta::{Listings, SourceMeta};

/// Re-pin an already-registered source (CLI-209): resolve the caller's
/// `--pin` request against the source's currently recorded pin (the base
/// point a bare `--pin HEAD` freezes, via `resolve_checkout_pin` -- the same
/// resolution `meld_recursive` performs at a first meld), re-check-out the
/// existing clone at the resolved point (or, for a source that is still
/// linked -- local and never pinned -- clone a fresh snapshot into the
/// sources tree, mirroring `meld_recursive`'s Step 3/4, so the live working
/// tree is never touched), and record the resolved pin and commit.
///
/// Transactional in the same spirit as `meld_recursive` (CLI-18): every git
/// operation runs BEFORE any field on the registered `Source` is mutated or
/// the registry is saved, so a resolution/clone failure (a bad ref, a network
/// error) leaves the source's pin, commit, and clone dir exactly as they
/// were. The POL-11/POL-20 allowlist and require-pinned gates are
/// re-evaluated here exactly as they are at a first meld, so a source whose
/// identity fell out of policy since it was melded cannot be silently
/// re-pinned around the gate.
pub(crate) fn repin_source(paths: &Paths, source_name: &str, pin: PinRequest) -> Result<()> {
    let out = crate::render::ctx();
    // spec: POL-3 -- load once; Err = invalid policy (fail closed via `?`),
    // None = unmanaged, inert.
    let policy = paths.settings().policy()?;
    let mut registry = Registry::load(paths)?;
    let Some(source) = registry.find(source_name) else {
        // The caller only invokes this after confirming the source is
        // registered (`is_melded`); nothing to do if it vanished underneath.
        return Ok(());
    };

    // spec: CLI-209/POL-11 -- the allowlist gate applies to a re-pin exactly
    // as it does at a first meld (meld_recursive's POL-36 check).
    if let Some(policy) = policy.as_ref() {
        let identity = source.base_identity();
        let allowed = policy.allow_matches(&identity);
        if policy.lock() && !allowed {
            return Err(crate::commands::shared::refuse_not_allowed(paths, identity));
        }
        if !policy.lock() && !allowed {
            // POL-13: with lock off, allow is advisory; warn but proceed.
            eprintln!(
                "warning: source '{identity}' is not in the managed policy's allowlist (advisory; not enforced because [sources].lock is false)"
            );
        }
    }

    let old_pin = source.pin.clone();
    let old_commit = source.commit.clone();
    let url = source.url.clone();
    let is_local = source.is_local();
    let full_history = source.full_history;

    let (checkout_pin, freeze) = resolve_checkout_pin(pin, old_pin.clone());

    // spec: CLI-209/POL-20 -- the require-pinned gate applies identically to a
    // re-pin: a floating point (default/follow-branch) is forbidden unless the
    // request freezes it.
    if let Some(policy) = policy.as_ref()
        && !freeze
        && policy.forbids_unpinned(&checkout_pin)
    {
        return Err(MindError::UnpinnedSourceForbidden {
            identity: source_name.to_string(),
        });
    }

    // The target clone dir for a PINNED instance of this source. Stable
    // regardless of which specific pin is in effect (the sources-tree leaf
    // depends only on the identity alias, STO-59), so it can be computed
    // before the checkout runs. Force `is_linked() == false` on the probe so
    // a currently-linked local source's target resolves to the sources-tree
    // clone path, not its live working tree (mirrors meld_recursive Step 3);
    // a first-time local pin therefore clones a NEW directory rather than
    // touching the working tree the (still-linked) `url` points at.
    let mut probe = source.clone();
    if is_local {
        probe.pin = Pin::Ref(String::new());
    }
    let target = clone_dir_checked(paths, &probe)?;
    // spec: CLI-274
    if is_local && !git::has_clone(&target) {
        git::require_repo_root(std::path::Path::new(&url))?;
    }

    // spec: VER-80 -- a re-pin to a range resolves it the way a first meld
    // does, reading release-tags from the default branch (VER-3): the clone's
    // origin tip, or the working tree of a still-linked local source.
    let checkout_pin = match checkout_pin {
        Pin::Version(vp) => {
            let meta = if git::has_clone(&target) {
                match git::default_branch_mind_toml(&url, &target)? {
                    Some(text) => crate::discovery::mindfile::release_meta_from_text(
                        &text,
                        &target.join("mind.toml"),
                    )?,
                    None => crate::discovery::mindfile::ReleaseMeta::default(),
                }
            } else {
                let root = std::path::Path::new(&url);
                let toml_path = root.join("mind.toml");
                // spec: VER-5
                match MindToml::load_tip(root)? {
                    Some(m) => {
                        crate::discovery::mindfile::ReleaseMeta::from_source(&m.source, &toml_path)?
                    }
                    None => crate::discovery::mindfile::ReleaseMeta::default(),
                }
            };
            let template = meta.template.unwrap_or(crate::version::Template::Default);
            let yanked = meta.yanked;
            let vp = crate::source::VersionPin {
                recommended: meta.recommended,
                auto_update: meta.auto_update,
                ..vp
            };
            let mut res = resolve_version(source_name, &url, &vp, &template, &yanked)?;
            if git::has_clone(&target) {
                fit_min_mind_version(source_name, &url, &target, true, &mut res)?;
            } else if is_local {
                fit_min_mind_version(
                    source_name,
                    &url,
                    std::path::Path::new(&url),
                    false,
                    &mut res,
                )?;
            }
            match &res.selected {
                Some(rel) => Pin::Version(filled_version_pin(&vp, rel, &res)),
                None => return Err(no_matching_release(source_name, &vp, &res)),
            }
        }
        other => other,
    };

    // Resolve/check out at the new point WITHOUT mutating the registered
    // `Source` yet (CLI-18): a failure here leaves `pin`/`commit`/the clone
    // exactly as they were.
    if git::has_clone(&target) {
        git::sync_to_pin(&url, &target, &checkout_pin)?;
    } else {
        // First pin on a linked local source (or a missing clone dir): clone
        // fresh; the live working tree at `url` is never touched.
        if target.exists() {
            crate::paths::remove_tree(&target).map_err(|e| MindError::io(&target, e))?;
        }
        if let Some(parent) = target.parent() {
            crate::paths::mkdir_p(parent)?;
        }
        if let Err(e) = git::clone_at(&url, &target, &checkout_pin) {
            let _ = crate::paths::remove_tree(&target);
            return Err(e);
        }
    }
    // spec: DSC-121 -- a re-pin may clone afresh (a first pin on a linked
    // local source), so honor --full-history here too. `target` is always a
    // sources-tree clone, never the user's working tree.
    if full_history {
        git::deepen(&url, &target)?;
    }
    let resolved_commit = git::head_commit(&url, &target)?;
    // spec: CLI-200 -- a freeze always persists the resolved commit as an
    // immutable ref, same as a first meld's freeze (Step 4).
    let final_pin = if freeze {
        Pin::Ref(resolved_commit.clone())
    } else {
        checkout_pin
    };
    let changed = old_pin != final_pin || old_commit.as_deref() != Some(resolved_commit.as_str());

    let listings = Listings::read(paths, &registry);
    // Only now, after the checkout succeeded, persist the result.
    let Some(source) = registry.sources.iter_mut().find(|s| s.name == source_name) else {
        return Ok(());
    };
    source.pin = final_pin.clone();
    source.commit = Some(resolved_commit);
    // spec: DSC-94 MKT-6 -- B4: sanitize at the sync-time re-read too.
    let note = SourceMeta::read(source, &target, listings.entry(source), true)?
        .apply_to_melded(source, &target);
    registry.save(paths)?;

    if !out.json {
        // spec: DSC-95
        let source_name = strip_ansi(source_name);
        if changed {
            println!(
                "{} re-pinned {source_name} {} -> {}",
                out.ok(),
                pin_description(&old_pin),
                pin_description(&final_pin),
            );
        } else {
            println!(
                "{} {source_name} already pinned to {}",
                out.bullet(),
                pin_description(&final_pin),
            );
        }
    }
    if let Some(note) = note {
        crate::render::note(note);
    }
    Ok(())
}
