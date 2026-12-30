//! `mind recall`.

use std::collections::{BTreeMap, HashSet};

use crate::discovery::catalog;
use crate::discovery::catalog::CatalogItem;
use crate::error::{MindError, Result};
use crate::kind::ItemKind;
use crate::manifest::{InstalledItem, Manifest};
use crate::paths::Paths;
use crate::resolve::{parse_item_ref, source_matches_glob};
use crate::sanitize::{display_path, strip_ansi};
use crate::source::{Registry, Source};

use super::auto_update::{
    auto_update_cap, auto_update_json, auto_update_token, policy_for_display,
};
use super::hooks::hook_token;
use super::init_source::read_item_text;
use super::pin::{pin_token, version_json, version_marks, version_pin_hint};
use super::profiles::{insert_profile_json, print_profile_block};
use super::shared::{
    error_json, note_unknown_source, nothing_listed, print_json, print_json_envelope,
    print_json_envelope_with, short, single,
};
use super::warnings::{insert_when_to_use, installed_when_to_use, workflow_detail};

/// `mind recall [--sources] [item] [--kind K] [--source S] [--json] [--tree]`. The
/// `--kind` and `--source` filters narrow the installed-items listing; they do
/// not apply to a single-item lookup (use a `kind:`/`owner/repo#` ref there).
/// With `--sources`, `item` and `--source` are both filters on the source list.
/// `--json` emits the data as JSON on stdout.
/// `--tree` renders the installed dependency forest (DEP-61).
pub fn recall(
    paths: &Paths,
    sources: bool,
    item: Option<&str>,
    kind: Option<ItemKind>,
    source: Option<&str>,
    json: bool,
    tree: bool,
) -> Result<()> {
    // The listing filters are meaningless for a single-item lookup, and a kind
    // is for a list of sources; say so rather than silently ignoring them.
    if sources {
        if kind.is_some() {
            eprintln!("note: --kind filters items; ignored with --sources");
        }
    } else if (tree || item.is_some()) && (kind.is_some() || source.is_some()) {
        eprintln!(
            "note: --kind/--source filter the item listing; ignored with --tree or a single item"
        );
    }
    // --tree is meaningless with --sources; note and ignore.
    if tree && sources {
        eprintln!("note: --tree shows the dependency forest; ignored with --sources");
    }

    // DEP-61 / DEP-63: --tree renders the installed dependency forest.
    if tree && !sources {
        return recall_tree(paths, item, json);
    }
    // CLI-86: the `--source` glob filter shares `source_matches_glob`; reject a
    // malformed pattern up front rather than silently matching nothing.
    if let Some(s) = source {
        crate::resolve::validate_source_selector(s)?;
    }

    if sources {
        let filters: Vec<&str> = item.into_iter().chain(source).collect();
        return recall_sources(paths, &filters, json);
    }
    match item {
        Some(item_ref) => recall_item(paths, item_ref, json),
        None => recall_status(paths, kind, source, json),
    }
}

