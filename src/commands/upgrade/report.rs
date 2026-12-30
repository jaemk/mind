//! Collision, break, and prune checks, and the upgrade report.

use super::*;

/// Refuse upgrade renames that would collide with installed or pending items.
pub(super) fn validate_upgrade_collisions(pending: &[Upgrade], manifest: &Manifest) -> Result<()> {
    // spec: LIFE-46 CLI-232 -- called after the pending report, so a human run
    // sees the full pending list even when it then aborts. Both checks raise
    // `UpgradeRenameCollision`, which names the collision and its two remedies
    // (`mind forget`, re-meld under a namespace); `AmbiguousItem` would call it
    // a query the user never typed.
    for up in pending {
        if up.new_name == up.old.name {
            continue;
        }
        // `up.new_name` is the bare effective name (`CatalogItem::effective_name`);
        // the manifest is keyed `kind:name` (`InstalledItem::key`), so the lookup
        // key must carry the kind prefix too.
        let new_key = format!("{}:{}", up.old.kind.as_str(), up.new_name);
        if let Some(occupant) = manifest.items.get(&new_key) {
            let same_identity = occupant.kind == up.old.kind
                && occupant.bare_name == up.old.bare_name
                && occupant.source == up.old.source;
            if !same_identity {
                // spec: DSC-95 -- sanitize each field passed into the
                // error before it is embedded in the (source-controlled-name
                // carrying) Display message.
                return Err(MindError::UpgradeRenameCollision {
                    key: strip_ansi(&new_key),
                    existing: strip_ansi(&new_key),
                    existing_source: strip_ansi(&occupant.source),
                    incoming: strip_ansi(up.old.key().as_str()),
                    incoming_source: strip_ansi(&up.old.source),
                });
            }
        }
    }

    // spec: LIFE-46 -- the guard above compares each rename against the
    // PRE-EXISTING manifest, but two pending items in ONE batch can converge on
    // the same target key when neither key is occupied yet (each source drops
    // its prefix in the same upgrade). The first install then becomes the
    // second's "previous version" and is evicted silently. Detect a duplicate
    // target key WITHIN `pending` too (verified: sources `jx:review` and
    // `jy:review` both dropping their prefixes). The result key of an item that
    // is not renaming is its unchanged key, so a rename colliding with a
    // non-renaming sibling is caught as well.
    {
        use std::collections::HashMap;
        let mut seen: HashMap<String, &Upgrade> = HashMap::new();
        for up in pending {
            let key = format!("{}:{}", up.old.kind.as_str(), up.new_name);
            if let Some(prev) = seen.get(&key) {
                let same_identity = prev.old.kind == up.old.kind
                    && prev.old.bare_name == up.old.bare_name
                    && prev.old.source == up.old.source;
                if !same_identity {
                    // spec: DSC-95
                    return Err(MindError::UpgradeRenameCollision {
                        key: strip_ansi(&key),
                        existing: strip_ansi(prev.old.key().as_str()),
                        existing_source: strip_ansi(&prev.old.source),
                        incoming: strip_ansi(up.old.key().as_str()),
                        incoming_source: strip_ansi(&up.old.source),
                    });
                }
            } else {
                seen.insert(key, up);
            }
        }
    }

    Ok(())
}

/// What `upgrade` should do with one installed item before the catalog lookup.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum UpgradeDisposition {
    /// The item is outside the scoped item-ref selection: skip silently.
    OutOfScope,
    /// In scope, but its source is barred by the locked policy allowlist
    /// (POL-12): print a skip line.
    PolicyBlocked,
    /// In scope, under a locked policy, but its recorded source name matches
    /// no registered source at all (spec: POL-69): print a skip line that
    /// says so, distinct from `PolicyBlocked`. The item is still not
    /// upgraded (fail closed, POL-68), but the reason is that the source was
    /// unmelded, not that it fell outside the allowlist.
    SourceNotRegistered,
    /// In scope and permitted: consider it for an upgrade.
    Consider,
}

