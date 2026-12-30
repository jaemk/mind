//! The policy's auto-meld provisioning pass (POL-32), run before the fetch.

use super::*;
use crate::source::Pin;

/// Meld each `auto-meld` entry of the managed policy not already registered,
/// re-pin one whose declared pin drifted, and install its items when the entry
/// asks to. Failures are soft (POL-34): they are recorded in `tally` and the
/// rest of the sync still runs.
pub(super) fn provision_auto_meld(
    env: &SyncEnv<'_>,
    policy: &crate::policy::Policy,
    registry: &mut Registry,
    tally: &mut Tally,
) -> Result<()> {
    let out = crate::render::ctx();
    let SyncEnv {
        paths, prefer_ssh, ..
    } = *env;
    let Tally {
        skipped: sync_skipped,
        provision_failures,
        provisioned_keys,
    } = tally;
    paths.ensure_layout()?;
    let mut visited = HashSet::new();
    let mut provisioned = 0usize;
    for am in policy.auto_meld() {
        // Determine which of three outcomes this entry reaches, computing
        // whether the source ends this sync registered.  Using a labeled block
        // lets all three branches fall through to the common install pass below
        // rather than `continue`-ing past it.
        //
        //   - registered at declared pin (POL-32)  -> confirmed registered
        //   - registered at different pin (POL-55) -> re-pinned, confirmed registered
        //   - not yet registered                   -> meld_recursive -> registered or failure
        //
        // (meld_recursive also skips a same-URL duplicate, but checking here
        // avoids the clone attempt and the "melding ..." chatter.)
        let source_registered: bool = 'registered: {
            // spec: CLI-216 -- "is this policy entry already registered?" is
            // a question; the meld_recursive call below is what decides a
            // reading and clones.
            if let Ok(spec) = parse_spec_quiet(&am.repo).map(|s| registry.as_registered(s))
                && let Some(src) = registry.sources.iter_mut().find(|s| s.name == spec.name)
            {
                // spec: POL-34 STO-105 -- the entry passed `allow`, but the
                // spelling this source is melded under does not, so nothing
                // would fetch it or install from it.
                if !policy.admits(&src.base_identity()) {
                    let e = MindError::AutoMeldSpelling {
                        identity: strip_ansi(&src.name),
                    };
                    warn_failed(&am.repo, &e);
                    provision_failures.push(am.repo.clone());
                    break 'registered false;
                }
                let old_pin = src.pin.clone();
                // spec: VER-101
                if same_declared_pin(&old_pin, &am.pin) {
                    // spec: POL-32 -- already at the declared pin; confirmed registered.
                    break 'registered true;
                }
                // spec: POL-55 -- pin drift: update the recorded pin so the
                // per-source sync fetch below lands the new ref.
                src.pin = am.pin.clone();
                // spec: CLI-55 -- a ref that names a branch or a tag stays at
                // the commit on record, which is still the old pin's.
                if matches!(&src.pin, Pin::Ref(name) if !git::is_full_sha(name)) {
                    src.commit = None;
                }
                provisioned += 1; // mark registry dirty to trigger save below
                if !out.json {
                    println!(
                        "  {} re-pinned {} {} -> {}",
                        out.ok(),
                        spec.name,
                        pin_description(&old_pin),
                        pin_description(&am.pin),
                    );
                }
                break 'registered true;
            }
            // spec: POL-34 -- soft-fail: warn and continue so already-melded
            // sources still sync; record the failure for the final exit-code check.
            // spec: POL-35 -- snapshot registry length before the call so any
            // sources pushed by a partially-failing meld_recursive can be rolled
            // back, preventing a subsequent save from persisting a partial entry.
            let snapshot_len = registry.sources.len();
            // Not top-level: skip (not error) if a same-URL entry is already
            // present. No install hook, curator, or item link; provisioned by
            // policy, not by a curator (STO-82).
            match meld_recursive(
                &mut MeldState {
                    paths,
                    registry,
                    visited: &mut visited,
                    policy: Some(policy),
                    // auto-meld is non-TTY, so its hooks take the HOOK-22 skip path
                    accept: crate::hook::Accept::default(),
                    prefer_ssh,
                    skipped: sync_skipped,
                    accept_newer_mind: false, // spec: DSC-116 -- no one to ask; refuse
                },
                MeldRequest {
                    consumer_pin: PinRequest::Follow(am.pin.clone()), // POL-55: apply the policy pin verbatim
                    yes: true, // auto-meld is non-interactive (no collision prompt)
                    ..MeldRequest::new(&am.repo, &mut MeldProfiles::None)
                },
            ) {
                Ok(n) => {
                    provisioned += n;
                    break 'registered true;
                }
                Err(e) => {
                    // spec: POL-35 -- roll back any partial registry push from
                    // this entry so the save below does not persist it.
                    registry.sources.truncate(snapshot_len);
                    warn_failed(&am.repo, &e);
                    provision_failures.push(am.repo.clone());
                    break 'registered false;
                }
            }
        };
        // spec: POL-58 -- install pass: runs for ALL registered outcomes
        // (fresh meld, same-pin idempotent confirmation, or re-pin reconciliation)
        // so a machine that was register-only and later gains `install = true`
        // converges on the next sync.  The per-item skip inside
        // `install_provisioned_items` (`installed.contains(&key)`) makes repeat
        // syncs idempotent: already-installed items are skipped without error.
        if am.install && source_registered {
            // spec: CLI-216 -- identity of an entry that is already melded.
            if let Ok(spec) = parse_spec_quiet(&am.repo).map(|s| registry.as_registered(s)) {
                // Save the registry first so the install pass can read
                // the newly registered source from disk.
                if provisioned > 0 {
                    if let Err(e) = registry.save(paths) {
                        provision_failures.push(am.repo.clone());
                        eprintln!(
                            "  {} auto-meld registry save failed before install for '{}': {e}",
                            out.warn(),
                            strip_ansi(&am.repo)
                        );
                        provisioned = 0; // reset so we don't double-save
                        continue;
                    }
                    provisioned = 0; // already saved
                }
                // spec: POL-60 -- per-item failures are soft: warn,
                // record, continue; do not abort remaining items or
                // other sources.
                let (keys, item_failures) =
                    install_provisioned_items(paths, &spec.name, am.run_build_hooks);
                // spec: CLI-217 -- folded into sync's ONE result object
                // below instead of each item emitting its own.
                provisioned_keys.extend(keys);
                for (key, e) in item_failures {
                    eprintln!(
                        "  {} auto-meld item install failed for '{}' ({key}): {}",
                        out.warn(),
                        strip_ansi(&am.repo),
                        strip_ansi_lines(e.to_string().trim_end())
                    );
                    provision_failures.push(format!("{}:{}", am.repo, key));
                }
            }
        }
    }
    if provisioned > 0 {
        registry.save(paths)?;
    }
    Ok(())
}

/// Name the `auto-meld` entry for `repo` that could not be provisioned, and why.
// spec: POL-34 CLI-54 -- under `--json` too.
fn warn_failed(repo: &str, e: &MindError) {
    eprintln!(
        "  {} auto-meld provisioning failed for '{}': {}",
        crate::render::ctx().warn(),
        strip_ansi(repo),
        strip_ansi_lines(e.to_string().trim_end())
    );
}