/// `recall --tree`: the installed dependency forest, or one item's subtree.
// spec: DEP-61
fn recall_tree(paths: &Paths, item: Option<&str>, json: bool) -> Result<()> {
    let manifest = Manifest::load(paths)?;
    let registry = Registry::load(paths)?;
    // spec: CLI-283
    let (catalog, unread) = catalog::scan_melded(paths, &registry);
    // Match by stable identity (source as well as key), so two sources both
    // offering an unprefixed name do not render duplicate nodes.
    let graph = crate::deps::installed_graph(
        &catalog,
        |it| {
            manifest
                .items
                .get(it.key().as_str())
                .is_some_and(|m| m.source == it.source)
        },
        read_item_text,
    );
    // The manifest still knows what is installed when an item is absent from its
    // source's current catalog.
    let missing_items = || {
        manifest
            .items
            .values()
            .filter(|item| !graph.contains_key(item.key().as_str()))
    };
    let found = match item {
        Some(item_ref) => {
            let parsed = parse_item_ref(item_ref)?;
            Some(crate::resolve::resolve_installed(&manifest.items, &parsed)?)
        }
        None => None,
    };

    if json {
        // spec: DEP-63 -- structured JSON output instead of the human rendering.
        if let Some(found) = found {
            // Scoped to one item's subtree: emit a single JSON object.
            // subtree_node returns None when the item is installed but has no
            // catalog entry (and thus no node in the graph); fall back to a
            // no-dependency node so the caller always gets valid JSON.
            // spec: DSC-95 -- the fallback's own key must be sanitized too (the
            // lookup itself needs the raw key).
            let node = graph
                .subtree_node(found.key().as_str())
                .unwrap_or_else(|| crate::deps::DepNode::normal(found.display_key(), vec![]));
            // spec: CLI-270
            #[derive(serde::Serialize)]
            struct TreeDoc {
                schema: u8,
                #[serde(flatten)]
                root: crate::deps::DepNode,
            }
            return print_json(&TreeDoc {
                schema: 1,
                root: node,
            });
        }
        // Full forest: the root nodes in the array envelope.
        let mut roots = graph.forest_nodes();
        roots.extend(
            missing_items().map(|item| crate::deps::DepNode::normal(item.display_key(), vec![])),
        );
        // spec: CLI-167
        return print_json_envelope_with(&roots, &unread);
    }

    if let Some(found) = found {
        // Scoped to one item's subtree.
        match graph.render_subtree(found.key().as_str()) {
            Some(subtree) => print!("{subtree}"),
            // spec: DSC-95
            None => println!("{}", found.display_key()),
        }
        return Ok(());
    }
    // Full forest.
    let forest = graph.render_forest();
    let mut missing = missing_items().peekable();
    if forest.is_empty() && missing.peek().is_none() {
        println!("no installed items");
    } else {
        print!("{forest}");
        for item in missing {
            println!("- {}", item.display_key());
        }
    }
    Ok(())
}

/// `recall --sources`: the melded sources that match every filter.
// spec: CLI-303
fn recall_sources(paths: &Paths, filters: &[&str], json: bool) -> Result<()> {
    let mut registry = Registry::load(paths)?;
    let any_melded = !registry.sources.is_empty();
    let matches = |s: &Source, filter: &str| source_matches_glob(&s.name, filter);
    for filter in filters {
        crate::resolve::validate_source_selector(filter)?;
        // spec: CLI-292
        if !registry.sources.iter().any(|s| matches(s, filter)) {
            note_unknown_source(&registry, filter);
        }
    }
    registry
        .sources
        .retain(|s| filters.iter().all(|filter| matches(s, filter)));
    let policy = policy_for_display(paths);
    if json {
        let docs = registry
            .sources
            .iter()
            .map(|s| source_doc(paths, s, auto_update_cap(policy.as_ref(), s)))
            .collect::<Result<Vec<_>>>()?;
        // spec: CLI-167 - array wrapped in versioned envelope.
        return print_json_envelope(&docs);
    }
    if registry.sources.is_empty() && any_melded {
        println!("no sources match the filter");
        return Ok(());
    }
    if registry.sources.is_empty() {
        // spec: CLI-187
        println!("no sources melded; run `mind meld <owner/repo>` to add one");
        return Ok(());
    }
    let out = crate::render::ctx();
    let rows = registry
        .sources
        .iter()
        .map(|s| {
            // spec: HOME-11 -- a source in an extra home names it.
            let home = match paths.source_home(&s.name) {
                Some(h) => format!(" home:{}", h.display()),
                None => String::new(),
            };
            // spec: LOBE-9 -- a source with a lobe in effect names it.
            let lobe = match paths.effective_source_lobe(&s.name).ok().flatten() {
                Some(root) => format!(" lobe:{}", crate::sanitize::display_path(&root)),
                None => String::new(),
            };
            let tokens = source_tokens(s, auto_update_cap(policy.as_ref(), s));
            vec![
                out.bullet(),
                s.name.clone(),
                out.dim(&s.url),
                out.dim(&format!("[{tokens}{home}{lobe}]")),
                s.description.clone().unwrap_or_default(),
            ]
        })
        .collect::<Vec<_>>();
    out.print_rows(&rows);
    // spec: VER-82 VER-90
    for s in &registry.sources {
        for mark in version_marks(s) {
            println!("{mark}");
        }
        if let Some(hint) = version_pin_hint(paths, s) {
            println!("{}", out.dim(&hint));
        }
    }
    // spec: PROF-29
    print_profile_block(paths, &registry.sources.iter().collect::<Vec<_>>());
    Ok(())
}

