//! Profile selection through learn, re-meld, and curated sources.

use super::*;

/// What changing one profile of a melded source would do, for the probe
/// TUI's confirm modal (TUI-78): the effective keys enabling `profile` would
/// install, or the keys disabling it would forget plus the keys kept for a
/// dependent (DEP-60). Read-only; the change itself runs through
/// [`learn_source_profiles`] / [`forget_source_profile`].
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct ProfileChangePreview {
    pub install: Vec<String>,
    pub remove: Vec<String>,
    pub kept: Vec<String>,
}

/// The effective keys `learn <source> --profile <each of profiles>` would
/// install (PROF-17): for the TUI's Enable and Install-enabled confirms
/// (TUI-78, TUI-79). Read-only.
pub(crate) fn profiles_install_preview(
    paths: &Paths,
    source_name: &str,
    profiles: &[String],
) -> Result<ProfileChangePreview> {
    let selection = crate::profile::Selection {
        include_default: false,
        named: profiles.to_vec(),
        all: false,
    };
    let req = ProfileInstall {
        source_name,
        selection: &selection,
        learn_patterns: &[],
        only_missing_from_snapshot: false,
        replace: false,
    };
    let plan = plan_profile_install(paths, &req)?;
    Ok(ProfileChangePreview {
        install: plan.pending.iter().map(|k| strip_ansi(k)).collect(),
        ..ProfileChangePreview::default()
    })
}

/// Preview enabling (`enable`) or disabling `profile` on `source_name`
/// (TUI-78, PROF-17, PROF-25). Disabling a profile that is not enabled
/// previews nothing.
pub(crate) fn profile_change_preview(
    paths: &Paths,
    source_name: &str,
    profile: &str,
    enable: bool,
) -> Result<ProfileChangePreview> {
    let registry = Registry::load(paths)?;
    let Some(source) = registry.find(source_name) else {
        return Err(MindError::SourceNotFound {
            name: source_name.to_string(),
            near: Vec::new(),
        });
    };
    if enable {
        return profiles_install_preview(paths, source_name, &[profile.to_string()]);
    }
    if !source.profiles.iter().flatten().any(|p| p == profile) {
        return Ok(ProfileChangePreview::default());
    }
    let d = resolve_profile_disable(paths, &registry, source, profile, false)?;
    Ok(ProfileChangePreview {
        install: Vec::new(),
        remove: d.remove.iter().map(|k| strip_ansi(k)).collect(),
        kept: d.kept.iter().map(|(k, _)| strip_ansi(k)).collect(),
    })
}

