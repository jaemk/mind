//! Building a `CatalogItem` from its files: frontmatter metadata, declared hooks, tool fields, and `[[items]]` overrides.

use super::*;

/// Read a lifecycle hook scalar (`install:`/`update:`/`uninstall:`, HOOK-130)
/// from an item's already-read meta file frontmatter. Read for EVERY kind: a
/// skill's `SKILL.md`, a tool's `TOOL.md`, and an agent's, rule's, or command's
/// own `.md`, so an item can declare its own hooks without the source's root
/// manifest having to become authoritative for the whole repo. An empty or
/// whitespace-only value is treated as absent (HOOK-3).
///
/// spec: HOOK-130
pub(super) fn lifecycle_frontmatter(meta_text: &str, key: &str) -> Option<String> {
    nonempty(frontmatter::field(meta_text, key))
}

/// The hooks an item declares for itself, for an item whose root `mind.toml`
/// `[[items]]` entry declared none (or that was found by convention, which has
/// no entry at all): the item directory's own `mind.toml` `[[hooks]]`
/// (HOOK-131) when it declares any, else the item's frontmatter scalars
/// (HOOK-130), each as one required hook of its event.
///
/// The two sites do not merge (HOOK-132). Only a directory-backed kind can
/// carry an item manifest; an agent, rule, or command IS its file and has no
/// directory of its own to put one in.
///
/// `Ok(None)` means "drop this item": its own `mind.toml` is unreadable as an
/// item manifest, and a warning naming the file has been printed (DSC-98). The
/// failure is scoped to the item rather than the scan, so one stray manifest in
/// one source cannot take down `recall`/`probe`/`learn` for every melded
/// source; dropping the item (rather than treating it as hook-free) keeps the
/// HOOK-131 guarantee that a malformed manifest never degrades to "this item
/// declares no hooks", since an item nobody is offered can run no hook.
// spec: HOOK-131 HOOK-132 DSC-98
pub(super) fn item_declared_hooks(
    manifest_dir: Option<&Path>,
    source: &Source,
    kind: ItemKind,
    name: &str,
    path: &Path,
    meta_text: &str,
) -> Result<Option<Vec<ResolvedHook>>> {
    // HOOK-131: the source's own root `mind.toml` is never read as an item
    // manifest. An item may point AT the source root (`[[items]] path = "."`),
    // where the two files are the same file; reading it as an item manifest
    // would reject the source's own inventory as an unknown key.
    // `path.is_dir()`: a declared skill may point at its `SKILL.md` rather than
    // the directory holding it, and a file has no item manifest beside it.
    if matches!(kind, ItemKind::Skill | ItemKind::Tool)
        && path.is_dir()
        && !manifest_dir.is_some_and(|dir| same_dir(path, dir))
    {
        let manifest_path = path.join("mind.toml");
        let loaded = crate::discovery::mindfile::ItemToml::load(path)
            .and_then(|m| m.map(|m| m.resolved_hooks(&manifest_path)).transpose());
        match loaded {
            Ok(Some(hooks)) if !hooks.is_empty() => return Ok(Some(hooks)),
            Ok(_) => {}
            // spec: DSC-98 DSC-102
            Err(e) => {
                record_unreadable(&source.name, kind, name);
                warn_dropped(
                    source,
                    &format!("{} '{}'", kind.as_str(), crate::sanitize::strip_ansi(name)),
                    &e.to_string(),
                );
                return Ok(None);
            }
        }
    }
    let mut out: Vec<ResolvedHook> = Vec::new();
    for (key, event) in [
        ("install", HookEvent::Install),
        ("update", HookEvent::Update),
        ("uninstall", HookEvent::Uninstall),
    ] {
        if let Some(run) = lifecycle_frontmatter(meta_text, key) {
            out.push(ResolvedHook {
                run,
                name: None,
                optional: false,
                event,
            });
        }
    }
    Ok(Some(out))
}

/// Whether two paths name the same directory, comparing canonicalized forms
/// (so `<root>/.` and `<root>` match) and falling back to the literal paths
/// when either cannot be canonicalized.
pub(super) fn same_dir(a: &Path, b: &Path) -> bool {
    let canon = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    canon(a) == canon(b)
}

