//! Phase two of a direct meld: apply the discovery overrides, scan the tree,
//! and report what was found.

use super::*;
use crate::discovery::catalog::CatalogItem;
use crate::discovery::mindfile::MindToml;
use crate::source::Source;
use std::path::Path;

/// The consumer's discovery overrides and prompts for one source.
pub(super) struct Overrides {
    pub(super) roots: Vec<String>,
    pub(super) add_roots: Vec<String>,
    pub(super) flat_skills: bool,
    pub(super) top_level: bool,
    pub(super) yes: bool,
}

/// Check the source's version gate, apply the overrides, scan, resolve name
/// collisions, and print the meld summary. Returns whether the source's
/// `mind.toml` is authoritative.
pub(super) fn scan_and_report(
    st: &MeldState<'_>,
    acquired: &mut Acquired,
    overrides: Overrides,
) -> Result<bool> {
    let paths = st.paths;
    let out = crate::render::ctx();
    let Acquired {
        source,
        dir,
        mindfile,
        curated,
        apply_curated,
        ..
    } = acquired;
    let mindfile = mindfile.as_ref();
    let top_level = overrides.top_level;
    let yes = overrides.yes;

    gate_newer_mind(st, source, dir, mindfile, yes)?;
    let is_authoritative = mindfile.is_some_and(|m| m.is_authoritative());
    if !out.json {
        note_ignored_manifest(source, dir, mindfile, &overrides);
    }
    apply_overrides(
        source,
        apply_curated.then_some(&*curated),
        overrides,
        is_authoritative,
    );

    // Scan before registering. If the source is rejected here (e.g. the
    // version gate, DSC-40), the clone is removed so no orphan is left on disk.
    let mut items = scan_or_discard(paths, source, dir)?;
    if top_level && offer_declared_prefix(source, mindfile, &items)? {
        items = scan_or_discard(paths, source, dir)?;
    }
    // spec: NS-41 -- ahead of the NS-43 refusal, whose namespace remedy does not
    // reach an agent.
    warn_link_conflicts(paths, &items);
    // NS-43: only a top-level `meld` is checked; the caller controls curated
    // nested sources.
    if top_level && resolve_collisions(paths, source, dir, &items, yes)? {
        items = scan_or_discard(paths, source, dir)?;
    }

    warn_forged_namespaces(&items); // spec: DSC-99 advisory
    warn_unguarded_references(&items);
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
            .and_then(|m| m.discover.as_ref())
            .is_some_and(|d| !d.sources.is_empty());
        let unexplained_empty = items.is_empty()
            && top_level
            && !is_authoritative
            && !curates_other_sources
            && !has_plugin_manifest(dir);
        print_summary(source, items.len(), unexplained_empty);
        note_new_instance(st.registry, source);
    }

    // MKT-4: for a single-plugin source, report any unsupported component kinds
    // (hooks, mcp servers, etc.) that were silently dropped. This is advisory and
    // never a silent drop: the user sees a count so they are not misled into
    // thinking the plugin is fully represented. Only for plugin.json sources
    // (not marketplace catalogs, not convention-discovered sources).
    if !is_authoritative && !out.json && plugin_manifest::find_plugin_manifest(dir).is_some() {
        let skipped_comps = catalog::plugin_skipped_components(dir);
        if let Some(summary) = skipped_comps.summary() {
            println!("note: {summary}");
        }
    }
    Ok(is_authoritative)
}

/// Remove the clone of a source being rejected. Uses `is_linked` (not
/// `is_local`) so a pinned-local clone, which is NOT a linked working tree, is
/// also cleaned up (CLI-18, CLI-27).
fn discard(source: &Source, dir: &Path) {
    if !source.is_linked() {
        let _ = std::fs::remove_dir_all(dir);
    }
}

fn scan_or_discard(paths: &Paths, source: &Source, dir: &Path) -> Result<Vec<CatalogItem>> {
    catalog::scan(paths, &single(source)).inspect_err(|_| discard(source, dir))
}

// spec: DSC-116 -- a source that declares a newer `min-mind-version` may not
// work under this binary. Warn and ask before registering it; with no terminal
// to ask on, only an explicit `--yes` carries on.
fn gate_newer_mind(
    st: &MeldState<'_>,
    source: &Source,
    dir: &Path,
    mindfile: Option<&MindToml>,
    yes: bool,
) -> Result<()> {
    let Some(required) = crate::discovery::mindfile::unmet_min_version(mindfile) else {
        return Ok(());
    };
    let required = required.to_string();
    let accept_newer_mind = st.accept_newer_mind;
    // `--json` is non-interactive (LIFE-45): a prompt would corrupt its stdout.
    let interactive = !yes && !json_mode() && crate::hook::is_tty();
    if accept_newer_mind || interactive {
        eprintln!("{}", catalog::newer_mind_warning(&source.name, &required));
        catalog::first_version_warning(&source.name);
    }
    let proceed = accept_newer_mind
        || (interactive && confirm(&format!("continue melding {} anyway?", source.name))?);
    if proceed {
        return Ok(());
    }
    discard(source, dir);
    Err(MindError::IncompatibleVersion {
        source_name: source.name.clone(),
        required,
        running: env!("CARGO_PKG_VERSION").to_string(),
    })
}

