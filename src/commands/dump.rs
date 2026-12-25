//! Implementation of `mind dump` (DUMP-1 through DUMP-8).
//!
//! Writes a super-source `mind.toml` that reproduces the current melded and
//! installed state, so melding the output recreates the same source set and
//! install selection.

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;

use serde::Serialize;

use crate::discovery::catalog;
use crate::discovery::mindfile::MindToml;
use crate::error::{MindError, Result};
use crate::manifest::Manifest;
use crate::paths::Paths;
use crate::sanitize::strip_ansi;
use crate::source::{Registry, Source};

// ---------------------------------------------------------------------------
// Serializable shapes that round-trip through `toml::from_str::<MindToml>`.
// Field names match the serde renames in mindfile.rs exactly (deny_unknown_fields).
// ---------------------------------------------------------------------------

/// Top-level emitted document.
#[derive(Serialize)]
struct DumpDoc {
    source: DumpSource,
    discover: DumpDiscover,
}

/// `[source]` section of the emitted document.
#[derive(Serialize)]
struct DumpSource {
    description: String,
}

/// `[discover]` section of the emitted document.
#[derive(Serialize)]
struct DumpDiscover {
    sources: Vec<DumpEntry>,
}

/// One `[[discover.sources]]` entry in the emitted document.
///
/// Fields must match the serde renames of `mindfile::NestedSource` exactly so
/// `toml::from_str::<MindToml>` accepts the output (DUMP-7, DSC-30).
///
/// DUMP-1 / DUMP-4 / DSC-65: the pin is emitted as `pin-ref = <commit>` for
/// every source with a recorded commit, regardless of the source's pin kind.
/// This is the authoritative per-entry pin (DSC-65) that re-melding the output
/// will apply unconditionally. A source with no recorded commit (e.g. a
/// never-synced linked local source) emits no pin field.
#[derive(Serialize)]
struct DumpEntry {
    source: String,

    #[serde(rename = "namespace", skip_serializing_if = "Option::is_none")]
    namespace: Option<String>,

    /// An item link's explicit kind (LNK-23, DSC-100): emitted only when the
    /// instance recorded one (STO-81). A kind resolved from the containing
    /// directory or the file's frontmatter re-resolves identically from the
    /// pinned clone, so it is not emitted.
    #[serde(skip_serializing_if = "Option::is_none")]
    kind: Option<String>,

    #[serde(skip_serializing_if = "Option::is_none")]
    roots: Option<Vec<String>>,

    /// Consumer `--add-root` roots (STO-55, DUMP-11): emitted as `add-roots = [...]`
    /// when the source recorded them at meld time, so re-melding the output composes
    /// the same extra convention roots and reoffers the items they contribute.
    /// Absent when none. Mirrors how `roots` (DUMP-4) is emitted.
    #[serde(rename = "add-roots", skip_serializing_if = "Option::is_none")]
    add_roots: Option<Vec<String>>,

    /// Flat skill layout (DUMP-10): emitted as `flat-skills = true` when flat
    /// discovery is in effect for the source (the consumer override STO-44 or the
    /// source's own `[source].flat-skills`, DSC-74). Absent otherwise. Mirrors how
    /// `roots` (DUMP-4) is emitted.
    #[serde(rename = "flat-skills", skip_serializing_if = "Option::is_none")]
    flat_skills: Option<bool>,

    /// Pin: emit the recorded commit sha as `pin-ref` (DUMP-1, DUMP-4, DSC-65).
    /// Absent when no commit has been recorded for this source.
    #[serde(rename = "pin-ref", skip_serializing_if = "Option::is_none")]
    pin_ref: Option<String>,

    /// Under `--ranges`, a version-pinned source's range in place of
    /// `pin-ref` (VER-120).
    #[serde(rename = "pin-version", skip_serializing_if = "Option::is_none")]
    pin_version: Option<String>,

    /// A profile-tracked source's enabled profiles, `default` only when it is
    /// the only one (PROF-28).
    /// Never alongside `install = true`.
    #[serde(skip_serializing_if = "Option::is_none")]
    profiles: Option<Vec<String>>,

    /// `false` when a profile-tracked source has `default` disabled (PROF-28).
    #[serde(rename = "default-profile", skip_serializing_if = "Option::is_none")]
    default_profile: Option<bool>,

    // Exactly one of these two is emitted per entry (never both, never neither).
    // When install_items is Some the install bool is absent; when install_items
    // is None the bool is emitted. The filtering logic guarantees mutual
    // exclusion.
    #[serde(skip_serializing_if = "Option::is_none")]
    install: Option<bool>,

