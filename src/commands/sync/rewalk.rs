//! The DSC-57 / MKT-7 re-walk: meld nested and marketplace sources newly
//! listed by a registered source.

use super::*;

/// Re-walk each registered source's refreshed `[discover].sources` and
/// marketplace manifest, and meld any newly listed source not already
/// registered. Register-only (the DSC-54 default) and cycle-safe by the DSC-38
/// guards. Only adds; a nested source dropped upstream stays registered.
pub(super) fn rewalk_nested(
    env: &SyncEnv<'_>,
    registry: &mut Registry,
    sync_skipped: &mut Vec<SkippedEntry>,
) -> Result<()> {
    // Read before the registry is borrowed for melding. A list that does not
    // read was reported when its source was melded.
    let listed: Vec<(String, ListedSource)> = registry
        .sources
        .iter()
        .flat_map(|curator| {
            let entries = discover_sources(env.paths, curator).unwrap_or_default();
            // spec: MKT-20 -- the meld reported an entry mind cannot fetch. An
            // invalid one is here, for the check below.
            let plugins = marketplace_sources(env.paths, curator).unwrap_or_default();
            entries
                .into_iter()
                .chain(plugins)
                .map(|source| (curator.name.clone(), source))
        })
        .collect();
    let discovered = meld_new(env, registry, sync_skipped, &listed)?;
    if discovered > 0 {
        registry.save(env.paths)?;
    }
    Ok(())
}

/// Meld each listed source not already registered, given with its curator.
/// Returns how many sources that added.
fn meld_new(
    env: &SyncEnv<'_>,
    registry: &mut Registry,
    sync_skipped: &mut Vec<SkippedEntry>,
    listed: &[(String, ListedSource)],
) -> Result<usize> {
    let SyncEnv {
        paths,
        policy,
        prefer_ssh,
    } = *env;
    // Seed the cycle guard with every registered source so an existing one
    // is skipped without a clone attempt (same identity+URL key as
    // meld_recursive).
    let mut visited: HashSet<String> = registry
        .sources
        .iter()
        .map(|s| format!("{}|{}", s.name, s.url))
        .collect();
    let mut st = MeldState {
        paths,
        registry,
        visited: &mut visited,
        policy,
        // sync is non-TTY: its hooks take the HOOK-22 skip path
        accept: crate::hook::Accept::default(),
        prefer_ssh,
        skipped: sync_skipped,
        accept_newer_mind: false, // spec: DSC-116 -- no one to ask; refuse
    };
    let mut discovered = 0usize;
    for (curator, source) in listed {
        // spec: STO-58
        if source
            .source()
            .is_ok_and(|s| st.registry.find(&s.name).is_some())
        {
            continue;
        }
        // spec: DSC-57 -- a meld of the curator refuses such an entry. One added
        // since costs only itself.
        if let Err(e) = source.check() {
            eprintln!(
                "  warning: skipping '{}': {}",
                strip_ansi(&source.name()),
                strip_ansi(&e.to_string())
            );
            st.skipped
                .push(SkippedEntry::new(source.name(), "entry-invalid"));
            continue;
        }
        // Non-interactive, and nothing is installed (DSC-54). There is no DSC-80
        // guard: the curator is registered already.
        let profiles = &mut MeldProfiles::None;
        let melded = meld_listed(&mut st, curator, source, profiles, true, &HashSet::new())?;
        if let ListedMeld::Registered(added) = melded {
            discovered += added;
        }
    }
    Ok(discovered)
}
