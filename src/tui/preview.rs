//! Preview (shallow-clone) and suggested-registry support for the TUI.
//!
//! TUI-30: entering a repo spec shallow-clones it to a temp area and shows its
//! catalog under Available without registering it. Confirming promotes it to a
//! real meld; declining discards the temp clone.
//!
//! TUI-31: the suggested-registry union is built from `[discover].sources`
//! declared by all melded sources, de-duplicated by URL and excluding already-
//! melded sources.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::discovery::catalog::{self, CatalogItem};
use crate::discovery::mindfile::MindToml;
use crate::error::Result;
use crate::git;
use crate::paths::Paths;
use crate::sanitize::strip_ansi;
use crate::source::{Registry, parse_spec};

/// Process-wide counter ensuring each `preview` call gets a unique temp dir,
/// even when multiple previews for repos with the same bare name run in the
/// same process (M4 fix: prevents path collisions between concurrent previews).
static PREVIEW_NONCE: AtomicU64 = AtomicU64::new(0);

/// A preview of a not-yet-melded source: a temp clone with its catalog.
/// Constructed by `preview()` and dropped (which cleans up the temp clone)
/// when the user declines or cancels (TUI-30).
#[derive(Debug, Clone)]
#[allow(dead_code)] // fields read by TUI display layer; function called from TUI flow
pub struct SourcePreview {
    /// The temp directory where the clone lives.
    pub temp_dir: PathBuf,
    /// The spec used to clone (for promoting to a real meld).
    pub spec: String,
    /// Catalog items found in the preview clone.
    pub items: Vec<CatalogItem>,
    /// Source name as parsed from the spec.
    pub name: String,
    /// URL of the source.
    pub url: String,
}

impl Drop for SourcePreview {
    fn drop(&mut self) {
        // Discard the temp clone on decline (TUI-30).
        let _ = std::fs::remove_dir_all(&self.temp_dir);
    }
}

/// Build the temp-dir name for a preview, incorporating a per-call nonce so
/// two previews of repos with the same bare name never collide.
// spec: TUI-30
fn preview_temp_name(repo: &str, pid: u32, nonce: u64) -> String {
    format!("preview-{repo}-{pid}-{nonce}")
}

/// Shallow-clone a repo spec to a temp area and return its preview catalog.
/// Does not register the source. On error, any partial clone is cleaned up.
// spec: TUI-30
#[allow(dead_code)] // called from TUI interactive meld flow (TUI-30)
pub fn preview(paths: &Paths, spec: &str) -> Result<SourcePreview> {
    let source = parse_spec(spec)?;
    let nonce = PREVIEW_NONCE.fetch_add(1, Ordering::SeqCst);
    // spec: HOME-14
    let temp_dir =
        paths
            .scratch_dir()?
            .join(preview_temp_name(&source.repo, std::process::id(), nonce));
    if temp_dir.exists() {
        std::fs::remove_dir_all(&temp_dir)
            .map_err(|e| crate::error::MindError::io(&temp_dir, e))?;
    }
    crate::paths::mkdir_p(&temp_dir)?;

    // Clone at the default branch for the preview.
    // spec: DSC-120 -- a throwaway clone stays shallow regardless of history.
    if let Err(e) =
        git::clone_shallow_at(&source.url, &temp_dir, &crate::source::Pin::DefaultBranch)
    {
        let _ = std::fs::remove_dir_all(&temp_dir);
        return Err(e);
    }

    // Scan the clone for items.
    let mut items = Vec::new();
    let result = catalog::scan_source_at(&temp_dir, &source, &mut items);
    if let Err(e) = result {
        let _ = std::fs::remove_dir_all(&temp_dir);
        return Err(e);
    }

    let name = source.name.clone();
    let url = source.url.clone();
    Ok(SourcePreview {
        temp_dir,
        spec: spec.to_string(),
        items,
        name,
        url,
    })
}

/// A registry suggestion: a not-yet-melded source declared by a melded super-source.
// `PartialEq` so `Snapshot` can be compared by value across poll ticks (TUI-15).
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)] // fields read by TUI display layer
pub struct RegistrySuggestion {
    /// The repo spec for this source.
    pub spec: String,
    /// Source name (as it would be parsed).
    pub name: String,
    /// URL.
    pub url: String,
    /// Optional alias from the super-source's `[discover].sources as:` field.
    pub alias: Option<String>,
}

/// Build the union of `[discover].sources` from all melded sources, excluding
/// any that are already melded, de-duplicated by URL.
// spec: TUI-31
// spec: TUI-60 - suggestion fields are source-controlled (a melded source's
// own `[discover].sources` entries) and are sanitized through strip_ansi
// before entering the snapshot model, matching the installed/available path.
#[allow(dead_code)] // called from TUI registry display (TUI-31)
pub fn suggested_registry(paths: &Paths) -> Result<Vec<RegistrySuggestion>> {
    let registry = Registry::load(paths)?;
    let melded_urls: std::collections::HashSet<String> =
        registry.sources.iter().map(|s| s.url.clone()).collect();

    let mut seen_urls = melded_urls.clone();
    let mut suggestions = Vec::new();

    for source in &registry.sources {
        let clone_dir = source.clone_dir(paths);
        let Ok(Some(mt)) = MindToml::load(&clone_dir) else {
            continue;
        };
        let Some(discover) = &mt.discover else {
            continue;
        };
        for entry in &discover.sources {
            // Parse the spec to get the URL for dedup.
            let Ok(parsed) = parse_spec(&entry.source) else {
                continue;
            };
            if seen_urls.contains(&parsed.url) {
                continue;
            }
            seen_urls.insert(parsed.url.clone());
            suggestions.push(RegistrySuggestion {
                spec: strip_ansi(&entry.source),
                name: strip_ansi(&parsed.name),
                url: strip_ansi(&parsed.url),
                alias: entry.alias.as_deref().map(strip_ansi),
            });
        }
    }

    Ok(suggestions)
}

#[cfg(test)]
mod tests;