/// The bracketed state of one source: commit, pin, auto-update level,
/// namespace, hooks, manifest origin, and plugin version.
fn source_tokens(s: &Source, cap: Option<crate::auto_update::Level>) -> String {
    // spec: CLI-27 -- a linked directory may have no commit.
    let commit = match s.commit.as_deref() {
        None if !s.is_linked() => "unsynced".to_string(),
        commit => short(commit.unwrap_or_default()),
    };
    let ns = match &s.alias {
        Some(a) => format!(" namespace:{a}"),
        None => String::new(),
    };
    // HOOK-58: surface that a source carries install hooks with a count-aware
    // token.
    let hook = hook_token(s);
    // spec: MKT-10
    let origin = match s.origin {
        Some(o) => format!(" origin:{}", o.label()),
        None => String::new(),
    };
    // spec: MKT-6
    let version = match &s.plugin_version {
        Some(v) => format!(" plugin-version:{v}"),
        None => String::new(),
    };
    // spec: VER-90 CLI-278
    let pin = pin_token(&s.pin);
    // spec: AUP-11
    let auto = auto_update_token(s, cap);
    format!("{commit}{pin}{auto}{ns}{hook}{origin}{version}")
}

/// One source's `recall --sources --json` document.
// spec: PROF-29 -- each source carries its declared profiles and the enabled
// ones; a source without profiles is unchanged.
fn source_doc(
    paths: &Paths,
    s: &Source,
    cap: Option<crate::auto_update::Level>,
) -> Result<serde_json::Value> {
    let json_error = |e| MindError::json("recall sources", e);
    let record = match serde_json::to_value(s).map_err(json_error)? {
        serde_json::Value::Object(record) => record,
        other => return Ok(other),
    };
    // spec: CLI-312 -- `alias` is the registry's name for the namespace, and
    // `as_alias` the part of it that `name` already ends in.
    // spec: CLI-317 -- the rest are records `mind` keeps for itself.
    let mut doc: serde_json::Map<String, serde_json::Value> = record
        .into_iter()
        .filter_map(|(key, value)| match key.as_str() {
            "alias" => Some(("namespace".to_string(), value)),
            "as_alias" | "whole_snapshot" | "profile_snapshot" | "install_hooks"
            | "items_hooks" => None,
            _ => Some((key, value)),
        })
        .collect();
    let obj = &mut doc;
    insert_profile_json(paths, s, obj);
    // spec: VER-91
    if let Some(version) = version_json(&s.pin) {
        obj.insert(
            "version".into(),
            serde_json::to_value(version).map_err(json_error)?,
        );
    }
    // spec: AUP-11 -- replaces the bare grant the registry serializes.
    obj.insert(
        "auto_update".into(),
        serde_json::to_value(auto_update_json(s, cap)).map_err(json_error)?,
    );
    // spec: HOME-11 -- the mind home the source lives in.
    obj.insert(
        "mind_home".into(),
        serde_json::Value::String(
            crate::paths::normalize_home(&paths.home_of(&s.name))
                .display()
                .to_string(),
        ),
    );
    // spec: LOBE-9 -- the lobe in effect, the consumer's or the source's own;
    // `lobe` stays the consumer's as given.
    obj.insert(
        "lobe_path".into(),
        match paths.effective_source_lobe(&s.name).ok().flatten() {
            Some(root) => serde_json::Value::String(crate::sanitize::display_path(&root)),
            None => serde_json::Value::Null,
        },
    );
    Ok(serde_json::Value::Object(doc))
}

/// `recall <item>`: one installed item's detail.
fn recall_item(paths: &Paths, item_ref: &str, json: bool) -> Result<()> {
    let manifest = Manifest::load(paths)?;
    let parsed = parse_item_ref(item_ref)?;
    let found = crate::resolve::resolve_installed(&manifest.items, &parsed)?;
    // CLI-75 / LIFE-11: mark out of date exactly when `upgrade` would act --
    // source-content hash changed, or effective name changed (rename).
    // spec: CLI-283 -- only the item's own source says anything about it.
    let registry = Registry::load(paths)?;
    let catalog = match registry.find(&found.source) {
        Some(source) => catalog::scan_melded(paths, &single(source)).0,
        None => Vec::new(),
    };
    let outdated = found
        .in_catalog(&catalog)
        .is_some_and(|cat| lags(paths, cat, found));
    if json {
        let mut doc = item_doc(paths, &manifest, found)?;
        // spec: CLI-319
        if outdated {
            doc["outdated"] = true.into();
        }
        return print_json(&doc);
    }
    print_item(paths, &manifest, found);
    if outdated {
        let out = crate::render::ctx();
        println!(
            "  {}{}",
            out.dim("status  "),
            out.yellow("out of date; run `mind upgrade`")
        );
    }
    Ok(())
}

