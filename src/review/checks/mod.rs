//! The individual `review` checks. [`run_checks`] runs them in a fixed order;
//! each one reads the parsed `mind.toml` or the scanned catalog and appends to
//! [`Findings`].
//!
//! spec: CLI-131, CLI-132, CLI-133, CLI-135, CLI-136, CLI-137, CLI-138,
//! CLI-237, CLI-238

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::{Finding, ReviewResult, build_source};
use crate::discovery::catalog::{CatalogItem, item_files, scan_source_reporting};
use crate::discovery::mindfile::MindToml;
use crate::error::{MindError, Result};
use crate::kind::ItemKind;
use crate::namespace::{NsContext, PathCtx, PathSibling};
use crate::paths::Paths;
use crate::sanitize::strip_ansi;

mod content;
mod fix;
mod manifest;
mod namespace;
mod untracked;

use content::*;
pub(crate) use fix::*;
use manifest::*;
use namespace::*;
use untracked::*;

/// The hard and advisory findings collected by one run.
#[derive(Default)]
pub(super) struct Findings {
    pub(super) hard: Vec<Finding>,
    pub(super) advisory: Vec<Finding>,
}

impl Findings {
    fn hard(&mut self, kind: &'static str, message: impl Into<String>) {
        self.hard.push(Finding::hard(kind, message));
    }

    fn advisory(&mut self, kind: &'static str, message: impl Into<String>) {
        self.advisory.push(Finding::advisory(kind, message));
    }

    fn into_result(self, fixed: Vec<String>) -> ReviewResult {
        ReviewResult {
            hard: self.hard,
            advisory: self.advisory,
            fixed,
        }
    }
}

/// What the catalog checks read: the scanned items and the namespace state
/// they are validated against.
pub(super) struct Scan<'a> {
    pub(super) source_dir: &'a Path,
    pub(super) mindfile: Option<&'a MindToml>,
    pub(super) items: &'a [CatalogItem],
    /// The items of the reviewed source, for sibling lookups.
    pub(super) own: Vec<&'a CatalogItem>,
    /// Bare sibling names, for `{{ns:}}` resolution.
    pub(super) siblings: HashSet<String>,
    /// spec: NS-42 -- the names a `{{ns:}}` expands bare even under a prefix.
    pub(super) bare_names: HashSet<String>,
    pub(super) prefix: Option<String>,
    /// Every item as a path-token referent.
    pub(super) path_siblings: Vec<PathSibling>,
    /// `true` only for a local working-tree target (the git-tracking checks
    /// and `--fix` apply there alone).
    pub(super) is_local: bool,
}

impl<'a> Scan<'a> {
    pub(super) fn new(
        source_dir: &'a Path,
        mindfile: Option<&'a MindToml>,
        items: &'a [CatalogItem],
        source_name: &str,
        prefix: Option<String>,
        is_local: bool,
    ) -> Self {
        Scan {
            source_dir,
            mindfile,
            items,
            own: items.iter().filter(|it| it.source == source_name).collect(),
            siblings: siblings_of_source(items, source_name),
            bare_names: bare_names_of_source(items, source_name),
            prefix,
            path_siblings: items.iter().map(CatalogItem::as_path_sibling).collect(),
            is_local,
        }
    }

    /// The path-token context for `item`. The store root is a placeholder:
    /// review only asks whether a token resolves, never where it installs.
    fn path_ctx<'b>(&'b self, item: &'b CatalogItem) -> PathCtx<'b> {
        PathCtx {
            store_root: Path::new("/"),
            home: None,
            prefix: &self.prefix,
            self_kind: item.kind,
            self_name: &item.name,
            siblings: &self.path_siblings,
        }
    }
}