/// The identity to match a *recorded* source name against the managed policy
/// allowlist (spec: POL-67).
///
/// A name recorded on an installed item or an install target is an instance
/// identity, which may carry an item-link `#path` and/or a consumer `@alias`
/// suffix. The allowlist matches the base `host/owner/repo`, and the only
/// sound way to recover that from a name is structurally, through the
/// registered source itself; scanning the string for the first `#`/`@` is a
/// policy bypass (POL-68).
///
/// A name with no registered source has no structural base identity, so it is
/// returned unchanged and will simply fail to match (fail closed). That state
/// means an installed item outlived its source, which `introspect` reports.
pub(in crate::commands) fn policy_identity(registry: &Registry, source_name: &str) -> String {
    registry
        .find(source_name)
        .map(|s| s.base_identity())
        .unwrap_or_else(|| source_name.to_string())
}

/// Decide an installed item's `upgrade` disposition. The item-ref filter and
/// the source scope are both applied first (POL-12 ordering fix, CLI-232): a
/// scoped `upgrade <item>` or a scoped `sync <source> --upgrade` must not emit
/// policy-skip lines for sources the user never selected. The policy block is
/// only ever reported for items that passed both filters.
pub(super) fn upgrade_item_disposition(
    installed: &crate::manifest::InstalledItem,
    filter: Option<&crate::resolve::ItemRef>,
    // spec: CLI-232 -- H2 fix: `sync <source> --upgrade`'s source scope. `None`
    // means every source is in scope (the unscoped `mind upgrade` behavior is
    // unchanged); `Some(set)` restricts consideration to installed items whose
    // recorded source name is in `set`, exactly like `filter` restricts by item.
    source_scope: Option<&HashSet<String>>,
    // spec: TUI-72 TUI-73 - the TUI's confirmed-set apply scope: `None` means
    // unrestricted by key (every non-TUI caller); `Some(set)` restricts
    // consideration to installed items whose exact key (`kind:name`) is in
    // `set`, so `UpgradeOpts::keys` acts on precisely the confirmed items.
    key_scope: Option<&HashSet<String>>,
    policy: Option<&Policy>,
    registry: &Registry,
) -> UpgradeDisposition {
    if let Some(f) = filter
        && !crate::resolve::installed_matches_glob(installed, f)
    {
        return UpgradeDisposition::OutOfScope;
    }
    if let Some(scope) = source_scope
        && !scope.contains(&installed.source)
    {
        return UpgradeDisposition::OutOfScope;
    }
    if let Some(scope) = key_scope
        && !scope.contains(installed.key().as_str())
    {
        return UpgradeDisposition::OutOfScope;
    }
    if let Some(policy) = policy
        && policy.lock()
    {
        // spec: POL-69 -- distinguish "no registered source has this name"
        // (POL-68's fail-closed fallback: no base pattern can admit the
        // recorded name verbatim) from "a registered source's base identity
        // is outside the allowlist". Both still refuse the upgrade, but only
        // the latter is actually a policy-allowlist decision.
        if registry.find(&installed.source).is_none() {
            return UpgradeDisposition::SourceNotRegistered;
        }
        if !policy.allow_matches(&policy_identity(registry, &installed.source)) {
            return UpgradeDisposition::PolicyBlocked;
        }
    }
    UpgradeDisposition::Consider
}