    #[serde(rename = "install-items", skip_serializing_if = "Option::is_none")]
    install_items: Option<Vec<String>>,

    /// The source's mind home when it is an extra home (HOME-10).
    #[serde(rename = "mind-home", skip_serializing_if = "Option::is_none")]
    mind_home: Option<String>,
}

// ---------------------------------------------------------------------------
// Public entry point
// ---------------------------------------------------------------------------

/// Run `mind dump`.
///
/// - `paths` - resolved paths for this invocation
/// - `output` - write to this file instead of stdout when `Some`
/// - `whole_sources` - when true, emit `install = true` for every source
///   regardless of what is actually installed (DUMP-3)
/// - `ranges` - when true, emit a version-pinned source's range as
///   `pin-version` instead of its commit (VER-120)
pub fn run(
    paths: &Paths,
    output: Option<PathBuf>,
    whole_sources: bool,
    ranges: bool,
) -> Result<()> {
    // spec: DUMP-1 DUMP-2 DUMP-3 DUMP-4 DUMP-5 DUMP-6 DUMP-7 DUMP-8 DUMP-9 LNK-13

    // DUMP-9: dump always writes TOML; --json has no effect on the output format.
    // Print a note to stderr so the caller is not confused by the TOML output.
    if crate::render::ctx().json {
        eprintln!("note: --json does not apply to dump; output is always TOML");
    }

    let registry = Registry::load(paths)?;
    let manifest = Manifest::load(paths)?;

    // spec: DUMP-8 — with no melded sources, emit a valid super-source whose
    // [discover].sources is empty, and exit 0.
    let entries = build_entries(paths, &registry, &manifest, whole_sources, ranges)?;
    warn_unmelded(&registry, &manifest);

    let doc = DumpDoc {
        source: DumpSource {
            description: "Generated by `mind dump`. Meld this file to reproduce the recorded \
                          source set and install selection."
                .to_string(),
        },
        discover: DumpDiscover { sources: entries },
    };

    let text = toml::to_string(&doc).map_err(|e| MindError::TomlWrite {
        path: output.clone().unwrap_or_else(|| PathBuf::from("<stdout>")),
        source: e,
    })?;

    match output {
        // spec: DUMP-1 — stdout by default
        None => {
            crate::output::document(text.as_bytes());
            Ok(())
        }
        Some(path) => {
            // spec: DUMP-1 — --output <path>
            std::fs::write(&path, &text).map_err(|e| MindError::io(&path, e))
        }
    }
}

// ---------------------------------------------------------------------------
// Core logic
// ---------------------------------------------------------------------------

/// Warn about the installed items no entry can list, because their source is
/// not melded.
// spec: DUMP-13
fn warn_unmelded(registry: &Registry, manifest: &Manifest) {
    let left: Vec<String> = manifest
        .items
        .values()
        .filter(|i| registry.find(&i.source).is_none())
        .map(|i| i.display_key())
        .collect();
    if !left.is_empty() {
        eprintln!(
            "warning: left out of the dump: {}; the source of each is not melded",
            left.join(", ")
        );
    }
}

/// Build the `[[discover.sources]]` entry list.
fn build_entries(
    paths: &Paths,
    registry: &Registry,
    manifest: &Manifest,
    whole_sources: bool,
    ranges: bool,
) -> Result<Vec<DumpEntry>> {
    let mut entries = Vec::with_capacity(registry.sources.len());

    for source in &registry.sources {
        // spec: LNK-13 -- an item-link instance is dumped as a reconstructed
        // deep-URL entry rather than the generic per-source shape (DUMP-1/
        // DUMP-4), since a link's `source` spec is not the repo URL alone.
        if source.item_path.is_some() {
            match build_link_entry(paths, source, manifest, whole_sources)? {
                Some(entry) => entries.push(entry),
                None => {
                    // Defensive only: every link instance registered through
                    // the normal meld/learn/sync paths always has a recorded
                    // commit (LNK-3/LNK-4 -- the checkout point is never
                    // DefaultBranch for a link, so `meld_recursive` always
                    // resolves and records one). A hand-edited registry could
                    // still lack one; without a commit there is no ref to
                    // build a syntactically valid deep URL from, so skip with
                    // a note rather than emit an unpinned (and therefore
                    // non-reproducing) link entry.
                    eprintln!(
                        "note: skipping item link {} (no recorded commit to pin the \
                         reconstructed URL to)",
                        strip_ansi(&source.name)
                    );
                }
            }
            continue;
        }
        let mut entry = build_entry(paths, source, manifest, whole_sources)?;
        // spec: VER-120 -- `--ranges` trades the frozen commit of a
        // version-pinned source for its range. An item link (above) keeps its
        // commit, which is also its URL's ref segment.
        if ranges && let crate::source::Pin::Version(vp) = &source.pin {
            entry.pin_ref = None;
            entry.pin_version = Some(vp.range.clone());
        }
        entries.push(entry);
    }

    Ok(entries)
}