fn has_plugin_manifest(dir: &Path) -> bool {
    plugin_manifest::find_plugin_manifest(dir).is_some()
        || plugin_manifest::find_marketplace_manifest(dir).is_some()
}

// MKT-2/MKT-15: when an own-item source-discovery directive is in effect, the
// plugin-manifest's own-item layer is suppressed. Emit an advisory note so the
// user is not surprised to find the manifest ignored. Both plugin.json and
// marketplace.json trigger the note; catalog/ stays quiet and leaves reporting
// here. Three distinct cases:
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
fn note_ignored_manifest(
    source: &Source,
    dir: &Path,
    mindfile: Option<&MindToml>,
    overrides: &Overrides,
) {
    let is_authoritative = mindfile.is_some_and(|m| m.is_authoritative());
    let declares_scan_layout = mindfile.is_some_and(|m| m.declares_scan_layout());
    let consumer_scan_layout = !overrides.roots.is_empty() || overrides.flat_skills;
    if !(is_authoritative || declares_scan_layout || consumer_scan_layout)
        || !has_plugin_manifest(dir)
    {
        return;
    }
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

/// Persist the consumer's `--root`, `--flat-skills`, and `--add-root` overrides,
/// or the curator's where there are none. `curated` is `Some` only while the
/// DSC-60 gate is open, which means the source is not authoritative.
fn apply_overrides(
    source: &mut Source,
    curated: Option<&CuratedConfig>,
    overrides: Overrides,
    is_authoritative: bool,
) {
    let out = crate::render::ctx();
    let ignored = |flag: &str, name: &str| {
        if !out.json {
            println!("note: {name} uses an authoritative mind.toml; {flag} is ignored");
        }
    };
    // STO-17, DSC-51.
    if !overrides.roots.is_empty() {
        if is_authoritative {
            ignored("--root", &source.name); // spec: DSC-52
        } else {
            source.roots = Some(overrides.roots);
        }
    } else if let Some(roots) = curated.and_then(|c| c.roots.as_ref()) {
        // DSC-61: curator-supplied roots govern convention discovery just like
        // a source's own [source].roots (DSC-50).
        source.roots = Some(roots.clone());
    }

    // STO-44, DSC-75.
    if overrides.flat_skills {
        if is_authoritative {
            ignored("--flat-skills", &source.name); // spec: DSC-76
        } else {
            source.flat_skills = true;
        }
    } else if curated.is_some_and(|c| c.flat_skills) {
        // spec: DSC-77 / DSC-60
        source.flat_skills = true;
    }

    // spec: DSC-84 / STO-55 -- the consumer's --add-root roots compose with
    // whatever layer is authoritative (manifest, authoritative mind.toml, or
    // convention), so unlike --root there is no ignored/suppressed note to
    // print. Root validation happens in the scan (InvalidRoot).
    if !overrides.add_roots.is_empty() {
        source.add_roots = Some(overrides.add_roots);
    } else if let Some(add_roots) = curated.and_then(|c| c.add_roots.as_ref()) {
        // spec: DSC-88 -- unlike a direct consumer `--add-root`, a CURATOR's
        // `add-roots` (from a `[discover].sources` entry) is gated by DSC-60
        // exactly like `roots`/`flat-skills`/hooks. Without this gate a curator
        // could reach into a nested source's authoritative export list (DSC-3)
        // and surface everything it deliberately did not export.
        source.add_roots = Some(add_roots.clone());
    }
}

/// CLI-24: a source that declares `[source].namespace` and was not melded with an
/// explicit `--namespace` prefix prompts (interactively) whether to namespace its items
/// under that prefix. `items` were scanned with no alias, so their effective
/// names already reflect the declared prefix; show them so the choice is
/// concrete. The choice becomes the source alias. Returns whether it changed, so
/// the caller re-scans. Non-interactive runs accept the declared prefix as-is
/// (alias stays None).
fn offer_declared_prefix(
    source: &mut Source,
    mindfile: Option<&MindToml>,
    items: &[CatalogItem],
) -> Result<bool> {
    if source.alias.is_some() || !crate::hook::is_tty() {
        return Ok(false);
    }
    let Some(declared) = mindfile
        .and_then(|m| m.source.prefix.clone())
        .filter(|p| !p.is_empty())
    else {
        return Ok(false);
    };
    let preview = if items.is_empty() {
        String::new()
    } else {
        // spec: DSC-95 -- sanitize each name before joining (not the composed
        // preview afterward): an unterminated escape in one name would
        // otherwise consume the rest of the joined list.
        let names: Vec<String> = items.iter().map(|it| it.display_key()).collect();
        format!("\n  items would install as: {}", names.join(", "))
    };
    let answer = prompt_line(&format!(
        "{} suggests the prefix '{declared}'.{preview}\n  use it? [Y]es / type a different prefix / [n]o prefix: ",
        source.name
    ))?;
    set_prefix(source, crate::namespace::prefix_choice(&answer))
}

/// Make a prefix typed at a prompt the source's alias, returning whether it
/// changed.
fn set_prefix(source: &mut Source, chosen: Option<String>) -> Result<bool> {
    // NS-25: a custom prefix typed at the prompt is held to the same rule.
    if let Some(c) = &chosen {
        crate::namespace::validate_prefix(c)?;
    }
    let changed = chosen != source.alias;
    if changed {
        source.alias = chosen;
    }
    Ok(changed)
}

/// The `(kind, effective name, installed source)` of each item another source
/// already installed under a name `items` would take.
fn installed_conflicts(
    manifest: &crate::manifest::Manifest,
    source: &Source,
    items: &[CatalogItem],
) -> Vec<(String, String, String)> {
    manifest
        .items
        .values()
        // Agents are handled separately by NS-41; the same source is a
        // re-meld or upgrade.
        .filter(|entry| entry.kind != crate::kind::ItemKind::Agent && entry.source != source.name)
        .filter(|entry| {
            items
                .iter()
                .any(|it| it.kind == entry.kind && it.effective_name() == entry.name.as_str())
        })
        .map(|entry| {
            (
                entry.kind.as_str().to_string(),
                entry.name.as_str().to_string(),
                entry.source.clone(),
            )
        })
        .collect()
}

/// NS-43: the cross-source skill/rule/tool collision check. Returns whether a
/// prefix chosen to resolve a collision changed the alias, so the caller
/// re-scans.
fn resolve_collisions(
    paths: &Paths,
    source: &mut Source,
    dir: &Path,
    items: &[CatalogItem],
    yes: bool,
) -> Result<bool> {
    let manifest = crate::manifest::Manifest::load(paths)?;
    let conflicts = installed_conflicts(&manifest, source, items);
    if conflicts.is_empty() {
        return Ok(false);
    }
    let suggested = suggested_namespace(&source.url);
    // spec: NS-43 NS-44 NS-45 -- interactive only on a real TTY AND without
    // --yes; otherwise a hard error.
    if crate::hook::is_tty() && !yes {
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
        if let CollisionAnswer::Prefix(chosen) = parse_collision_answer(&answer, &suggested) {
            return set_prefix(source, Some(chosen).filter(|c| !c.is_empty()));
        }
    }
    discard(source, dir);
    Err(MindError::SkillCollision {
        conflicts,
        suggested,
    })
}

fn print_summary(source: &Source, count: usize, unexplained_empty: bool) {
    let out = crate::render::ctx();
    if unexplained_empty {
        println!("{} melded {} (0 item(s))", out.warn(), source.name);
        println!(
            "  no items found by convention scanning \
             (skills/<name>/SKILL.md, agents/<name>.md, rules/<name>.md, \
             commands/<name>.md, workflows/<name>.js, \
             tools/<name>/); if your layout differs, use --root <dir>, \
             --add-root <dir>, or --flat-skills"
        );
    } else {
        println!("{} melded {} ({count} item(s))", out.ok(), source.name);
    }
}

// spec: STO-60 -- when this meld forks a NEW aliased instance (STO-58) of a repo
// that already has one or more melded instances, say so plainly: the trailing
// `@<alias>` is otherwise the sole signal that a coexisting instance (a second
// clone) was registered rather than an existing source's prefix being changed.
// The registry does not yet contain this source, so a prior entry sharing the
// base identity means a genuine fork.
fn note_new_instance(registry: &crate::source::Registry, source: &Source) {
    if source.as_alias.as_deref().is_none_or(str::is_empty) {
        return;
    }
    let base = source.base_identity();
    // spec: STO-63 -- name the actual registered instance(s) sharing this base
    // identity, not the bare base itself: when every pre-existing instance is
    // aliased, the bare `host/owner/repo` never appears in the registry and is
    // not a name `unmeld` (or anything else) can resolve.
    let existing: Vec<&str> = registry
        .sources
        .iter()
        .filter(|s| s.base_identity() == base)
        .map(|s| s.name.as_str())
        .collect();
    if existing.is_empty() {
        return;
    }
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