/// Whether `upgrade` would act on `installed` given its catalog entry: the
/// source content changed, the effective name did (a rename), or the store copy
/// is gone. A commit advance alone does not count.
// spec: CLI-75 CLI-271 LIFE-11 -- a hash error counts as drift; the marker errs
// toward flagging rather than hiding it, since a listing cannot abort on one.
pub(in crate::commands) fn lags(
    paths: &Paths,
    cat: &CatalogItem,
    installed: &InstalledItem,
) -> bool {
    lags_from(paths, cat, cat.content_hash().ok().as_deref(), installed)
}

/// [`lags`], with the source's content hash already computed (`None` when it
/// could not be).
pub(in crate::commands) fn lags_from(
    paths: &Paths,
    cat: &CatalogItem,
    hash: Option<&str>,
    installed: &InstalledItem,
) -> bool {
    hash != Some(installed.hash.as_str())
        || cat.effective_name() != installed.name
        || paths.store_copy_missing(installed)
}

/// The key an item is installed under, when `upgrade` would give it another.
/// The listings have the item under the key it gets, which `forget` and
/// `recall <item>` do not take yet.
pub(in crate::commands) fn installed_as(
    cat: &CatalogItem,
    installed: &InstalledItem,
) -> Option<String> {
    (cat.effective_name() != installed.name).then(|| installed.display_key())
}

/// What a text listing says beside an item that [`lags`].
// spec: CLI-75
pub(in crate::commands) fn outdated_note(cat: &CatalogItem, installed: &InstalledItem) -> String {
    match installed_as(cat, installed) {
        Some(key) => format!("(outdated, installed as {key}; run mind upgrade)"),
        None => "(outdated; run mind upgrade)".to_string(),
    }
}

/// An installed item's commit for `--json`: null when it was installed from a
/// linked directory that has none, which the manifest records as empty.
// spec: CLI-314
fn item_commit(m: &InstalledItem) -> Option<&str> {
    Some(m.commit.as_str()).filter(|c| !c.is_empty())
}

/// The `recall <item> --json` document.
fn item_doc(
    paths: &Paths,
    manifest: &Manifest,
    found: &InstalledItem,
) -> Result<serde_json::Value> {
    // DSC-95: the serialized `name`/`store`/`links` embed a source-controlled
    // bare name; sanitize the display copy so a bidi/ANSI name cannot ride the
    // `--json` document to a terminal (serde escapes ESC but not a bidi
    // override).
    // spec: CLI-270
    let mut doc = serde_json::json!({ "schema": 1 });
    if let (Some(obj), serde_json::Value::Object(item)) = (
        doc.as_object_mut(),
        serde_json::to_value(found.sanitized_for_display())
            .map_err(|e| MindError::json("recall item", e))?,
    ) {
        obj.extend(item);
        // spec: CLI-317
        obj.remove("install_hooks");
        // spec: CLI-313 -- the manifest's is relative for the default home.
        obj.insert(
            "store".into(),
            crate::sanitize::display_path(&paths.mind_home.join(&found.store)).into(),
        );
        obj.insert("commit".into(), item_commit(found).into());
    }
    // spec: WF-60 -- a workflow answers to its `meta.name`, which the manifest
    // does not record, so a `--json` consumer had no way to learn of a WF-24
    // divergence or a WF-29 collision that the text view printed right below.
    // Same findings, same wording, one serialized field each.
    if found.kind == ItemKind::Workflow
        && let Some(obj) = doc.as_object_mut()
    {
        let detail = workflow_detail(paths, manifest, found);
        // spec: WF-62 -- `whenToUse` as its own key, beside the bare
        // `description` the manifest records; omitted when absent.
        if let Some(when) = &detail.when_to_use {
            obj.insert(
                "when_to_use".to_string(),
                serde_json::Value::String(crate::sanitize::strip_ansi(when)),
            );
        }
        obj.insert(
            "harness_name".to_string(),
            match &detail.harness_name {
                Some(name) => serde_json::Value::String(crate::sanitize::strip_ansi(name)),
                None => serde_json::Value::Null,
            },
        );
        obj.insert(
            "workflow_findings".to_string(),
            serde_json::Value::Array(
                detail
                    .findings
                    .iter()
                    .map(|f| serde_json::Value::String(crate::sanitize::strip_ansi(f)))
                    .collect(),
            ),
        );
    }
    Ok(doc)
}