/// Build a `[[discover.sources]]` entry for an item-link source instance
/// (LNK-13).
///
/// Reconstructs a deep tree URL that [`crate::source::parse_spec`] accepts as
/// an item link (item-link.md LNK-1) from the recorded `host`/`owner`/`repo`/
/// `item_path`, with the recorded commit as the URL's `<ref>` segment. Emits
/// `pin-ref = <commit>` alongside it, exactly like every other dump entry
/// (DUMP-1/DUMP-4/DSC-65): the pin-ref is the entry's authoritative pin
/// (curator pin outranks an item link's own URL-ref pin, DSC-65 over LNK-3),
/// so it is what actually pins the reproduction; the URL's ref segment is set
/// to the SAME commit so the two never disagree, and so the URL is
/// syntactically complete (a `tree`/`blob` link always requires a ref
/// segment) even before `pin-ref` is applied.
///
/// The `namespace` field carries the recorded IDENTITY alias (`as_alias`,
/// STO-58) rather than the display-only effective prefix that ordinary
/// entries emit (DUMP-4's `effective_prefix`): a link's alias is part of its
/// identity (`host/owner/repo#path@alias`, LNK-4), so re-melding must apply
/// the SAME alias value to `apply_alias` for the identity to round-trip. When
/// no identity alias was recorded, `namespace` is omitted and the source's
/// own `[source].namespace` (if any) is picked back up naturally when the link
/// entry is re-melded, exactly as it was at the original meld.
///
/// `roots`/`add-roots`/`flat-skills` are never emitted for a link entry: an
/// item-link instance's catalog is exactly its one skill (LNK-7), so
/// convention scan roots play no part in it.
fn build_link_entry(
    paths: &Paths,
    source: &Source,
    manifest: &Manifest,
    whole_sources: bool,
) -> Result<Option<DumpEntry>> {
    let Some(url) = build_link_url(source) else {
        return Ok(None);
    };

    let (install, install_items) = if whole_sources {
        (Some(true), None)
    } else {
        compute_install_directive(paths, source, manifest)?
    };

    Ok(Some(DumpEntry {
        source: url,
        namespace: source.as_alias.clone(),
        // spec: LNK-23 -- the recorded explicit kind, when there is one.
        kind: source.item_kind.map(|k| k.as_str().to_string()),
        roots: None,
        add_roots: None,
        flat_skills: None,
        pin_ref: source.commit.clone(),
        pin_version: None,
        profiles: None,
        default_profile: None,
        install,
        install_items,
        mind_home: dump_home(paths, source),
    }))
}

/// Reconstruct a deep item-link URL from a source's recorded `host`/`owner`/
/// `repo`/`item_path` and its recorded commit (LNK-13). Returns `None` when
/// the source has no `item_path` or no recorded commit.
///
/// A skill link always uses the `tree/<ref>/<path>` shape (never
/// `blob/.../SKILL.md`): `parse_link_tail` (source.rs) accepts a `tree` link
/// naming the skill directory directly, so there is no need to reconstruct the
/// `blob` + trailing `/SKILL.md` alternative. A FILE link (LNK-20) uses
/// `blob/<ref>/<path>` instead (LNK-23): a blob URL is what a forge uses to
/// name a file, and it is the shape the link was pasted in. A local
/// (`host == "local"`) source's
/// `url` field holds a bare filesystem path (no `file://` prefix, stripped at
/// parse time), so the `file://` scheme is re-added here to reach the local
/// link branch of `parse_spec`.
///
/// Built from the structural `host`/`owner`/`repo` fields, NOT `source.url`:
/// `url` is rewritten to the SSH form (`git@host:owner/repo`) whenever the
/// consumer has `ssh = true` in their config (`Source::prefer_ssh`), and that
/// SSH form is not a shape `parse_spec`'s item-link branch accepts, so
/// building from it would emit a URL that fails to re-meld (C32). A remote
/// link is therefore always reconstructed as `https://{host}/{owner}/{repo}`
/// regardless of the recorded `url`'s scheme; a consumer with `ssh = true`
/// still gets it rewritten to SSH again on re-meld via the same
/// `prefer_ssh` pass, so nothing is lost by emitting https here.
fn build_link_url(source: &Source) -> Option<String> {
    link_url(source, source.commit.as_deref()?)
}