/// `learn <source> --profile <NAME>` / `--all-profiles` (PROF-17): install the
/// selected profiles' expansion for an already-melded source and add them to
/// its recorded set. `source_ref` is a CLI-36 source selector. The gate is
/// `learn`'s: `--dry-run` previews, and a closure that adds dependencies is
/// shown and confirmed (default no) unless `--yes`.
// spec: PROF-17 PROF-18
pub fn learn_source_profiles(
    paths: &Paths,
    source_ref: &str,
    selection: &crate::profile::Selection,
    dry_run: bool,
    flow: InstallFlow,
) -> Result<()> {
    let source_name = resolve_profile_source(paths, source_ref)?;
    if let Some(skipped) = skip_if_not_allowed(paths, &source_name)? {
        if json_mode() {
            let outcome = if dry_run { "dry-run" } else { "no-op" };
            let mut result = MutationResult::new("learn", &source_name, outcome);
            result.skipped = vec![skipped];
            return print_json(&result);
        }
        return Ok(());
    }
    let req = ProfileInstall {
        source_name: &source_name,
        selection,
        learn_patterns: &[],
        only_missing_from_snapshot: false,
        replace: false,
    };
    // spec: PROF-35
    print_profile_progress(paths, &source_name, selection);
    let plan = plan_profile_install(paths, &req)?;
    let out = crate::render::ctx();
    let result = |outcome: &'static str, installed: Vec<String>| {
        let mut r = MutationResult::new("learn", &source_name, outcome);
        r.installed = installed.iter().map(|k| strip_ansi(k)).collect();
        r.profiles = Some(plan.all_enabled.clone());
        r
    };
    if !out.json {
        print_profile_header(&source_name, &plan);
    }
    if plan.enabled.is_empty() {
        // `--all-profiles` on a source that declares none.
        if out.json {
            return print_json(&result("up-to-date", Vec::new()));
        }
        println!(
            "note: {} declares no profiles; nothing to do",
            strip_ansi(&source_name)
        );
        return Ok(());
    }
    if dry_run {
        if out.json {
            return print_json(&result("dry-run", plan.pending.clone()));
        }
        // spec: CLI-157
        if plan.pending.is_empty() {
            println!("already installed; nothing to do");
            return Ok(());
        }
        return print_profile_preview(paths, &plan);
    }
    if plan.pending.is_empty() {
        apply_profile_plan(paths, &source_name, &plan, flow, out.json)?;
        if out.json {
            return print_json(&result("up-to-date", Vec::new()));
        }
        println!("already installed; nothing to do");
        return Ok(());
    }
    // spec: DEP-31 -- the dependency-closure confirmation, as for any learn.
    if !plan.trees.is_empty() && !flow.yes {
        if out.json {
            return Err(MindError::ConfirmationRequired {
                action: format!(
                    "installing the dependency closure of profile(s) {} of '{}'",
                    plan.enabled.join(", "),
                    strip_ansi(&source_name)
                ),
            });
        }
        for tree in &plan.trees {
            print!("{tree}");
        }
        if !confirm("install this dependency closure?")? {
            println!("cancelled; nothing installed");
            return Ok(());
        }
    }
    let installed = apply_profile_plan(
        paths,
        &source_name,
        &plan,
        InstallFlow { yes: true, ..flow },
        out.json,
    )?;
    if out.json {
        return print_json(&result("installed", installed));
    }
    Ok(())
}

/// Report a source a locked policy does not allow, whose profiles `learn`
/// leaves alone. `None` when it may install.
// spec: POL-12 POL-76
fn skip_if_not_allowed(paths: &Paths, source_name: &str) -> Result<Option<SkippedEntry>> {
    let policy = paths.settings().policy()?;
    let registry = Registry::load(paths)?;
    if registry
        .find(source_name)
        .is_none_or(|s| crate::policy::admits(policy.as_ref(), s))
    {
        return Ok(None);
    }
    crate::render::warn(format!(
        "skipping {}: {NOT_ALLOWED}",
        strip_ansi(source_name)
    ));
    Ok(Some(SkippedEntry::not_allowed(source_name)))
}

/// The selection a re-meld applies (PROF-16, PROF-40), or `None` to keep the
/// CLI-12 install-all path, paired with whether applying it replaces the
/// recorded set. A profile flag, a profile-tracked source, or a source
/// declaring `default` routes through profiles. On a tracked source, profile
/// flags replace the recorded set, computed as a first meld computes it
/// (`default` unless `--no-default-profile`, plus `--profile`); with no flag
/// the recorded set is re-enabled as it is, `default` only when recorded, and
/// recorded names the source no longer declares are left to `upgrade`
/// (PROF-24).
pub(in crate::commands) fn remeld_profile_selection(
    paths: &Paths,
    source_name: &str,
    flags: Option<&crate::profile::Selection>,
) -> Result<Option<(crate::profile::Selection, bool)>> {
    let registry = Registry::load(paths)?;
    let Some(source) = registry.find(source_name) else {
        return Ok(None);
    };
    let table = source_profile_table(paths, source)?;
    let tracked = source.is_profile_tracked();
    let has_default = table
        .as_ref()
        .is_some_and(|t| t.contains_key(crate::profile::DEFAULT));
    if flags.is_none() && !tracked && !has_default {
        return Ok(None);
    }
    // spec: PROF-40 -- profile flags on a tracked source name its whole set.
    if let Some(sel) = flags
        && tracked
    {
        return Ok(Some((sel.clone(), true)));
    }
    let mut sel = flags.cloned().unwrap_or(crate::profile::Selection {
        include_default: true,
        named: Vec::new(),
        all: false,
    });
    if tracked {
        sel.include_default = false;
        for p in source.profiles.iter().flatten() {
            let declared = table.as_ref().is_some_and(|t| t.contains_key(p));
            if declared && !sel.named.contains(p) {
                sel.named.push(p.clone());
            }
        }
    }
    Ok(Some((sel, false)))
}