/// Run all checks against the source directory. Returns collected findings.
///
/// spec: CLI-131, CLI-132, CLI-133, CLI-135, CLI-136, CLI-137, CLI-138,
/// CLI-237, CLI-238
pub(super) fn run_checks(
    _paths: &Paths,
    source_dir: &Path,
    alias: Option<String>,
    fix: bool,
    is_local: bool,
) -> Result<ReviewResult> {
    let mut f = Findings::default();

    // Check 1: a malformed or schema-violating mind.toml is a hard error
    // (CLI-132) and ends the run.
    let mindfile = match MindToml::load(source_dir) {
        Ok(mf) => mf,
        Err(e) => {
            f.hard(mindfile_error_kind(&e), format!("mind.toml error: {e}"));
            return Ok(f.into_result(Vec::new()));
        }
    };

    if let Some(mf) = &mindfile {
        let toml_path = source_dir.join("mind.toml");
        pin_findings(mf, &toml_path, &mut f);
        // Hoisted ahead of every early-returning scan check, so the hook
        // disclosure fires on every path where mind.toml parsed (HOOK-40).
        if !source_hook_findings(mf, &toml_path, &mut f) {
            return Ok(f.into_result(Vec::new()));
        }
    }

    // Check 3: version gate and catalog scan. `scan_source_reporting` takes
    // the reviewed dir directly, bypassing `clone_dir()` resolution.
    let source = build_source(source_dir, &mindfile, alias);
    if let Some(required) = crate::discovery::mindfile::unmet_min_version(mindfile.as_ref()) {
        // The scan only warns on the version (DSC-40); the hard finding is
        // raised here and the scan's own warning is suppressed.
        crate::discovery::catalog::first_version_warning(&source.name);
        f.hard(
            "incompatible-version",
            format!(
                "source '{}' requires mind >= {required}; this is mind {}",
                source.name,
                env!("CARGO_PKG_VERSION")
            ),
        );
        return Ok(f.into_result(Vec::new()));
    }
    let mut items: Vec<CatalogItem> = Vec::new();
    let (scanned, dropped) = crate::discovery::catalog::collecting_dropped(|| {
        scan_source_reporting(source_dir, &source, &mut items)
    });
    // spec: CLI-295
    let any_dropped = !dropped.is_empty();
    for message in dropped {
        f.hard("item-not-offered", message);
    }
    let unreferenced = match scanned {
        Ok(unreferenced) => unreferenced,
        Err(e) => {
            let (kind, msg) = scan_error_finding(&e);
            f.hard(kind, msg);
            return Ok(f.into_result(Vec::new()));
        }
    };

    let prefix = source
        .alias
        .clone()
        .or_else(|| mindfile.as_ref().and_then(|m| m.source.prefix.clone()));
    let scan = Scan::new(
        source_dir,
        mindfile.as_ref(),
        &items,
        &source.name,
        prefix,
        is_local,
    );

    unreferenced_resource_findings(&unreferenced, source_dir, &mut f);
    if let Some(table) = scan.mindfile.and_then(|mf| mf.profiles.as_ref()) {
        profile_findings(table, &items, &source.name, &mut f);
    }
    if let Some(discover) = scan.mindfile.and_then(|mf| mf.discover.as_ref()) {
        empty_glob_findings(source_dir, discover, &mut f);
    }
    if !any_dropped {
        no_items_finding(&scan, &mut f);
    }
    description_findings(&items, &mut f);
    symlink_findings(&scan, &mut f);
    custom_link_findings(&items, &mut f);
    item_hook_findings(&items, &mut f);
    command_content_findings(&items, &mut f);
    workflow_content_findings(&items, &mut f);
    ns_token_findings(&scan, &mut f);
    requires_findings(&scan, &mut f);
    unguarded_reference_findings(&scan, &mut f);
    forged_namespace_findings(&items, &mut f);
    for item in &items {
        item_file_findings(&scan, item, &mut f);
    }
    // Check 12: helper scripts duplicated across items (advisory, CLI-144).
    f.advisory.extend(duplicate_tooling_findings(&items));
    if scan.is_local {
        untracked_tool_findings(&scan, &mut f);
        untracked_reference_findings(&scan, &mut f);
    }
    ns_tool_reference_findings(&scan, &mut f);
    if scan.is_local {
        untracked_mindfile_findings(&scan, &mut f);
    }
    workflow_findings(&scan, &mut f);

    let fixed = if fix {
        apply_fix(&scan, &mut f)?
    } else {
        Vec::new()
    };
    Ok(f.into_result(fixed))
}

#[cfg(test)]
mod tests;