/// Warn about a compatible release move that looks breaking (VER-65): it
/// drops an installed item, changes an installed item's kind, or removes the
/// referent of a `{{ns:}}` token in an installed item. Advisory: the upgrade
/// carries on. `scope` limits it to the sources the pass touches.
// spec: VER-65
pub(super) fn warn_apparent_breaks(
    registry: &Registry,
    manifest: &Manifest,
    catalog: &[CatalogItem],
    scope: Option<&HashSet<String>>,
    // spec: LIFE-58 -- items this pass prunes (LIFE-57): their drop is
    // handled, so it is neither warned about nor hinted at.
    prunes: &[crate::manifest::InstalledItem],
    out: &crate::render::OutputCtx,
) {
    let mut any_drop = false;
    for source in &registry.sources {
        let Pin::Version(vp) = &source.pin else {
            continue;
        };
        if scope.is_some_and(|s| !s.contains(&source.name)) {
            continue;
        }
        let (Some(to), Some(commit)) = (vp.resolved.as_deref(), source.commit.as_deref()) else {
            continue;
        };
        let installed: Vec<&crate::manifest::InstalledItem> = manifest
            .items
            .values()
            .filter(|i| i.source == source.name)
            .collect();
        let Some(moved) = installed.iter().find(|i| i.commit != commit) else {
            continue;
        };
        let from = moved.version.as_deref().unwrap_or("?");
        // A move from outside the range is a breaking release the user took
        // (VER-62, VER-63): expected to break, so only a compatible one is
        // called out. Its drops still earn the `mind prune` hint.
        let compatible = match (vp.parsed_range(), crate::version::Version::parse(from)) {
            (Some(range), Some(v)) => range.matches(&v),
            _ => true,
        };
        let siblings: Vec<&CatalogItem> =
            catalog.iter().filter(|c| c.source == source.name).collect();
        let cases = apparent_break_cases(
            installed
                .iter()
                .filter(|i| !prunes.iter().any(|p| p.key() == i.key()))
                // spec: DSC-123 -- skipped for an unreadable manifest, not dropped.
                .filter(|i| !catalog::dropped_as_unreadable(&i.source, i.kind, &i.bare_name))
                .map(|i| OldItem {
                    kind: i.kind,
                    name: &i.bare_name,
                    plugin: i
                        .in_catalog(catalog)
                        .map_or(i.plugin.as_deref(), |c| c.plugin.as_deref()),
                    key: i.display_key(),
                }),
            &siblings,
        );
        for case in cases {
            any_drop |= case.starts_with("drops ");
            if !compatible {
                continue;
            }
            let line = format!(
                "{} {from} -> {} looks breaking: {case}",
                strip_ansi(&source.name),
                strip_ansi(to)
            );
            if out.json {
                eprintln!("{} {line}", out.warn());
            } else {
                println!("{} {line}", out.warn());
            }
        }
    }
    // spec: CLI-245 -- a dropped item is never upgraded, so the warning
    // repeats until it is forgotten; point at the one command that does that.
    if any_drop {
        eprintln!("hint: run `mind prune` to remove items a source no longer offers");
    }
}

/// Whether `source`'s checked-out `mind.toml` declares `[source] prune = true`
/// (LIFE-57). An unreadable or invalid file reads as not declaring it.
// spec: LIFE-57
pub(crate) fn declares_prune(paths: &Paths, source: &crate::source::Source) -> bool {
    matches!(MindToml::load(&source.clone_dir(paths)), Ok(Some(t)) if t.source.prune)
}

/// List the items an upgrade pass prunes (LIFE-57).
pub(super) fn print_prunes(prunes: &[crate::manifest::InstalledItem]) {
    if prunes.is_empty() {
        return;
    }
    let out = crate::render::ctx();
    let n = prunes.len();
    let noun = if n == 1 { "item" } else { "items" };
    println!("{n} {noun} removed upstream, to prune (the source declares `prune`):\n");
    for item in prunes {
        // spec: DSC-95
        println!(
            "  {} {} {}",
            out.warn(),
            item.display_key(),
            out.dim(&format!("[{}]", strip_ansi(&item.source)))
        );
    }
    println!();
}

/// List the profile leftovers an upgrade pass prunes (PROF-39).
pub(super) fn print_left_prunes(items: &[crate::manifest::InstalledItem]) {
    if items.is_empty() {
        return;
    }
    let out = crate::render::ctx();
    let n = items.len();
    let noun = if n == 1 { "item" } else { "items" };
    println!(
        "{n} {noun} no longer in the enabled profiles, to prune (the source declares `prune`):\n"
    );
    for item in items {
        // spec: DSC-95
        println!(
            "  {} {} {}",
            out.warn(),
            item.display_key(),
            out.dim(&format!("[{}]", strip_ansi(&item.source)))
        );
    }
    println!();
}

/// An item as it was before a move, for [`apparent_break_cases`].
pub(crate) struct OldItem<'a> {
    pub kind: ItemKind,
    /// Bare name.
    pub name: &'a str,
    /// The marketplace plugin that offers it.
    pub plugin: Option<&'a str>,
    /// As it is shown.
    pub key: String,
}