/// The curator-entry form of the profile flags (PROF-26), or `None` to keep
/// the DSC-58/62 install path: an entry naming `profiles`, or an
/// `install = true` entry whose nested source declares `default` (or that
/// opts out with `default-profile = false`). A profile name the nested source
/// does not declare is `BadReference` naming the curator.
pub(in crate::commands) fn curated_profile_selection(
    paths: &Paths,
    registry: &Registry,
    entry: &crate::discovery::mindfile::NestedSource,
    nested_name: &str,
    curator: &str,
) -> Result<Option<crate::profile::Selection>> {
    let Some(source) = registry.find(nested_name) else {
        return Ok(None);
    };
    Ok(curated_profile_route(paths, source, entry, curator)?.map(|(sel, _)| sel))
}

/// The routing rule behind [`curated_profile_selection`], for a registered
/// `source` (PROF-26, PROF-27): `None` keeps the DSC-58/62 path; otherwise the
/// entry's selection and the enabled set it resolves to. Shared with `curate`
/// so meld and curate route an entry identically. An undeclared profile name
/// is `BadReference` naming the curator.
pub(crate) fn curated_profile_route(
    paths: &Paths,
    source: &crate::source::Source,
    entry: &crate::discovery::mindfile::NestedSource,
    curator: &str,
) -> Result<Option<(crate::profile::Selection, Vec<String>)>> {
    let table = source_profile_table(paths, source)?;
    let Some(sel) = curated_route_selection(table.as_ref(), entry) else {
        return Ok(None);
    };
    // spec: PROF-26 PROF-27 -- an undeclared name is BadReference.
    let enabled =
        crate::profile::enabled_set_for_curator(table.as_ref(), &sel, &source.name, curator)?;
    Ok(Some((sel, enabled)))
}

/// The PROF-26 routing rule against the nested source's `table`: the entry's
/// selection when it routes through profiles (it names `profiles`, or it is an
/// `install = true` entry whose source declares `default` or that opts out
/// with `default-profile = false`), else `None`.
pub(super) fn curated_route_selection(
    table: Option<&crate::profile::ProfileTable>,
    entry: &crate::discovery::mindfile::NestedSource,
) -> Option<crate::profile::Selection> {
    let names_profiles = entry.profiles.as_ref().is_some_and(|p| !p.is_empty());
    let has_default = table.is_some_and(|t| t.contains_key(crate::profile::DEFAULT));
    let via_install = entry.install && (has_default || entry.default_profile == Some(false));
    (names_profiles || via_install).then(|| crate::profile::Selection::from_nested(entry))
}

/// The profile install a meld is followed by, so the source's install hooks
/// see the selection it applies (HOOK-142).
pub(crate) enum MeldProfiles<'a> {
    /// No profile install follows (`--register-only`, absorb, a policy
    /// auto-meld, a sync re-walk).
    None,
    /// The consumer's own meld: the flags, plus the PROF-13 picker when they
    /// are absent and the source declares no `default`. `picked` receives the
    /// selection when the meld routes through profiles (PROF-9, PROF-12,
    /// PROF-13), so the caller does not ask twice.
    Consumer {
        selection: crate::profile::Selection,
        flags_given: bool,
        learning: bool,
        yes: bool,
        picked: Option<crate::profile::Selection>,
    },
    /// A curator's `[discover].sources` entry (PROF-26).
    Curated(&'a crate::discovery::mindfile::NestedSource),
}

