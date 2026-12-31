//! `mind probe` in plain-text mode.

use serde::Serialize;
use std::collections::BTreeMap;

use crate::discovery::catalog;
use crate::discovery::catalog::CatalogItem;
use crate::error::{MindError, Result};
use crate::kind::ItemKind;
use crate::manifest::{InstalledIndex, InstalledItem, Manifest};
use crate::paths::Paths;
use crate::resolve::source_matches_glob;
use crate::sanitize::{display_path, strip_ansi};
use crate::source::Registry;
use crate::unmanaged::UnmanagedItem;

use super::profiles::{insert_profile_json, print_profile_block};
use super::recall::{installed_as, lags_from, outdated_note};
use super::shared::{
    note_unknown_source, nothing_listed, print_json_envelope_with, short, summary,
};

/// `mind probe [query] [--kind K] [--source S] [--json]`. A leading `*` marks
/// installed items; the hash is of the current source content. `--kind` and
/// `--source` narrow the listing and compose with the substring query. `--json`
/// emits the rows as JSON on stdout.
pub fn probe(
    paths: &Paths,
    query: Option<&str>,
    kind: Option<ItemKind>,
    source: Option<&str>,
    json: bool,
) -> Result<()> {
    // CLI-86: the `--source` glob filter shares `source_matches_glob`; reject a
    // malformed pattern up front rather than silently matching nothing.
    if let Some(s) = source {
        crate::resolve::validate_source_selector(s)?;
    }
    let mut registry = Registry::load(paths)?;
    let has_registered_sources = !registry.sources.is_empty();
    // spec: CLI-86 -- only selected catalogs contribute rows, profiles, or
    // within-source dependency edges, so apply the filter before scanning.
    if let Some(selector) = source {
        let matches = |s: &crate::source::Source| source_matches_glob(&s.name, selector);
        if has_registered_sources && !registry.sources.iter().any(matches) {
            note_unknown_source(&registry, selector);
        }
        registry.sources.retain(matches);
    }
    // spec: CLI-283
    let (items, mut unread) = catalog::scan_each(paths, &registry);
    if source.is_some()
        && unread.len() == registry.sources.len()
        && let Some(i) = unread
            .iter()
            .position(|(_, e)| !matches!(e, MindError::LinkedSourceGone { .. }))
    {
        // Nothing `--source` selected could be searched.
        return Err(unread.remove(i).1);
    }
    catalog::warn_unread(&unread);
    let manifest = Manifest::load(paths)?;
    let q = query.unwrap_or("");
    // Carry each hit's index in `items` alongside the reference: the DEP-62
    // adjacency field needs it, and recovering it later would cost an
    // O(catalog) scan per row (L10).
    let mut hits: Vec<(usize, &CatalogItem)> = items
        .iter()
        .enumerate()
        .filter(|(_, it)| catalog::matches_query(it, q) && kind.is_none_or(|k| it.kind == k))
        .collect();
    hits.sort_by_key(|(_, a)| a.key());

    // UNM-3: unmanaged lobe items, matched by name (CLI-85) and `--kind`. A
    // `--source` filter excludes them, since they have no source.
    let mut unmanaged: Vec<UnmanagedItem> = if source.is_none() {
        let needle = q.to_lowercase();
        crate::unmanaged::scan(paths, &manifest)?
            .into_iter()
            .filter(|u| kind.is_none_or(|k| u.kind == k) && u.name.to_lowercase().contains(&needle))
            .collect()
    } else {
        Vec::new()
    };
    unmanaged.sort_by_key(|u| u.key());

    let listing = Listing {
        paths,
        registry: &registry,
        items: &items,
        installed: InstalledIndex::new(&manifest, &items),
        hits: &hits,
        unmanaged: &unmanaged,
    };
    if json {
        // spec: CLI-167 - array wrapped in versioned envelope.
        return print_json_envelope_with(&listing.json_rows(), &unread);
    }

    if hits.is_empty() && unmanaged.is_empty() {
        if !has_registered_sources {
            // spec: CLI-187
            println!("no sources melded; run `mind meld <owner/repo>` to add one");
        } else {
            let filtered = kind.is_some() || source.is_some();
            println!("{}", nothing_listed(q, filtered));
        }
        return Ok(());
    }
    listing.print();
    Ok(())
}