/// The text detail of one installed item, up to its out-of-date status.
fn print_item(paths: &Paths, manifest: &Manifest, found: &InstalledItem) {
    let out = crate::render::ctx();
    println!("{}", out.bold(&found.display_key()));
    if let Some(d) = &found.description {
        println!("  {}{d}", out.dim("desc    "));
    }
    println!("  {}{}", out.dim("source  "), strip_ansi(&found.source));
    // spec: PROF-29 -- the profiles the item was installed for.
    if !found.profiles.is_empty() {
        let also = if found.explicit {
            " (also learned by name)"
        } else {
            ""
        };
        println!(
            "  {}{}{also}",
            out.dim("profile "),
            found
                .profiles
                .iter()
                .map(|p| strip_ansi(p))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    println!("  {}{}", out.dim("commit  "), short(&found.commit));
    println!("  {}{}", out.dim("hash    "), short(&found.hash));
    // DSC-95: store/link paths embed the source-controlled bare name.
    println!(
        "  {}{}",
        out.dim("store   "),
        crate::sanitize::display_path(&paths.mind_home.join(&found.store))
    );
    for link in &found.links {
        println!(
            "  {}{}",
            out.dim("link    "),
            crate::sanitize::strip_ansi(link)
        );
    }
    // spec: LNK-19 -- a requirement dropped at install (LNK-18) is part of this
    // item's state, not a one-off install message, so it is shown here every
    // time the item is inspected.
    if !found.dropped_requires.is_empty() {
        println!(
            "  {}{}",
            out.dim("dropped "),
            out.yellow(&format!(
                "requires {} (unsatisfiable from a single-item link)",
                found
                    .dropped_requires
                    .iter()
                    .map(|e| crate::sanitize::strip_ansi(e))
                    .collect::<Vec<_>>()
                    .join(", ")
            ))
        );
    }
    // spec: WF-24 WF-29 -- a workflow answers to its `meta.name`, not to the
    // name printed above, so the two are shown together when they differ. This
    // is a property of the installed item, not a one-off install message, so it
    // belongs in the detail view the way LNK-19's dropped requirement does.
    // Deliberately absent from the `recall` LISTING and from `introspect`: the
    // divergence is legal and nothing mind can repair, so it would be
    // unactionable noise in the one command whose output is meant to be acted on.
    if found.kind == ItemKind::Workflow {
        for msg in workflow_detail(paths, manifest, found).findings {
            println!("  {}{}", out.dim("harness "), out.yellow(&msg));
        }
    }
}

/// What the status view reads: the catalog, the sources missing from it, the
/// manifest, and the `--kind` filter.
struct Status<'a> {
    paths: &'a Paths,
    manifest: &'a Manifest,
    catalog: &'a [CatalogItem],
    unread: &'a [catalog::Unread],
    kind: Option<ItemKind>,
}

impl<'a> Status<'a> {
    /// The source's catalog items (honoring `--kind`), sorted by key.
    fn catalog_items(&self, s: &Source) -> Vec<&'a CatalogItem> {
        let mut v: Vec<&CatalogItem> = self
            .catalog
            .iter()
            .filter(|it| it.source == s.name && self.kind.is_none_or(|k| it.kind == k))
            .collect();
        v.sort_by_key(|x| x.key());
        v
    }

    /// Why the source could not be scanned, if it could not. Its installed items
    /// are then all [`Self::orphans`], with nothing known about them upstream.
    // spec: CLI-283
    fn scan_error(&self, s: &Source) -> Option<&'a MindError> {
        self.unread
            .iter()
            .find(|(name, _)| *name == s.name)
            .map(|(_, e)| e)
    }

    /// Installed items of a source with no catalog match (removed upstream). An
    /// item is an orphan only when NO catalog item shares its stable identity
    /// (source, kind, bare_name). A pure namespace/prefix rename keeps the same
    /// bare identity, so it is NOT an orphan -- it is matched in the status loop
    /// and marked outdated. A genuinely removed-upstream item has no such match.
    fn orphans(&self, s: &Source) -> Vec<&'a InstalledItem> {
        let mut v: Vec<&InstalledItem> = self
            .manifest
            .items
            .values()
            .filter(|m| {
                m.source == s.name
                    && self.kind.is_none_or(|k| m.kind == k)
                    && m.in_catalog(self.catalog).is_none()
            })
            .collect();
        v.sort_by_key(|x| x.key());
        v
    }

    /// The installed items of sources that are not melded (honoring `--kind` and
    /// the `--source` filter), by source name.
    // spec: CLI-276
    fn unmelded(
        &self,
        registry: &Registry,
        source: Option<&str>,
    ) -> BTreeMap<&'a str, Vec<&'a InstalledItem>> {
        let melded: HashSet<&str> = registry.sources.iter().map(|s| s.name.as_str()).collect();
        let mut by_source: BTreeMap<&str, Vec<&InstalledItem>> = BTreeMap::new();
        for m in self.manifest.items.values() {
            if !melded.contains(m.source.as_str())
                && self.kind.is_none_or(|k| m.kind == k)
                && source.is_none_or(|q| source_matches_glob(&m.source, q))
            {
                by_source.entry(&m.source).or_default().push(m);
            }
        }
        by_source
    }

    /// The `recall --json` entry of a source that is not melded.
    fn unmelded_json(&self, name: &str, items: &[&InstalledItem]) -> serde_json::Value {
        let rows: Vec<serde_json::Value> = items
            .iter()
            .map(|m| {
                let mut row = serde_json::json!({
                    "key": m.display_key(),
                    "installed": true,
                    "commit": item_commit(m),
                    "orphaned": true,
                });
                insert_when_to_use(&mut row, installed_when_to_use(self.paths, m));
                row
            })
            .collect();
        serde_json::json!({
            "name": strip_ansi(name),
            "url": null,
            "commit": null,
            "namespace": null,
            "melded": false,
            "items": rows,
        })
    }

    fn print_unmelded(&self, name: &str, items: &[&InstalledItem]) {
        let out = crate::render::ctx();
        // spec: DSC-95
        println!(
            "{} {}  {}",
            out.bullet(),
            out.bold(&strip_ansi(name)),
            out.yellow("[not melded; run mind prune to remove its items]")
        );
        let rows: Vec<Vec<String>> = items
            .iter()
            .map(|m| {
                vec![
                    format!("  {}", out.warn()),
                    m.display_key(),
                    format!("installed @ {}", short(&m.commit)),
                ]
            })
            .collect();
        out.print_rows(&rows);
    }

    /// The manifest entry of a catalog item, matched by stable identity (source,
    /// kind, bare_name), so a pure namespace/prefix rename still resolves to it.
    fn installed(&self, it: &CatalogItem) -> Option<&'a InstalledItem> {
        self.manifest.install_of(it)
    }

    /// One source's entry in the `recall --json` document.
    fn source_json(&self, s: &Source) -> serde_json::Value {
        let scan_error = self.scan_error(s);
        let mut rows: Vec<serde_json::Value> = self
            .catalog_items(s)
            .iter()
            .map(|it| {
                let inst = self.installed(it);
                let mut row = serde_json::json!({
                    // DSC-95: the key embeds a source-controlled name.
                    "key": it.display_key(),
                    "installed": inst.is_some(),
                    "commit": inst.and_then(item_commit),
                });
                // spec: CLI-319
                if let Some(m) = inst.filter(|m| lags(self.paths, it, m)) {
                    row["outdated"] = true.into();
                    if let Some(key) = installed_as(it, m) {
                        row["installed_as"] = key.into();
                    }
                }
                // spec: WF-62 -- an installed workflow's `whenToUse` comes from
                // the store copy (what the harness reads); an available one's
                // from the catalog.
                let when = match inst {
                    Some(m) => installed_when_to_use(self.paths, m),
                    None => it
                        .when_to_use
                        .as_deref()
                        .filter(|_| it.kind == ItemKind::Workflow)
                        .map(crate::sanitize::strip_ansi),
                };
                insert_when_to_use(&mut row, when);
                row
            })
            .collect();
        for m in self.orphans(s) {
            let mut row = serde_json::json!({
                "key": m.display_key(),
                "installed": true,
                "commit": item_commit(m),
            });
            // spec: CLI-284 -- an unread source may still offer it.
            if scan_error.is_none() {
                row["orphaned"] = serde_json::Value::Bool(true);
            }
            // spec: DSC-123 -- still shipped, but its manifest won't parse.
            if catalog::dropped_as_unreadable(&m.source, m.kind, &m.bare_name) {
                row["unreadable"] = serde_json::Value::Bool(true);
            }
            insert_when_to_use(&mut row, installed_when_to_use(self.paths, m));
            rows.push(row);
        }
        let mut doc = serde_json::json!({
            "name": s.name,
            "url": s.url,
            "commit": s.commit,
            "namespace": s.alias, // spec: CLI-312
            "items": rows,
        });
        // spec: CLI-284
        if let Some(e) = scan_error {
            doc["error"] = error_json(e);
        }
        doc
    }

    /// Print one source's header, its status-marked item rows, and its version
    /// notes.
    fn print_source(
        &self,
        s: &Source,
        cap: Option<crate::auto_update::Level>,
        items: Vec<&CatalogItem>,
        orphans: Vec<&InstalledItem>,
    ) {
        let out = crate::render::ctx();
        // MKT-10: the header shows the manifest origin so the provenance is
        // visible in the default recall view too.
        let tokens = source_tokens(s, cap);
        // spec: CLI-283
        let scan_error = self.scan_error(s);
        let unread = match scan_error {
            Some(_) => format!("  {}", out.yellow("[could not be scanned]")),
            None => String::new(),
        };
        println!(
            "{} {}  {}{unread}{}",
            out.bullet(),
            out.bold(&strip_ansi(&s.name)),
            out.dim(&format!("[{}]", strip_ansi(&tokens))),
            s.description
                .as_deref()
                .map(|d| format!("  {d}"))
                .unwrap_or_default()
        );
        // Each item is a status-marked row; print_rows aligns the key column even
        // with the leading glyph (its visible width ignores any ANSI codes).
        let mut rows: Vec<Vec<String>> = Vec::new();
        for it in items {
            let key = it.display_key();
            match self.installed(it) {
                Some(m) => {
                    // A commit advance alone does not mark an item outdated.
                    let lag = lags(self.paths, it, m);
                    let outdated = if lag {
                        format!("  {}", out.yellow(&outdated_note(it, m)))
                    } else {
                        String::new()
                    };
                    // A stale install gets its own marker (↑), distinct from a
                    // current install (✓): installed but not up to date.
                    let marker = if lag { out.stale() } else { out.ok() };
                    rows.push(vec![
                        format!("  {marker}"),
                        key,
                        format!("installed @ {}{}", out.green(&short(&m.commit)), outdated),
                    ]);
                }
                None => rows.push(vec![
                    format!("  {}", out.available()),
                    out.dim(&key),
                    out.dim("available"),
                ]),
            }
        }
        for m in orphans {
            if scan_error.is_some() {
                rows.push(vec![
                    format!("  {}", out.warn()),
                    m.display_key(),
                    format!("installed @ {}", short(&m.commit)),
                ]);
                continue;
            }
            // spec: DSC-95
            rows.push(vec![
                format!("  {}", out.warn()),
                m.display_key(),
                format!(
                    "installed @ {} {}",
                    short(&m.commit),
                    // spec: CLI-261 -- point at the command that clears it, as
                    // the outdated marker points at `mind upgrade`. DSC-123: an
                    // item skipped for an unreadable manifest is not removed.
                    if catalog::dropped_as_unreadable(&m.source, m.kind, &m.bare_name) {
                        out.yellow("(its manifest upstream is unreadable)")
                    } else {
                        out.yellow("(removed upstream; run mind prune)")
                    }
                ),
            ]);
        }
        out.print_rows(&rows);
        // spec: VER-82 VER-90
        for mark in version_marks(s) {
            println!("  {mark}");
        }
        if let Some(hint) = version_pin_hint(self.paths, s) {
            println!("  {}", out.dim(&hint));
        }
    }
}