/// Trim a value and treat an empty/whitespace-only string as absent (HOOK-3).
pub(super) fn nonempty(v: Option<String>) -> Option<String> {
    v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// Resolve a tool's `bin`/`build`: an explicit `mind.toml` value wins, else the
/// `TOOL.md` frontmatter value. A blank value is an absent one (TOOL-5).
/// Always `None` for a non-tool kind.
pub(super) fn tool_field(
    kind: ItemKind,
    explicit: Option<String>,
    meta_text: &str,
    key: &str,
) -> Option<String> {
    if kind != ItemKind::Tool {
        return None;
    }
    nonempty(explicit).or_else(|| nonempty(frontmatter::field(meta_text, key)))
}

/// Field overrides from a `[[items]]` declaration, plus the per-item scan
/// context. Every override field is empty for convention discovery
/// (`make_item`); a `mind.toml` item supplies the ones it declares
/// (`from_decl`). Each takes precedence over the frontmatter fallback.
#[derive(Default)]
pub(super) struct ItemOverrides<'a> {
    pub(super) description: Option<String>,
    pub(super) link: Option<String>,
    pub(super) bin: Option<String>,
    pub(super) build: Option<String>,
    /// The item's fully resolved lifecycle hooks (HOOK-86) in execution order:
    /// the scalar install/update/uninstall shorthand folded in ahead of any
    /// `[[items.hooks]]` array entries. `Some` only when the `[[items]]` entry
    /// declared at least one hook, which makes it authoritative for this item
    /// (HOOK-132); `None` lets `build_item` fall through to the item's own
    /// declaration sites (its directory manifest, else its frontmatter).
    pub(super) hooks: Option<Vec<ResolvedHook>>,
    /// The item's own `[[items]].ignore` (IGN-1), when it declared one. `None`
    /// means "not declared", which `resolve_ignores` fills from the source
    /// list; `Some(vec![])` is an explicit "no patterns" that overrides it.
    pub(super) ignore: Option<Vec<String>>,
    /// The directory whose `mind.toml` is the SOURCE's manifest, never an
    /// item's (HOOK-131): an item whose path IS that directory
    /// (`[[items]] path = "."`) must not have the source's own inventory read
    /// as its item manifest.
    ///
    /// Not simply the clone root: a convention scan passes the SCAN root, which
    /// is `clone_root.join(r)` for each `[source].roots` / `--root` entry, and
    /// a plugin scan passes the plugin root. So the guard fires only when an
    /// item sits at the root it was scanned from -- which is where the two
    /// files could be the same file. `None` disables the guard entirely.
    pub(super) manifest_dir: Option<&'a Path>,
}