impl MeldProfiles<'_> {
    /// Resolve the source hook environment for `source_name` against its
    /// `table` (HOOK-142), running the PROF-13 picker for a consumer meld.
    pub(in crate::commands) fn hook_env(
        &mut self,
        source_name: &str,
        table: Option<&crate::profile::ProfileTable>,
        gate: crate::hook::Gate,
    ) -> Result<crate::hook::HookEnv> {
        let selection = match self {
            MeldProfiles::None => None,
            MeldProfiles::Consumer {
                selection,
                flags_given,
                learning,
                yes,
                picked,
            } => {
                let routes =
                    *flags_given || table.is_some_and(|t| t.contains_key(crate::profile::DEFAULT));
                *picked = if routes {
                    Some(selection.clone())
                } else {
                    pick_profiles_from(source_name, table, *learning || *yes)?
                };
                picked.clone()
            }
            MeldProfiles::Curated(entry) => curated_route_selection(table, entry),
        };
        Ok(meld_hook_env(table, selection.as_ref(), None, gate))
    }
}

/// A curator entry's `install-items` that name a real item of the nested
/// source, as bare `kind:name` patterns, so they union with the entry's
/// profiles (PROF-26) under the same silent-skip rule DSC-62 applies.
pub(in crate::commands) fn curated_install_item_patterns(
    paths: &Paths,
    registry: &Registry,
    nested_name: &str,
    refs: Option<&Vec<String>>,
) -> Result<Vec<String>> {
    let Some(refs) = refs.filter(|r| !r.is_empty()) else {
        return Ok(Vec::new());
    };
    let Some(source) = registry.find(nested_name) else {
        return Ok(Vec::new());
    };
    let items = catalog::scan(paths, &single(source))?;
    Ok(select_by_bare_refs(&items, refs)
        .into_iter()
        .map(|it| format!("{}:{}", it.kind.as_str(), it.name))
        .collect())
}

/// A by-name `learn <item>` marks an installed item explicit (PROF-20), so
/// disabling its profiles later keeps it. A glob or `--all` selection is not
/// by name. Resolution misses are ignored: `learn` itself already reported.
pub fn mark_learned_explicit(paths: &Paths, item_ref: &str) -> Result<()> {
    // spec: PROF-20
    let Ok(parsed) = parse_item_ref(item_ref) else {
        return Ok(());
    };
    if is_glob(&parsed.name) {
        return Ok(());
    }
    // Nothing carries a profile reason: nothing to mark, so skip the scan.
    let manifest = Manifest::load(paths)?;
    if manifest.items.values().all(|i| i.profiles.is_empty()) {
        return Ok(());
    }
    let registry = Registry::load(paths)?;
    let (items, _) = catalog::scan_melded(paths, &registry);
    let Ok(item) = resolve(&items, &parsed, registry.sources.len()) else {
        return Ok(());
    };
    match InstalledIndex::new(&manifest, &items).get(item) {
        Some(installed) => mark_item_explicit(
            paths,
            &LearnTarget {
                source: item.source.clone(),
                key: installed.key().into(),
            },
        ),
        None => Ok(()),
    }
}

/// [`mark_learned_explicit`] for the installed item `item.key`. One of another
/// source stays as it is.
// spec: PROF-20
pub(crate) fn mark_item_explicit(paths: &Paths, item: &LearnTarget) -> Result<()> {
    let mut manifest = Manifest::load(paths)?;
    if let Some(entry) = manifest.items.get_mut(&item.key)
        && entry.source == item.source
    {
        let was = entry.explicit;
        crate::profile::mark_explicit(entry);
        if entry.explicit != was {
            manifest.save(paths)?;
        }
    }
    Ok(())
}