/// The status view (CLI-70/74): each melded source with its catalog items nested
/// beneath it, every item marked installed (with commit) or available. Items
/// installed but no longer in the source's catalog (removed upstream) are shown
/// too, marked. `--kind`/`--source` filter what is shown.
fn recall_status(
    paths: &Paths,
    kind: Option<ItemKind>,
    source: Option<&str>,
    json: bool,
) -> Result<()> {
    let manifest = Manifest::load(paths)?;
    let registry = Registry::load(paths)?;
    // CLI-86: the `--source` filter accepts a glob, matched against each source's
    // identity and trailing-suffix forms; a multi-source match is the normal case.
    // It applies before the scan, as for `probe`.
    let shown = Registry {
        sources: registry
            .sources
            .iter()
            .filter(|s| source.is_none_or(|q| source_matches_glob(&s.name, q)))
            .cloned()
            .collect(),
    };
    // spec: CLI-283
    let (catalog, unread) = catalog::scan_melded(paths, &shown);
    let status = Status {
        paths,
        manifest: &manifest,
        catalog: &catalog,
        unread: &unread,
        kind,
    };
    let filtering = kind.is_some() || source.is_some();
    let unmelded = status.unmelded(&registry, source);
    if let Some(selector) = source
        && !registry.sources.is_empty()
        && shown.sources.is_empty()
        && unmelded.is_empty()
    {
        note_unknown_source(&registry, selector);
    }

    if json {
        let docs: Vec<serde_json::Value> = shown
            .sources
            .iter()
            .map(|s| status.source_json(s))
            .chain(
                unmelded
                    .iter()
                    .map(|(name, items)| status.unmelded_json(name, items)),
            )
            .collect();
        // spec: CLI-167 - array wrapped in versioned envelope.
        return print_json_envelope(&docs);
    }

    if registry.sources.is_empty() {
        // spec: CLI-187
        println!("no sources melded; run `mind meld <owner/repo>` to add one");
        // Fall through: unmanaged lobe items are still worth showing (UNM-2).
    }

    let display_policy = policy_for_display(paths);
    let mut listed = !unmelded.is_empty();
    for s in &shown.sources {
        let items = status.catalog_items(s);
        let orphans = status.orphans(s);
        if items.is_empty() && orphans.is_empty() && filtering {
            continue; // a filter excluded everything this source offers
        }
        let cap = auto_update_cap(display_policy.as_ref(), s);
        status.print_source(s, cap, items, orphans);
        listed = true;
    }
    if !listed && !registry.sources.is_empty() {
        println!("{}", nothing_listed("", filtering));
    }
    for (name, items) in &unmelded {
        status.print_unmelded(name, items);
    }

    // UNM-2: list unmanaged lobe items after the sources. Human view only;
    // `recall --json` keeps its sources-only schema (CLI-73). `--source` excludes
    // them (they have no source); `--kind` filters as it does managed items.
    if source.is_none() {
        print_unmanaged(paths, &manifest, kind)?;
    }
    Ok(())
}