/// The item link URL of `source` with `at` as its ref segment. `None` when the
/// source is not a link.
pub(super) fn link_url(source: &Source, at: &str) -> Option<String> {
    let item_path = source.item_path.as_deref()?;
    // spec: LNK-23 -- a file link is a blob URL, a skill link a tree URL.
    let marker = if crate::discovery::catalog::is_file_link(item_path) {
        "blob"
    } else {
        "tree"
    };
    if source.is_local() {
        // A local source's `url` is a bare filesystem path (never rewritten
        // by prefer_ssh), so it is still safe to build from directly here.
        Some(format!("file://{}/{marker}/{at}/{item_path}", source.url))
    } else {
        Some(format!(
            "https://{}/{}/{}/{marker}/{at}/{}",
            source.host,
            source.owner,
            source.repo,
            crate::source::percent_encode_path(item_path)
        ))
    }
}

/// Build one `[[discover.sources]]` entry for a single melded source.
fn build_entry(
    paths: &Paths,
    source: &Source,
    manifest: &Manifest,
    whole_sources: bool,
) -> Result<DumpEntry> {
    // spec: DUMP-1 — use source URL for remote sources; use URL (path) for local.
    // For local sources `source.url` holds the filesystem path (see parse_spec).
    let source_spec = source.url.clone();

    // spec: DUMP-4 STO-58 — the identity alias, or a display prefix the
    // source would not pick up again by itself.
    let effective_alias = dump_namespace(paths, source);

    // spec: DUMP-4 — scan roots recorded at meld time (STO-17), or the
    // directory of the plugin the source is (STO-102).
    let roots = emitted_roots(source);

    // spec: DUMP-11 — the consumer `--add-root` roots recorded at meld time
    // (STO-55). Emitted so re-melding the output composes the same extra
    // convention roots and reoffers the items an added root contributes. Like
    // `roots` (DUMP-4), only the recorded consumer override is emitted.
    let add_roots = source.add_roots.clone();

    // spec: DUMP-10 — emit flat-skills from the STO-44 consumer override only,
    // exactly mirroring how `roots` (DUMP-4) emits `source.roots` and NOT the
    // source's own `[source].flat-skills`. A source's own flat-skills is re-read
    // from its mind.toml when the output is re-melded, so emitting it here would
    // be redundant and would trip the DSC-60 "ignored" gate on re-meld.
    let flat_skills = source.flat_skills.then_some(true);

    // spec: DUMP-1 / DUMP-4 / DSC-65 — emit the recorded commit sha as `pin-ref`
    // for every source that has one. This is the authoritative per-entry pin
    // (DSC-65): a re-meld of the output will apply it unconditionally, pinning
    // each source to the exact revision recorded at dump time. A source with no
    // recorded commit (e.g. a never-synced linked local source) emits no pin.
    let pin_ref = source.commit.clone();

    // spec: DUMP-2 / DUMP-3 — item filtering.
    // spec: PROF-28 -- a profile-tracked source emits its enabled profiles and
    // the explicit extras instead of an install directive (never `install =
    // true` alongside `profiles`). `--whole-sources` is unchanged (DUMP-3).
    let (install, install_items, profiles, default_profile) = if whole_sources {
        // spec: DUMP-3 — --whole-sources: always install = true.
        (Some(true), None, None, None)
    } else if source.is_profile_tracked() {
        let (profiles, default_profile, extras) = profile_directive(source, manifest);
        (None, extras, Some(profiles), default_profile)
    } else {
        let (install, install_items) = compute_install_directive(paths, source, manifest)?;
        (install, install_items, None, None)
    };

    Ok(DumpEntry {
        source: source_spec,
        namespace: effective_alias,
        // An ordinary source is not an item link, so it carries no kind (LNK-23).
        kind: None,
        roots,
        add_roots,
        flat_skills,
        pin_ref,
        pin_version: None,
        profiles,
        default_profile,
        install,
        install_items,
        mind_home: dump_home(paths, source),
    })
}