/// What a `probe` matched.
struct Listing<'a> {
    paths: &'a Paths,
    /// The sources `--source` selected.
    registry: &'a Registry,
    /// Their whole catalog, which the dependency edges are drawn over.
    items: &'a [CatalogItem],
    installed: InstalledIndex<'a>,
    /// The matched items, each with its index in `items`.
    hits: &'a [(usize, &'a CatalogItem)],
    unmanaged: &'a [UnmanagedItem],
}

impl<'a> Listing<'a> {
    /// The installed entry for a catalog item.
    fn installed(&self, it: &CatalogItem) -> Option<&'a InstalledItem> {
        self.installed.get(it)
    }

    // spec: DEP-62
    fn json_rows(&self) -> Vec<ProbeRow<'a>> {
        // L10: one index for the whole document. Built per row this was an
        // O(catalog) index build plus an O(catalog) position scan each time,
        // i.e. quadratic in the catalog for a verb that lists every match.
        let dep_index = crate::deps::DepIndex::new(self.items);
        // spec: PROF-29 -- each row of a source that declares profiles
        // carries the source's `profiles` and `enabled_profiles`.
        let profile_docs: BTreeMap<&str, serde_json::Map<String, serde_json::Value>> = self
            .registry
            .sources
            .iter()
            .map(|s| {
                let mut obj = serde_json::Map::new();
                insert_profile_json(self.paths, s, &mut obj);
                (s.name.as_str(), obj)
            })
            .collect();
        let managed = self.hits.iter().map(|&(node, it)| {
            // DEP-62: add direct dependency keys to each catalog row.
            // DSC-95: keys embed source-controlled names; sanitize for the
            // `--json` document.
            let dependencies = dep_index
                .direct_keys(node, &catalog::read_item_text)
                .iter()
                .map(|k| strip_ansi(k))
                .collect();
            let hash = it.content_hash().ok();
            let installed = self.installed(it);
            let stale = installed.filter(|m| lags_from(self.paths, it, hash.as_deref(), m));
            ProbeRow {
                installed: installed.is_some(),
                // spec: CLI-319
                outdated: stale.is_some(),
                installed_as: stale.and_then(|m| installed_as(it, m)),
                kind: it.kind.as_str(),
                name: it.display_effective_name(),
                source: Some(strip_ansi(&it.source)),
                hash,
                // spec: WF-62 -- the JSON carries the pair separately; the
                // `<description> - <whenToUse>` join (WF-51) is human output
                // only.
                description: it.description.as_deref().map(strip_ansi),
                when_to_use: it
                    .when_to_use
                    .as_deref()
                    .filter(|_| it.kind == ItemKind::Workflow)
                    .map(strip_ansi),
                unmanaged: false,
                dependencies,
                source_profiles: profile_docs
                    .get(it.source.as_str())
                    .cloned()
                    .unwrap_or_default(),
            }
        });
        let unmanaged = self.unmanaged.iter().map(|u| ProbeRow {
            installed: false,
            outdated: false,
            installed_as: None,
            kind: u.kind.as_str(),
            name: strip_ansi(&u.name),
            source: None,
            hash: None,
            description: None,
            when_to_use: None,
            unmanaged: true,
            dependencies: Vec::new(),
            source_profiles: serde_json::Map::new(),
        });
        managed.chain(unmanaged).collect()
    }

    /// Print the table, nesting each hit's transitive dependencies beneath it,
    /// then the profiles of the sources hit.
    // spec: DEP-62
    fn print(&self) {
        let out = crate::render::ctx();
        // A graph with every catalog item as a node, to render a subtree of each
        // hit from.
        let catalog_graph = crate::deps::installed_graph(
            self.items,
            |it| Some(it.key().into()),
            catalog::read_item_text,
        );

        let mut rows = Vec::new();
        for (_, it) in self.hits {
            rows.push(self.item_row(it));
            // DEP-62: each dependency line is indented with two leading spaces
            // so it reads as a child of the hit above. Cycle back-edges are
            // marked (cycle) by render_subtree/render_forest.
            if let Some(subtree) = catalog_graph.render_item_subtree(it) {
                // The subtree includes the root (it.key()) at depth 0; skip it
                // and emit only the nested child lines (depth >= 1).
                for line in subtree.lines().skip(1) {
                    rows.push(vec![
                        String::new(),
                        // DSC-95: the rendered subtree embeds dependency names.
                        strip_ansi(line),
                        String::new(),
                        String::new(),
                        String::new(),
                    ]);
                }
            }
        }
        // UNM-3: unmanaged rows are marked in the source column and carry their
        // lobe path in place of a description. No dependency nesting for them.
        for u in self.unmanaged {
            // spec: DSC-95 -- sanitize each path before joining, not the
            // joined string after.
            let where_ = u
                .paths
                .iter()
                .map(|p| display_path(p))
                .collect::<Vec<_>>()
                .join(", ");
            rows.push(vec![
                String::new(),
                u.display_key(),
                out.dim("(unmanaged)"),
                out.dim("-"),
                out.dim(&where_),
            ]);
        }
        out.print_rows(&rows);
        // spec: PROF-29 -- the declared profiles of each source with a hit.
        let hit_sources: Vec<&crate::source::Source> = self
            .registry
            .sources
            .iter()
            .filter(|s| self.hits.iter().any(|(_, it)| it.source == s.name))
            .collect();
        print_profile_block(self.paths, &hit_sources);
    }

    /// The table row for one catalog hit.
    fn item_row(&self, it: &CatalogItem) -> Vec<String> {
        let out = crate::render::ctx();
        let cur = it.content_hash().ok();
        let hash = cur.as_deref().map(short).unwrap_or_else(|| "-".into());
        // The matched installed item, if any, for the install marker and the
        // out-of-date check (CLI-75).
        let m = self.installed(it);
        // CLI-81: a leading `*` marks an installed item (greened when color is
        // on). Not-installed rows have an empty marker cell so the row does not
        // start with `*`.
        let marker = if m.is_some() {
            out.green("*")
        } else {
            String::new()
        };
        // spec: WF-51
        let mut desc = summary(it.display_description().as_deref(), 60);
        if let Some(m) = m.filter(|m| lags_from(self.paths, it, cur.as_deref(), m)) {
            desc = format!("{desc}  {}", out.yellow(&outdated_note(it, m)));
        }
        vec![
            marker,
            it.display_key(),
            out.dim(&it.source),
            out.dim(&hash),
            desc,
        ]
    }
}

