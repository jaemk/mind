//! Installing the sources a curator lists, and the sub-sources of a marketplace.

use std::path::{Path, PathBuf};

use super::*;
use crate::discovery::mindfile::NestedSource;
use crate::source::Source;

/// One source a curator lists: an entry of its `[discover].sources`, or an
/// external plugin of its marketplace (MKT-7).
pub(crate) struct ListedSource {
    /// How the source is registered. A plugin's is the equivalent entry
    /// ([`plugin_manifest::MarketplaceEntry::as_nested`]).
    pub(crate) entry: NestedSource,
    /// The marketplace entry, for a plugin.
    pub(crate) plugin: Option<plugin_manifest::MarketplaceEntry>,
    /// The manifest that lists it.
    pub(crate) manifest: PathBuf,
}

impl ListedSource {
    /// The `[discover].sources` entries of the `mind.toml` read from `path`.
    pub(super) fn from_mindfile(mindfile: Option<MindToml>, path: &Path) -> Vec<ListedSource> {
        mindfile
            .and_then(|m| m.discover)
            .map(|d| d.sources)
            .unwrap_or_default()
            .into_iter()
            .map(|entry| ListedSource {
                entry,
                plugin: None,
                manifest: path.to_path_buf(),
            })
            .collect()
    }

    /// The source a marketplace entry at `path` lists, `None` for one that is
    /// not an external plugin. An invalid one may be, so it is one that
    /// [`Self::source`] refuses.
    // spec: MKT-29
    pub(super) fn from_plugin(
        plugin: plugin_manifest::MarketplaceEntry,
        path: &Path,
    ) -> Option<ListedSource> {
        let entry = match &plugin.source {
            plugin_manifest::PluginSource::Invalid { .. } => NestedSource {
                source: plugin.name.clone(),
                ..NestedSource::default()
            },
            _ => plugin.as_nested()?,
        };
        Some(ListedSource {
            entry,
            plugin: Some(plugin),
            manifest: path.to_path_buf(),
        })
    }

    /// The source the entry registers. Its pin is the one an item link's URL, or
    /// a plugin's `ref`, names; the entry's own directive is
    /// [`NestedSource::pin_directive`].
    // spec: STO-58 DSC-78 MKT-19
    // spec: CLI-216 -- quiet: naming the source an entry stands for is a
    // question, not a decision to clone.
    pub(crate) fn source(&self) -> Result<Source> {
        self.refuse_invalid()?;
        let mut source = parse_spec_quiet(&self.entry.source)?;
        source.apply_alias(self.entry.namespace.clone());
        if let Some(plugin) = &self.plugin {
            plugin.apply_to(&mut source);
        }
        Ok(source)
    }

    /// Refuse a marketplace entry that is invalid.
    fn refuse_invalid(&self) -> Result<()> {
        match self.plugin.as_ref().map(|p| &p.source) {
            Some(plugin_manifest::PluginSource::Invalid { why }) => Err(MindError::Manifest {
                path: self.manifest.clone(),
                msg: why.clone(),
            }),
            _ => Ok(()),
        }
    }

    /// Refuse an entry that contradicts itself or has a value `mind` cannot
    /// read.
    // spec: DSC-64 DSC-100 DSC-41 HOOK-3 MKT-29
    pub(crate) fn check(&self) -> Result<()> {
        self.refuse_invalid()?;
        self.entry.validate(&self.manifest)?;
        self.entry.item_kind(&self.manifest)?;
        curated_config_for(&self.entry, &self.manifest)?;
        Ok(())
    }

    /// The name the source registers under, or the entry's text when that does
    /// not parse.
    pub(in crate::commands) fn name(&self) -> String {
        self.source()
            .map_or_else(|_| self.entry.source.clone(), |s| s.name)
    }
}

