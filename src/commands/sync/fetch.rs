//! Fetch each in-scope source and record its new commit.

use super::*;

/// What the per-source fetch did.
pub(super) struct Fetched {
    pub(super) synced: usize,
    /// Names of the sources whose fetch failed.
    pub(super) failures: Vec<String>,
    /// The sources a locked policy does not allow, left as they were.
    pub(super) skipped: Vec<SkippedEntry>,
}

/// Fetch every source in scope in parallel (CLI-248), then report and record
/// the results in registry order. A per-source failure does not abort the run:
/// whatever progress was made is saved, and the failures are returned.
pub(super) fn fetch_sources(
    env: &SyncEnv<'_>,
    registry: &mut Registry,
    in_scope: &impl Fn(&str) -> bool,
) -> Result<Fetched> {
    let out = crate::render::ctx();
    let SyncEnv { paths, policy, .. } = *env;
    let mut failures: Vec<String> = Vec::new();
    let mut synced = 0usize;
    let mut skipped: Vec<SkippedEntry> = Vec::new();
    // POL-12: with the allowlist locked, a source whose identity is no longer
    // allowed is not synced.
    let blocked = |source: &crate::source::Source| !crate::policy::admits(policy, source);
    // spec: CLI-248 -- fetch every source in scope in parallel up front; the
    // loop below reports and records the results in registry order.
    let to_sync: Vec<&crate::source::Source> = registry
        .sources
        .iter()
        .filter(|s| in_scope(&s.name) && !blocked(s))
        .collect();
    let mut results = refresh_sources(paths, &to_sync).into_iter();
    let listings = Listings::read(paths, registry);
    for source in &mut registry.sources {
        // spec: CLI-231 -- skip sources outside a `[source]` selector's scope.
        if !in_scope(&source.name) {
            continue;
        }
        // POL-12: report a blocked source and skip it (the rest still sync).
        if blocked(source) {
            // spec: DSC-95
            crate::render::warn(format!(
                "skipping {}: {NOT_ALLOWED}",
                strip_ansi(&source.name)
            ));
            skipped.push(SkippedEntry::not_allowed(&source.name));
            continue;
        }
        let Some(fetched) = results.next() else {
            break;
        };
        if !out.json {
            print!("{} syncing {} ... ", out.bullet(), strip_ansi(&source.name));
            let _ = std::io::stdout().flush();
        }
        let refreshed = fetched.and_then(|(new_commit, pin)| {
            let changed = source.commit != new_commit;
            // spec: DSC-94 MKT-6 -- B4: sanitize at the sync-time re-read too.
            let meta = SourceMeta::read(
                source,
                &source.clone_dir(paths),
                listings.entry(source),
                false,
            )?;
            Ok((new_commit, changed, meta, pin))
        });
        match refreshed {
            Ok((new_commit, changed, meta, pin)) => {
                source.pin = pin;
                source.commit = new_commit;
                let note = meta.apply_to_melded(source, &source.clone_dir(paths));
                synced += 1;
                if !out.json {
                    let label = if changed {
                        out.green("updated")
                    } else {
                        out.dim("up to date")
                    };
                    println!("{} ({})", label, short(source.run_commit()));
                }
                if let Some(note) = note {
                    crate::render::note(note);
                }
            }
            Err(e) => {
                if !out.json {
                    println!("{}", out.red("failed"));
                }
                // spec: CLI-54 -- under `--json` too, where the error envelope
                // only counts the failures.
                // spec: CLI-186 -- sanitize git stderr before printing to
                // prevent ANSI/bidi injection from a hostile remote.
                let safe_e = strip_ansi_lines(e.to_string().trim_end());
                eprintln!("  {} {}: {safe_e}", out.err(), strip_ansi(&source.name));
                // spec: CLI-177, CLI-178 -- auth and proxy hints on a direct
                // per-source sync git failure, mirroring the meld top-level hints.
                if git::is_auth_failure(&e) && !source.is_local() {
                    for line in git::auth_hint_lines(&source.ssh_url()) {
                        eprintln!("{line}");
                    }
                } else if git::is_proxy_failure(&e) {
                    for line in git::proxy_hint_lines() {
                        eprintln!("{line}");
                    }
                }
                failures.push(source.name.clone());
            }
        }
    }
    // Save the progress made before reporting any failure, so the recorded
    // commits stay consistent with what is on disk.
    registry.save(paths)?;
    Ok(Fetched {
        synced,
        failures,
        skipped,
    })
}