/// One `probe --json` row. `unmanaged` is omitted for managed (catalog) rows, so
/// the existing schema is unchanged; an unmanaged row sets it true, with a null
/// `source` and `hash` (UNM-3). `dependencies` lists the direct dependency keys
/// for catalog (managed) rows (DEP-62); empty for unmanaged rows.
#[derive(Serialize)]
struct ProbeRow<'a> {
    pub(super) installed: bool,
    /// Whether `upgrade` would change the installed item (CLI-319). Omitted
    /// when false.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) outdated: bool,
    /// The key it is installed under, when that is not its `kind` and `name`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) installed_as: Option<String>,
    pub(super) kind: &'a str,
    pub(super) name: String,
    // spec: DSC-95 -- owned and sanitized (not `&'a str` borrowed
    // straight from the catalog item): the source name and description are
    // both source-controlled text.
    pub(super) source: Option<String>,
    pub(super) hash: Option<String>,
    /// The item's own description, never joined with `whenToUse` (WF-62).
    pub(super) description: Option<String>,
    /// A workflow's `meta.whenToUse` (WF-62). Omitted when absent, and for
    /// every other kind (the catalog carries it for workflows only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) when_to_use: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) unmanaged: bool,
    /// Direct dependency keys (DEP-62). Empty for unmanaged rows. Omitted when
    /// the vec is empty so existing consumers that do not need deps see no change.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) dependencies: Vec<String>,
    /// The row's source's declared `profiles` (name -> members) and
    /// `enabled_profiles` (PROF-29). Empty, so no keys, for a source that
    /// declares none and for unmanaged rows.
    #[serde(flatten)]
    source_profiles: serde_json::Map<String, serde_json::Value>,
}