/// Print the lobe items `mind` did not install, if any.
fn print_unmanaged(paths: &Paths, manifest: &Manifest, kind: Option<ItemKind>) -> Result<()> {
    // spec: POL-73 -- which lobes to look in depends on the policy.
    if let Err(e) = paths.settings().policy() {
        crate::render::scan_warn(format!(
            "warning: unmanaged items are not listed: {}",
            crate::sanitize::strip_ansi_lines(e.to_string().trim_end())
        ));
        return Ok(());
    }
    let unmanaged: Vec<crate::unmanaged::UnmanagedItem> = crate::unmanaged::scan(paths, manifest)?
        .into_iter()
        .filter(|u| kind.is_none_or(|k| u.kind == k))
        .collect();
    if unmanaged.is_empty() {
        return Ok(());
    }
    let out = crate::render::ctx();
    println!(
        "{} {}",
        out.bullet(),
        out.bold("unmanaged: not installed by mind")
    );
    let rows: Vec<Vec<String>> = unmanaged
        .iter()
        .map(|u| {
            // spec: DSC-95 -- sanitize each path before joining, not the joined
            // string after.
            let where_ = u
                .paths
                .iter()
                .map(|p| display_path(p))
                .collect::<Vec<_>>()
                .join(", ");
            vec![
                format!("  {}", out.warn()),
                u.display_key(),
                out.dim(&where_),
            ]
        })
        .collect();
    out.print_rows(&rows);
    Ok(())
}