/// The single `CatalogItem` constructor: it applies the override-then-frontmatter
/// fallback policy once, so convention discovery and `[[items]]` declarations
/// share one definition of how each field is resolved.
///
/// `Ok(None)` means the item is dropped from the catalog with a warning already
/// printed: today only DSC-98 (an unreadable item manifest) does that.
///
/// spec: DSC-91 -- the meta file (`SKILL.md`/`TOOL.md`/agent/rule/command
/// `.md`) is read ONCE here, size-capped, and every frontmatter lookup below
/// runs against that one text; an oversized meta file fails the scan with
/// `MindError::MetadataTooLarge` instead of being read in full.
///
/// spec: WF-55 -- with one exception, the workflow. A workflow's "meta file" is
/// its whole `.js` body, so the cap would make one oversized file fail the scan
/// of the entire source. The read stays capped (a source is untrusted), but for
/// this kind an over-cap file reads as NO readable metadata and the item is
/// catalogued without a description, which is the WF-5 "yields nothing" case
/// and lands in WF-30's `workflow-unloadable` report.
pub(super) fn build_item(
    source: &Source,
    prefix: &Option<String>,
    kind: ItemKind,
    name: String,
    path: PathBuf,
    meta: &Path,
    ov: ItemOverrides<'_>,
) -> Result<Option<CatalogItem>> {
    // L14: one capped read per item per scan. Each `frontmatter::field` call
    // below parses this text rather than re-reading the file, so adding a key
    // to the set an item may declare costs no additional I/O.
    // spec: RES-5 -- a resource carries no metadata of its own, so nothing is
    // read from it: no description, `requires`, `expand`, or hook scalars,
    // whatever its extension, and a large data file cannot trip the cap.
    let meta_text = if kind == ItemKind::Resource {
        String::new()
    } else {
        match frontmatter::text_capped(meta) {
            Ok(text) => text,
            // spec: WF-55 -- workflows only. Every other kind keeps DSC-91's
            // hard failure: their meta file is a small header beside the
            // content, and an 8 MiB one is a defect worth stopping on, not
            // something to catalogue with a silently missing description.
            Err(MindError::MetadataTooLarge { .. }) if kind == ItemKind::Workflow => String::new(),
            Err(e) => return Err(e),
        }
    };
    // HOOK-132: exactly one declaration site supplies an item's hooks. A
    // `[[items]]` entry that declared any is authoritative and the caller passes
    // it here (`ItemDecl::resolved_item_hooks`: scalar shorthand folded ahead of
    // the `[[items.hooks]]` array). Otherwise the item speaks for itself, via
    // its own directory manifest (HOOK-131) or its frontmatter (HOOK-130).
    let hooks = match ov.hooks {
        Some(hooks) => hooks,
        None => {
            match item_declared_hooks(ov.manifest_dir, source, kind, &name, &path, &meta_text)? {
                Some(hooks) => hooks,
                // spec: DSC-98 -- the item's own manifest is unreadable; drop
                // the item (warned) instead of the whole scan.
                None => return Ok(None),
            }
        }
    };
    // DEP-4: read the `requires:` frontmatter scalar and split on whitespace.
    // This is always read from `meta` regardless of kind; absent or empty -> empty Vec.
    let requires: Vec<String> = frontmatter::field(&meta_text, "requires")
        .map(|s| s.split_whitespace().map(str::to_owned).collect())
        .unwrap_or_default();
    // NS-57: read the `expand:` frontmatter scalar the same way -- a
    // whitespace-split list of item-relative files to expand tokens in, even
    // though they are not markdown. Absent or empty -> empty Vec. A leading `./`
    // is dropped here, so every reader compares an entry with an item-relative
    // path as it is.
    let expand: Vec<String> = frontmatter::field(&meta_text, "expand")
        .map(|s| s.split_whitespace().map(without_cur_dir).collect())
        .unwrap_or_default();
    // NS-56: a `description:` (or any other non-`name:` frontmatter field) may
    // carry a `{{ns:name}}` token wrapped by `templatize`/`review --fix`. The
    // catalog is a display surface (`recall`/`probe`/`dump`), not the expanded
    // store copy, so flatten it to the bare name here -- the single capture
    // point -- rather than showing the raw token to a human.
    //
    // spec: DSC-94 -- B4: a source-controlled description (frontmatter or an
    // `[[items]]` override) reaches every display surface (`recall`, `probe
    // --no-tui`, `--json`) from this one capture point, so sanitize it here
    // exactly as the plugin-manifest path already does (commands/), closing
    // the raw-ANSI/bidi-override gap for the biggest funnel of source text.
    //
    // spec: WF-4 WF-5 WF-51 -- a workflow's description and `whenToUse` come
    // from its `meta` object rather than a frontmatter block, read out of the
    // same one capped text (`meta_text` IS the whole `.js` file here). An
    // `[[items]].description` override still wins, as for every kind (DSC-32),
    // and leaves `whenToUse` standing.
    let wf_meta = if kind == ItemKind::Workflow {
        crate::workflow::meta::parse(&meta_text)
    } else {
        crate::workflow::meta::WorkflowMeta::default()
    };
    let sanitized = |d: String| crate::sanitize::strip_ansi(&namespace::flatten_display(&d));
    let description = match ov.description {
        Some(d) => Some(d),
        None => match kind {
            // A blank `description: ''` is no description, so it reads as the
            // WF-5 "yields nothing" case rather than an empty one.
            ItemKind::Workflow => wf_meta.description.filter(|d| !d.trim().is_empty()),
            _ => frontmatter::field(&meta_text, "description"),
        },
    }
    .map(sanitized);
    let when_to_use = wf_meta
        .when_to_use
        .filter(|w| !w.trim().is_empty())
        .map(sanitized);
    Ok(Some(CatalogItem {
        kind,
        name,
        source: source.name.clone(),
        plugin: None,
        prefix: prefix.clone(),
        path,
        description,
        when_to_use,
        link_rel: ov.link,
        bin: tool_field(kind, ov.bin, &meta_text, "bin"),
        build: tool_field(kind, ov.build, &meta_text, "build"),
        requires,
        // spec: IGN-1 -- carried as declared; `resolve_ignores` fills a `None`
        // from the source-level list once the whole scan is in hand.
        ignore: ov.ignore,
        expand,
        hooks,
    }))
}

/// `entry` without a leading `./` (or several), which names the same file.
fn without_cur_dir(entry: &str) -> String {
    let mut rest = entry;
    while let Some(next) = rest.strip_prefix("./") {
        rest = next.trim_start_matches('/');
    }
    rest.to_string()
}