/// The `mind-home` an entry records (HOME-10): the source's home when it is
/// an extra home, with a home-directory prefix written as `~`. A source in the
/// default home records none, so the output melds into whatever the default
/// home is where it is melded.
fn dump_home(paths: &Paths, source: &Source) -> Option<String> {
    paths.source_home(&source.name)?;
    let home = paths.home_of(&source.name);
    if let Some(user) = paths.settings().env().home_dir()
        && let Ok(rest) = home.strip_prefix(&user)
    {
        return Some(format!("~/{}", rest.display()));
    }
    Some(home.display().to_string())
}

/// The profile directive for a profile-tracked source (PROF-28):
/// `(profiles, default_profile, install_items)`.
///
/// `profiles` is the recorded enabled set minus `default`, unless that leaves
/// none: an entry with an empty list installs nothing. `default_profile` is
/// `Some(false)` when `default` is not enabled; `install_items` lists the
/// source's installed items whose bare `kind:name` is outside the recorded
/// snapshot and that are explicit, or were installed only for profiles not
/// enabled now (`None` when there are none). Reads only the recorded state,
/// never the catalog, so it stays pure.
fn profile_directive(
    source: &Source,
    manifest: &Manifest,
) -> (Vec<String>, Option<bool>, Option<Vec<String>>) {
    let enabled = source.profiles.as_deref().unwrap_or_default();
    let default_on = enabled.iter().any(|p| p == crate::profile::DEFAULT);
    let mut profiles: Vec<String> = enabled
        .iter()
        .filter(|p| *p != crate::profile::DEFAULT)
        .cloned()
        .collect();
    if profiles.is_empty() && default_on {
        profiles.push(crate::profile::DEFAULT.to_string());
    }
    let snapshot: BTreeSet<&str> = source
        .profile_snapshot
        .as_deref()
        .unwrap_or_default()
        .iter()
        .map(String::as_str)
        .collect();
    let extras: BTreeSet<String> = manifest
        .items
        .values()
        .filter(|item| item.source == source.name)
        .filter(|item| item.is_explicit() || !item.profiles.iter().any(|p| enabled.contains(p)))
        .map(|item| format!("{}:{}", item.kind.as_str(), item.bare_name))
        .filter(|key| !snapshot.contains(key.as_str()))
        .collect();
    let extras = (!extras.is_empty()).then(|| extras.into_iter().collect());
    (profiles, (!default_on).then_some(false), extras)
}

/// The `namespace` an entry emits (DUMP-4). A curated entry's `namespace` is
/// an identity alias on re-meld (STO-58, DSC-78), so:
///
/// - an identity alias (`as_alias`) is emitted as is;
/// - a display prefix equal to the source's own `[source].namespace` is not
///   emitted: the re-meld reads it from the source again, and emitting it
///   would give the reproduced source a different identity (`...@<prefix>`);
/// - a display prefix that differs from the source's own (a custom answer to
///   the CLI-24 or NS-44 prompt) is emitted, since no other key carries it;
///   it re-melds as an identity alias.
///
/// An empty alias emits nothing.
fn dump_namespace(paths: &Paths, source: &Source) -> Option<String> {
    if let Some(alias) = &source.as_alias {
        return Some(alias.clone());
    }
    let alias = source.alias.as_ref().filter(|a| !a.is_empty())?;
    let own = MindToml::load(&source.clone_dir(paths))
        .ok()
        .flatten()
        .and_then(|mt| mt.source.prefix);
    (own.as_ref() != Some(alias)).then(|| alias.clone())
}

/// The `roots` of a source's dump entry. An entry has no key for a plugin
/// directory (MKT-19), so it is emitted as the one scan root.
fn emitted_roots(source: &Source) -> Option<Vec<String>> {
    match &source.plugin_path {
        Some(path) => Some(vec![path.clone()]),
        None => source.roots.clone(),
    }
}

