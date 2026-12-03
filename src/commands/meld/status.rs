//! The meld JSON result, `source status`, and setting a source's namespace.

use super::*;

/// Build and emit the single meld JSON result (CLI-153, CLI-156).
///
/// Called by the dispatcher in `main.rs` after both the registration step
/// (`meld()`) and the post-meld install step (`install_source_items`)
/// have completed, so ONE object covers both outcomes.
///
/// `installed` contains the effective keys installed in this call.
/// `pending` is non-zero when `--yes` was absent and items remain to install.
// spec: CLI-153 CLI-156
///
/// `profiles` is the enabled profile set when the install went through
/// profiles (PROF-18), `None` otherwise.
pub(crate) fn emit_meld_json_result(
    summary: MeldSummary,
    installed: Vec<String>,
    pending: usize,
    profiles: Option<Vec<String>>,
) -> Result<()> {
    // spec: CLI-153 -- a top-level meld registers its source unless the user
    // aborted at an install-hook prompt (HOOK-21), so none added is an abort.
    let outcome = if summary.added == 0 {
        "aborted"
    } else {
        "melded"
    };
    let mut result = MutationResult::new("meld", &summary.source_name, outcome);
    result.profiles = profiles;
    result.count = Some(summary.added);
    result.skipped = summary.skipped;
    // spec: DSC-95 -- `installed` rides straight off `learn_collecting`'s raw
    // (unsanitized) keys; sanitize each one before it lands in the `--json`
    // envelope, mirroring `learn()`'s own `result.installed` assignment.
    result.installed = installed.iter().map(|k| strip_ansi(k)).collect();
    if pending > 0 {
        result.pending_items = Some(pending);
    }
    print_json(&result)
}

/// Print every item the source offers with its install state and the source
/// commit it was installed from, noting items whose commit lags the source
/// (CLI-12). Items are matched to the manifest by stable identity (source, kind,
/// bare name), so a prefix change does not lose them.
pub(in crate::commands) fn source_status(paths: &Paths, source_name: &str) -> Result<()> {
    let out = crate::render::ctx();
    let registry = Registry::load(paths)?;
    let Some(source) = registry.find(source_name) else {
        return Err(MindError::SourceNotFound {
            name: source_name.to_string(),
        });
    };
    // spec: CLI-213 -- `meld`'s already-melded branch reaches this, and meld's own
    // scan hard-fails on any scan error. `catalog::scan` would degrade a
    // `LinkedSourceGone` source into `Ok(vec![])` and print it as a healthy source
    // with "0 item(s)", contradicting the stderr warning next to it.
    let items = scan_one(paths, source)?;
    let manifest = Manifest::load(paths)?;

    let head = source
        .commit
        .as_deref()
        .map(short)
        .unwrap_or_else(|| "?".to_string());
    println!(
        "{} {source_name}: {} item(s) (source @ {head})",
        out.bullet(),
        items.len()
    );
    for it in &items {
        let installed = manifest
            .items
            .values()
            .find(|m| m.source == it.source && m.kind == it.kind && m.bare_name == it.name);
        match installed {
            Some(m) => {
                // CLI-75 / LIFE-11: an item is outdated exactly when `upgrade`
                // would act on it -- its source-content hash changed, or its
                // effective name changed (a namespace/prefix rename). A commit
                // advance that did not touch the item's content or name does NOT
                // mark it outdated; `upgrade` would report nothing pending for it.
                //
                // CLI-75: `upgrade` aborts the whole run via `?` when it cannot
                // hash the source content. This best-effort listing marker cannot
                // abort -- it must still print the other rows -- so it errs toward
                // flagging: a hash-computation error counts as drift (outdated)
                // rather than being silently read as "up to date". The same
                // hash-error-counts-as-lag rule is applied at all four marker
                // sites for consistency.
                let hash_lag = it.content_hash().map_or(true, |h| h != m.hash);
                let rename_lag = it.effective_name() != m.name;
                let stale = hash_lag || rename_lag;
                let lag = if stale {
                    out.yellow(" (outdated; run `mind upgrade`)")
                } else {
                    String::new()
                };
                // Stale installs use the ↑ marker, distinct from ✓ for current.
                let marker = if stale { out.stale() } else { out.ok() };
                // spec: DSC-95
                println!(
                    "  {} {}  installed @ {}{}",
                    marker,
                    it.display_key(),
                    out.green(&short(&m.commit)),
                    lag
                );
            }
            // spec: CLI-225 -- `it.key()` is a source-influenced `kind:name`
            // identity and lands in a pasteable `mind learn` remedy, so it is
            // shell-quoted before printing rather than framed in bare single
            // quotes.
            // spec: DSC-95 -- sanitize before shell-quoting too, so a
            // control/ANSI byte cannot ride the pasteable remedy either.
            None => println!(
                "  {} {}  not installed (run `mind learn {}`)",
                out.available(),
                it.display_key(),
                crate::sanitize::shell_quote(&it.display_key())
            ),
        }
    }
    Ok(())
}

/// Set (or clear) the namespace prefix for a source, enforcing the mutability
/// lock (NS-30/CLI-161): the prefix may only change while no items from the
/// source are installed. If items are installed and the requested prefix differs
/// from the current one, returns `NamespaceLocked` listing those items. When the
/// prefix is unchanged nothing is written. Exported for the TUI source-details
/// dialog (TUI-53).
///
/// This changes the source's effective display prefix (`alias`), not its identity
/// (STO-58): the identity alias (`as_alias`) is fixed at meld, so this never
/// renames the source or relocates its clone.
pub fn set_source_namespace(
    paths: &Paths,
    source_name: &str,
    new_alias: Option<String>,
) -> Result<()> {
    // NS-25: validate the prefix (validate_prefix accepts None/empty).
    if let Some(ref a) = new_alias {
        crate::namespace::validate_prefix(a)?;
    }
    let mut registry = Registry::load(paths)?;
    let Some(source) = registry.sources.iter_mut().find(|s| s.name == source_name) else {
        return Ok(()); // source not found; nothing to change
    };
    let current = source.alias.clone().unwrap_or_default();
    let requested = new_alias.clone().unwrap_or_default();
    if current == requested {
        return Ok(()); // no change; nothing to do
    }
    // NS-30/CLI-161: check whether any of this source's items are installed.
    // DSC-95: `MindError::NamespaceLocked`'s `#[error(...)]` Display joins
    // `items` verbatim into the rejection message with no sanitizing step of
    // its own, so each key must already be display-safe here.
    let manifest = Manifest::load(paths)?;
    let installed_names: Vec<String> = manifest
        .items
        .values()
        .filter(|it| it.source == source_name)
        .map(|it| it.key().display())
        .collect();
    if !installed_names.is_empty() {
        return Err(MindError::NamespaceLocked {
            src_name: source_name.to_string(),
            items: installed_names,
        });
    }
    source.alias = new_alias;
    registry.save(paths)
}
