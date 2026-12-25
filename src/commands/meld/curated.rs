//! Installing the sources a curator lists, and the sub-sources of a marketplace.

use super::*;

/// Install the items of the registered sources a super-source curates, walking
/// its transitive `[discover].sources` chain. The whole chain is always traversed
/// (so a deeper `install = true` or `install-items` is reached), but a given
/// nested source's items are offered for install only when:
///
/// - `all` is set (`meld --recursive`, DSC-55): install everything, or
/// - the entry has `install-items = [...]` (DSC-62): install exactly that subset, or
/// - the entry has `install = true` (DSC-58): install all of the nested source.
///
/// When `install-items` is present it governs; when absent `install` governs.
/// Reads each source's clone `mind.toml`; cycle-safe via a visited set; only
/// touches registered sources.
///
/// Under `--json` every install is silent and the installed keys are returned,
/// so the meld dispatcher folds them into ONE object (CLI-156); in text mode
/// the list is empty.
pub(crate) fn install_curated_sources(
    paths: &Paths,
    super_name: &str,
    all: bool,
    flow: InstallFlow,
) -> Result<Vec<String>> {
    // spec: HOOK-183 -- an aborted plan stops the meld before the chain.
    if meld_aborted() {
        return Ok(Vec::new());
    }
    let registry = Registry::load(paths)?;
    let mut visited: HashSet<String> = HashSet::from([super_name.to_string()]);
    let mut queue: Vec<String> = vec![super_name.to_string()];
    let mut all_keys: Vec<String> = Vec::new();
    while let Some(name) = queue.pop() {
        let Some(source) = registry.find(&name) else {
            continue;
        };
        // spec: LNK-8 -- an item-link instance curates nothing.
        if source.item_path.is_some() {
            continue;
        }
        let nested = MindToml::load(&source.clone_dir(paths))?
            .and_then(|m| m.discover)
            .map(|d| d.sources)
            .unwrap_or_default();
        for ns in nested {
            // spec: CLI-216 -- the install walk only resolves already-registered
            // identities; it clones nothing, so it must not repeat the CLI-215
            // note the melding parse already printed for this same entry.
            let Ok(mut spec) = parse_spec_quiet(&ns.source) else {
                continue;
            };
            // spec: STO-58 -- the nested source was melded under this entry's
            // effective alias (DSC-78), so its registered identity carries the
            // `@<alias>` suffix; resolve against that, not the bare name.
            spec.apply_alias(ns.namespace.clone());
            if !visited.insert(spec.name.clone()) {
                continue; // already seen (cycle guard / diamond dedup)
            }
            if registry.find(&spec.name).is_some() {
                // Traverse every nested source, but install according to the
                // directive in effect (DSC-55 > DSC-62 > DSC-58):
                // - `all` (--recursive): install everything
                // - `install_items` Some(list): install exactly that subset
                //   (empty list = install nothing, like install = false)
                // - `install = true`: install all of the nested source
                let keys = if all {
                    install_source_items(paths, &spec.name, flow)?.installed
                } else if let Some(selection) =
                    curated_profile_selection(paths, &registry, &ns, &spec.name, &name)?
                {
                    // spec: PROF-26 -- the entry's profiles / default-profile
                    // apply like the flags; `install-items` joins the batch.
                    let patterns = curated_install_item_patterns(
                        paths,
                        &registry,
                        &spec.name,
                        ns.install_items.as_ref(),
                    )?;
                    install_source_profiles(
                        paths,
                        &ProfileInstall {
                            source_name: &spec.name,
                            selection: &selection,
                            learn_patterns: &patterns,
                            only_missing_from_snapshot: false,
                            replace: false,
                        },
                        flow,
                    )?
                    .installed_keys
                } else if let Some(refs) = &ns.install_items {
                    // DSC-62: install_items governs; refs is the subset to offer.
                    install_source_items_subset(paths, &spec.name, refs, flow)?.installed
                } else if ns.install {
                    // DSC-58: install all of this nested source.
                    install_source_items(paths, &spec.name, flow)?.installed
                } else {
                    Vec::new()
                };
                all_keys.extend(keys);
                queue.push(spec.name);
            }
        }
        // MKT-7: a marketplace catalog is a curated super-source too. Its in-repo
        // plugins are offered for install on meld like the catalog's own items
        // (CLI-23); its external plugins are register-only unless `all`
        // (--recursive, DSC-55), mirroring the DSC-54 default for nested sources.
        for (spec, in_repo) in marketplace_subsources(paths, source)? {
            if !visited.insert(spec.name.clone()) {
                continue;
            }
            if registry.find(&spec.name).is_some() {
                if all || in_repo {
                    all_keys.extend(install_source_items(paths, &spec.name, flow)?.installed);
                }
                queue.push(spec.name);
            }
        }
    }
    Ok(all_keys)
}

/// Resolve the marketplace sub-sources a source curates (MKT-7): each
/// `.claude-plugin/marketplace.json` entry mapped to `(parsed source spec,
/// is_in_repo)`. Empty when the source has no marketplace manifest or an
/// authoritative `mind.toml` suppresses it (MKT-2). In-repo entries install by
/// default; external entries are register-only unless `--recursive`.
pub(crate) fn marketplace_subsources(
    paths: &Paths,
    source: &crate::source::Source,
) -> Result<Vec<(crate::source::Source, bool)>> {
    let clone = source.clone_dir(paths);
    if MindToml::load(&clone)?.is_some_and(|m| m.is_authoritative()) {
        return Ok(Vec::new());
    }
    let Some(mp) = plugin_manifest::find_marketplace_manifest(&clone) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for entry in plugin_manifest::load_marketplace_manifest(&mp)?.into_entries() {
        let in_repo = matches!(entry.source, plugin_manifest::PluginSource::InRepo { .. });
        // spec: CLI-216 -- resolving a marketplace entry to the identity it was
        // melded under; the meld already happened, so this parse is quiet.
        if let Some(spec) = marketplace_entry_spec(&entry, &clone)
            && let Ok(mut spec) = parse_spec_quiet(&spec)
        {
            // spec: STO-58/MKT-8 -- an external entry was melded under the entry
            // name as its alias, so its registered identity carries `@<name>`.
            spec.apply_alias(Some(entry.name.clone()));
            out.push((spec, in_repo));
        }
    }
    Ok(out)
}