/// The VER-65 cases a move from `old` items to the catalog `siblings` shows:
/// an item gone from the catalog, an item whose name now has another kind, and
/// a `{{ns:}}` token in an item's new text whose referent is gone. Shared by
/// `upgrade` (VER-65) and `review` (VER-130).
// spec: VER-65 MKT-23 MKT-24
pub(crate) fn apparent_break_cases<'a>(
    old: impl IntoIterator<Item = OldItem<'a>>,
    siblings: &[&CatalogItem],
) -> Vec<String> {
    let names = crate::namespace::Siblings::new(siblings.iter().map(|c| c.as_sibling()));
    let mut cases: Vec<String> = Vec::new();
    for old in old {
        let (kind, bare, key) = (old.kind, old.name, old.key);
        let same_name: Vec<&&CatalogItem> = siblings
            .iter()
            .filter(|c| c.name == bare && c.plugin.as_deref() == old.plugin)
            .collect();
        let Some(cat) = same_name.iter().find(|c| c.kind == kind) else {
            match same_name.first() {
                None => cases.push(format!("drops {key}")),
                Some(c) => cases.push(format!(
                    "changes {} from {} to {}",
                    strip_ansi(bare),
                    kind.as_str(),
                    c.kind.as_str()
                )),
            }
            continue;
        };
        for name in crate::namespace::referenced_names(&catalog::read_item_text(cat)) {
            if names.scope(old.plugin).ns_name(&name).is_err() {
                cases.push(format!(
                    "removes {} referenced by {key}",
                    strip_ansi(&format!("{{{{ns:{name}}}}}")),
                ));
            }
        }
    }
    cases
}

pub(super) struct Upgrade {
    pub(in crate::commands) cat: CatalogItem,
    pub(in crate::commands) old: crate::manifest::InstalledItem,
    pub(in crate::commands) new_commit: String,
    pub(super) new_hash: String,
    pub(super) new_name: String,
    /// The homes the store copy moves between, when its source moved (HOME-8).
    pub(super) home_move: Option<(std::path::PathBuf, std::path::PathBuf)>,
    /// Where the item's links move (LOBE-5): the source's own lobe, or `None`
    /// inside for the configured lobes. `None` outside when they stay put.
    pub(in crate::commands) relink: Option<Option<std::path::PathBuf>>,
    /// The store copy is gone and is put back (CLI-271).
    pub(super) restore: bool,
}

/// Whether `item`'s links are not where its source's lobe puts them (LOBE-5),
/// and if so where they go: `Some(Some(root))` for the source's lobe,
/// `Some(None)` back to the configured lobes. A linkable item is misplaced
/// when the lobe it recorded at install differs from the one in effect now,
/// or, with a lobe in effect, when it still records a link under the default
/// lobe that is not under that lobe (one an earlier run could not remove).
/// An item from a source that never had a lobe is never misplaced, so where
/// the configured lobes point does not matter here.
// spec: LOBE-5
pub(in crate::commands) fn links_misplaced(
    paths: &Paths,
    item: &crate::manifest::InstalledItem,
    cat: &CatalogItem,
) -> Result<Option<Option<std::path::PathBuf>>> {
    use std::path::Path;
    let linkable = cat.link_rel.is_some() || paths.default_link_rel(cat.kind, &cat.name).is_some();
    if !linkable {
        return Ok(None);
    }
    let root = paths.effective_source_lobe(&item.source)?;
    if item.lobe.as_deref().map(Path::new) != root.as_deref() {
        return Ok(Some(root));
    }
    if let Some(root) = root {
        let default = paths.default_lobe_path()?;
        let stale = item
            .links
            .iter()
            .map(Path::new)
            .any(|l| l.starts_with(&default) && !l.starts_with(&root));
        if stale {
            return Ok(Some(Some(root)));
        }
    }
    Ok(None)
}