/// The source as a re-meld of its dump entry sees it, when that differs from
/// the recorded source: the entry's roots, add-roots, and flat-skills are
/// curator values on re-meld, which the source's own `mind.toml` can gate
/// off (DSC-60), and an entry has no key for component paths (STO-103). With why
/// the re-meld misses what it does not offer. `None` when it sees the recorded
/// source.
fn remeld_view(paths: &Paths, source: &Source) -> Option<(Source, &'static str)> {
    let roots = emitted_roots(source);
    let is_listed_plugin = source.plugin_path.is_some() || source.plugin_components.is_some();
    if roots.is_none() && source.add_roots.is_none() && !source.flat_skills && !is_listed_plugin {
        return None;
    }
    let gated = MindToml::load(&source.clone_dir(paths))
        .ok()
        .flatten()
        .is_some_and(|m| m.gates_curated_config());
    if gated {
        let view = Source {
            roots: None,
            plugin_path: None,
            plugin_components: None,
            add_roots: None,
            flat_skills: false,
            ..source.clone()
        };
        return Some((
            view,
            "only the recorded roots/add-roots/flat-skills reach them, and the source's own \
             mind.toml makes a re-meld ignore those (DSC-60)",
        ));
    }
    // A scan root is read by convention, which finds more than a plugin has.
    is_listed_plugin.then(|| {
        let view = Source {
            roots,
            plugin_path: None,
            plugin_components: None,
            ..source.clone()
        };
        (
            view,
            "only the component paths of a marketplace entry reach them, and a dump cannot \
             record those",
        )
    })
}

/// Compute the install directive for one source (DUMP-2).
///
/// Returns `(install, install_items)` where exactly one is `Some`.
///
/// - All offered items installed -> `(Some(true), None)`
/// - No offered items installed -> `(Some(false), None)`
/// - Proper subset installed -> `(None, Some(sorted_bare_refs))`
///
/// The `install_items = []` form is NEVER emitted; that case becomes
/// `install = false` (DUMP-2).
fn compute_install_directive(
    paths: &Paths,
    source: &Source,
    manifest: &Manifest,
) -> Result<(Option<bool>, Option<Vec<String>>)> {
    let offered_by = |source: &Source| -> Result<BTreeSet<String>> {
        let mut items = Vec::new();
        catalog::scan_source(paths, source, &mut items)?;
        Ok(items
            .iter()
            .map(|item| format!("{}:{}", item.kind.as_str(), item.name))
            .collect())
    };

    // The bare "kind:name" refs the re-meld offers. spec: DUMP-12 -- when the
    // source's own mind.toml closes the DSC-60 gate, the re-meld ignores the
    // emitted roots, add-roots, and flat-skills, so it offers what the source
    // offers without them; an installed item only they reach is left out.
    let offered = match remeld_view(paths, source) {
        None => offered_by(source)?,
        Some((view, why)) => {
            let offered = offered_by(&view)?;
            let lost: Vec<String> = offered_by(source)?
                .into_iter()
                .filter(|r| !offered.contains(r))
                .filter(|r| {
                    manifest.items.values().any(|i| {
                        i.source == source.name
                            && format!("{}:{}", i.kind.as_str(), i.bare_name) == *r
                    })
                })
                .collect();
            if !lost.is_empty() {
                eprintln!(
                    "warning: {}: left out of the dump: {}; {why}",
                    strip_ansi(&source.name),
                    strip_ansi(&lost.join(", "))
                );
            }
            offered
        }
    };

    // Build the set of installed bare "kind:name" refs from the manifest that
    // belong to this source.
    // DUMP-5: items are listed by bare kind:name (catalog/source truth).
    // DUMP-6: items installed as within-source dependencies are included.
    let installed_for_source: HashMap<String, ()> = manifest
        .items
        .values()
        .filter(|item| item.source == source.name)
        .map(|item| {
            let bare_ref = format!("{}:{}", item.kind.as_str(), item.bare_name);
            (bare_ref, ())
        })
        .collect();

    // Intersect: only count installed items that the source actually offers
    // (an item installed from a previous catalog state but no longer offered
    // is excluded from the intersection).
    let installed_and_offered: BTreeSet<String> = offered
        .iter()
        .filter(|ref_| installed_for_source.contains_key(*ref_))
        .cloned()
        .collect();

    if offered.is_empty() {
        // Source offers nothing; emit install = false.
        return Ok((Some(false), None));
    }

    if installed_and_offered.is_empty() {
        // spec: DUMP-2 — none installed -> install = false.
        // Never emit install_items = [].
        return Ok((Some(false), None));
    }

    if installed_and_offered == offered {
        // spec: DUMP-2 — all offered items installed -> install = true.
        return Ok((Some(true), None));
    }

    // spec: DUMP-2 — proper subset -> install_items listing exactly those items.
    // Items are sorted deterministically (BTreeSet is already sorted).
    let items: Vec<String> = installed_and_offered.into_iter().collect();
    Ok((None, Some(items)))
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests;