/// Every source `source` curates: its `[discover].sources` entries, then the
/// external plugins of its marketplace.
pub(crate) fn listed_sources(paths: &Paths, source: &Source) -> Result<Vec<ListedSource>> {
    let mut listed = discover_sources(paths, source)?;
    listed.extend(marketplace_sources(paths, source)?);
    Ok(listed)
}

/// The `[discover].sources` entries of `source`.
pub(crate) fn discover_sources(paths: &Paths, source: &Source) -> Result<Vec<ListedSource>> {
    // spec: LNK-8 MKT-19 -- one item or plugin of a repo curates nothing.
    if !source.is_whole_repo() {
        return Ok(Vec::new());
    }
    let clone = source.clone_dir(paths);
    Ok(ListedSource::from_mindfile(
        MindToml::load(&clone)?,
        &clone.join("mind.toml"),
    ))
}

/// The external plugins the marketplace of `source` lists (MKT-7), and its
/// invalid entries. The in-repo ones are items of the source itself (MKT-14).
/// Empty when the source has no
/// marketplace manifest, or an authoritative `mind.toml` suppresses it (MKT-2).
pub(crate) fn marketplace_sources(paths: &Paths, source: &Source) -> Result<Vec<ListedSource>> {
    // spec: LNK-8 MKT-19 -- one item or plugin of a repo curates nothing.
    if !source.is_whole_repo() {
        return Ok(Vec::new());
    }
    let clone = source.clone_dir(paths);
    if MindToml::load(&clone)?.is_some_and(|m| m.is_authoritative()) {
        return Ok(Vec::new());
    }
    let Some(mp) = plugin_manifest::find_marketplace_manifest(&clone) else {
        return Ok(Vec::new());
    };
    Ok(plugin_manifest::load_marketplace_manifest(&mp)?
        .into_entries()
        .into_iter()
        .filter_map(|plugin| ListedSource::from_plugin(plugin, &mp))
        .collect())
}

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
/// Under `--json` every install is silent, and what it installed is in
/// `result`, the meld's ONE object (CLI-156), with the sources that failed; in
/// text mode it is left alone.
///
/// A source whose items cannot be installed, or whose own list does not read,
/// does not stop the ones after it; its error is returned once the chain is done.
// spec: DSC-131
pub(super) fn install_curated_sources(
    paths: &Paths,
    super_name: &str,
    all: bool,
    flow: InstallFlow,
    result: &mut MutationResult,
) -> Result<()> {
    walk_curated(paths, super_name, all, flow, None, result)
}

/// [`install_curated_sources`] for a meld that selected nothing of the source
/// itself. With nobody to ask it leaves the items its curated sources would
/// have been asked about, and says so.
// spec: CLI-306
pub(super) fn install_curated_if_asked(
    paths: &Paths,
    super_name: &str,
    flow: InstallFlow,
    result: &mut MutationResult,
) -> Result<()> {
    let mut left = 0;
    walk_curated(paths, super_name, false, flow, Some(&mut left), result)?;
    if left > 0 {
        let name = crate::sanitize::shell_quote(&strip_ansi(super_name));
        crate::render::note(format!(
            "note: {left} item(s) of the sources it lists are not installed; run `mind meld \
             {name} --no-default-profile --yes` to install them"
        ));
    }
    Ok(())
}