pub(super) fn print_upgrade_report(
    paths: &Paths,
    registry: &Registry,
    pending: &[Upgrade],
    tracking: &ProfileTracking,
) {
    let out = crate::render::ctx();
    // spec: PROF-21 -- additions are listed with the profile they joined.
    print_profile_additions(tracking);
    let n = pending.len();
    if n == 0 {
        return;
    }
    let (noun, verb) = if n == 1 {
        ("item", "has")
    } else {
        ("items", "have")
    };
    // spec: HOME-8 LOBE-5 CLI-271 -- a batch of home moves, relinks, and
    // restored store copies alone is not an upstream change: it is headed "to
    // move" when any item changes home, else "to relink" when any item's links
    // move, else "to restore".
    let unchanged = pending
        .iter()
        .all(|up| up.new_hash == up.old.hash && up.new_name == up.old.name);
    if unchanged && pending.iter().any(|up| up.home_move.is_some()) {
        println!("{n} {noun} to move:\n");
    } else if unchanged && pending.iter().any(|up| up.relink.is_some()) {
        println!("{n} {noun} to relink:\n");
    } else if unchanged {
        println!("{n} {noun} to restore:\n");
    } else {
        println!("{n} {noun} {verb} upstream changes:\n");
    }
    for up in pending {
        // spec: DSC-95 -- sanitize every source-controlled field before
        // composing the line (not the composed line after): this report
        // prints right before a default-yes confirmation, so an unterminated
        // escape in one field must not be able to consume a later one and
        // read as "nothing to do".
        let cat_name = crate::sanitize::strip_ansi(&up.cat.name);
        let cat_source = crate::sanitize::strip_ansi(&up.cat.source);
        let old_name = crate::sanitize::strip_ansi(&up.old.name);
        let new_name = crate::sanitize::strip_ansi(&up.new_name);
        if up.new_name != up.old.name {
            println!(
                "  {} {} {} {}  rename {} -> {}",
                out.warn(),
                up.cat.kind,
                cat_name,
                out.dim(&format!("[{cat_source}]")),
                old_name,
                out.green(&new_name)
            );
        } else {
            println!(
                "  {} {} {}",
                out.warn(),
                up.cat.display_key(),
                out.dim(&format!("[{cat_source}]"))
            );
        }
        println!(
            "    {}    {} -> {}",
            out.dim("hash"),
            short(&up.old.hash),
            short(&up.new_hash)
        );
        // spec: HOOK-208 -- a linked directory may have no commit to show.
        if !(up.old.commit.is_empty() && up.new_commit.is_empty()) {
            println!(
                "    {}  {} -> {}",
                out.dim("commit"),
                short(&up.old.commit),
                short(&up.new_commit)
            );
        }
        if let Some((from, to)) = &up.home_move {
            println!(
                "    {}    {} -> {}",
                out.dim("home"),
                crate::sanitize::display_path(from),
                crate::sanitize::display_path(to)
            );
        }
        // spec: CLI-271
        if up.restore {
            println!("    {}   missing, to be reinstalled", out.dim("store"));
        }
        // spec: LOBE-5 LOBE-8
        if let Some(to) = &up.relink {
            let to = match to {
                Some(root) if paths.lobe_outside_homes(root) => out.bold(&format!(
                    "{}, a directory outside every mind home",
                    crate::sanitize::display_path(root)
                )),
                Some(root) => crate::sanitize::display_path(root),
                None => "the configured lobes".to_string(),
            };
            println!("    {}    -> {to}", out.dim("lobe"));
        }
        // spec: VER-60 -- a version-pinned source shows the release delta too.
        if let Some(src) = registry.find(&up.cat.source)
            && let Pin::Version(vp) = &src.pin
            && src.commit.as_deref() == Some(up.new_commit.as_str())
            && let Some(to) = &vp.resolved
        {
            println!(
                "    {} {} -> {}",
                out.dim("version"),
                up.old.version.as_deref().unwrap_or("?"),
                to
            );
        }
        if let Some(src) = registry.find(&up.cat.source)
            && !up.old.commit.is_empty()
            && !up.new_commit.is_empty()
            && let Some(url) = src.compare_url(&up.old.commit, &up.new_commit)
        {
            println!("    {}    {url}", out.dim("diff"));
        }
        println!();
    }
}