/// Walk the chain. An install that needs an answer nobody is there to give
/// stops it, or adds its items to `left` when that is given.
fn walk_curated(
    paths: &Paths,
    super_name: &str,
    all: bool,
    flow: InstallFlow,
    mut left: Option<&mut usize>,
    result: &mut MutationResult,
) -> Result<()> {
    let registry = Registry::load(paths)?;
    let mut visited: HashSet<String> = HashSet::from([super_name.to_string()]);
    let mut queue: Vec<String> = vec![super_name.to_string()];
    let mut failures: Vec<(String, MindError)> = Vec::new();
    let mut stopped = false;
    'chain: while let Some(name) = queue.pop() {
        let Some(source) = registry.find(&name) else {
            continue;
        };
        let listed = match listed_sources(paths, source) {
            Ok(listed) => listed,
            Err(e) => {
                failures.push((name, e));
                continue;
            }
        };
        // spec: MKT-7 -- a marketplace's plugins have no install directive, so
        // they install only under `all`, as DSC-54 has it for any entry.
        for listed in listed {
            let spec = listed.source().ok();
            let Some(source) = spec.and_then(|s| registry.listed_by(&name, &s)) else {
                continue;
            };
            let ns = &listed.entry;
            if !visited.insert(source.name.clone()) {
                continue; // already seen (cycle guard / diamond dedup)
            }
            // spec: HOOK-21 HOOK-183 -- the curator's hooks, held back for the
            // plan, may have been aborted in it or in the one before.
            if meld_aborted() {
                break 'chain;
            }
            match install_listed(paths, &registry, &name, &source.name, ns, all, flow) {
                Ok(keys) => result.add_installed(&keys),
                Err(MindError::MeldUnconfirmed { pending, .. }) if left.is_some() => {
                    if let Some(left) = left.as_deref_mut() {
                        *left += pending.unwrap_or_default();
                    }
                }
                Err(e) => {
                    // spec: HOOK-172 CLI-306
                    stopped = e.is_hook_stop() || e.is_meld_unconfirmed();
                    failures.push((source.name.clone(), e));
                    if stopped {
                        break 'chain;
                    }
                }
            }
            queue.push(source.name.clone());
        }
    }
    result.failed = failures
        .iter()
        .map(|(source, e)| source_error_json(source, e))
        .collect();
    chain_result(failures, stopped)
}

/// Install what the entry `ns` of `curator` declares for the registered source
/// `source`, or everything it offers under `all` (DSC-55 > DSC-62 > DSC-58).
fn install_listed(
    paths: &Paths,
    registry: &Registry,
    curator: &str,
    source: &str,
    ns: &NestedSource,
    all: bool,
    flow: InstallFlow,
) -> Result<Vec<String>> {
    if all {
        return install_source_items(paths, source, flow);
    }
    if let Some(selection) = curated_profile_selection(paths, registry, ns, source, curator)? {
        // spec: PROF-26 -- the entry's profiles / default-profile apply like the
        // flags; `install-items` joins the batch.
        let patterns =
            curated_install_item_patterns(paths, registry, source, ns.install_items.as_ref())?;
        let req = ProfileInstall {
            source_name: source,
            selection: &selection,
            learn_patterns: &patterns,
            only_missing_from_snapshot: false,
            replace: false,
        };
        return Ok(install_source_profiles(paths, &req, flow)?.installed_keys);
    }
    match &ns.install_items {
        // DSC-62: the named subset; an empty list is like `install = false`.
        Some(refs) => install_source_items_subset(paths, source, refs, flow),
        None if ns.install => install_source_items(paths, source, flow),
        None => Ok(Vec::new()),
    }
}

/// The error of the sources that failed: the error itself when there is one, or
/// the last when it stopped the chain, after a line for each before it. Else a
/// count, after a line for each.
// spec: DSC-131
fn chain_result(mut failures: Vec<(String, MindError)>, stopped: bool) -> Result<()> {
    if (stopped || failures.len() < 2)
        && let Some((_, e)) = failures.pop()
    {
        name_failures(&failures);
        return Err(e);
    }
    if failures.is_empty() {
        return Ok(());
    }
    name_failures(&failures);
    Err(MindError::CuratedInstallFailed {
        failed: failures.len(),
    })
}

/// A line on stderr for each source that failed, with its error.
// spec: DSC-131
fn name_failures(failures: &[(String, MindError)]) {
    for (source, e) in failures {
        eprintln!(
            "  {} install failed for '{}': {}",
            crate::render::ctx().warn(),
            strip_ansi(source),
            strip_ansi_lines(e.to_string().trim_end())
        );
    }
}
