//! Untracked-file, missing-file, and workflow findings.

use super::*;

/// Check 13: a tool whose entrypoint (or `TOOL.md`) is present but untracked by
/// git, so `{{tools:name}}` resolves locally and breaks on a clone (advisory,
/// CLI-190). Local working-tree targets only.
pub(super) fn untracked_tool_findings(scan: &Scan, f: &mut Findings) {
    for item in scan.items {
        if item.kind != ItemKind::Tool {
            continue;
        }
        // A tool nothing runs need not resolve a bin (TOOL-5).
        let Some(bin) = item.resolved_bin() else {
            continue;
        };
        // A build hook produces the entrypoint in staging (HOOK-70).
        if item.build.is_some() {
            continue;
        }
        // spec: IGN-11 -- an ignored file is not part of the install.
        let ignore = item
            .ignore_set()
            .unwrap_or_else(|_| crate::ignore::IgnoreSet::builtin());
        let mut untracked: Vec<String> = Vec::new();
        for rel in [bin.as_str(), "TOOL.md"] {
            if ignore.is_under_ignored(Path::new(rel)) {
                continue;
            }
            let file = item.path.join(rel);
            if file.is_file() && !crate::git::is_tracked(scan.source_dir, &file) {
                // spec: CLI-224 -- `bin` is free-text frontmatter.
                untracked.push(strip_ansi(rel));
            }
        }
        if !untracked.is_empty() {
            f.advisory(
                "unshipped-tooling",
                format!(
                    "{}: git does not track {}; the file resolves this tool's entrypoint in your working tree but is absent from a clone, so {{{{tools:{}}}}} references break on a remote meld. Commit it (or produce it with a build hook).",
                    item.key().as_str(),
                    untracked.join(", "),
                    item.name
                ),
            );
        }
    }
}

/// Check 14 (git): a bundled file addressed by `{{self}}/...` or
/// `{{path:...}}/...` that git does not track (advisory, CLI-191). Local
/// working-tree targets only.
pub(super) fn untracked_reference_findings(scan: &Scan, f: &mut Findings) {
    let mut seen: HashSet<(String, PathBuf)> = HashSet::new();
    for item in scan.items {
        for file in review_item_files(item) {
            let Ok(content) = crate::limits::read_text_capped(&file) else {
                continue;
            };
            for (token, target, owner) in referenced_source_files(&content, item, &scan.own) {
                if !target.is_file() || crate::git::is_tracked(scan.source_dir, &target) {
                    continue;
                }
                // spec: IGN-11 -- the owning item's ignore set decides.
                let ignore = owner
                    .ignore_set()
                    .unwrap_or_else(|_| crate::ignore::IgnoreSet::builtin());
                let rel = target.strip_prefix(&owner.path).unwrap_or(&target);
                if ignore.is_under_ignored(rel) {
                    continue;
                }
                if !seen.insert((item.key().as_str().to_string(), target.clone())) {
                    continue;
                }
                let shown = target
                    .strip_prefix(scan.source_dir)
                    .unwrap_or(&target)
                    .to_string_lossy()
                    .into_owned();
                // spec: CLI-224 -- both are source-derived.
                let shown = strip_ansi(&shown);
                let token = strip_ansi(&token);
                f.advisory(
                    "unshipped-tooling",
                    format!(
                        "{}: git does not track {shown}, referenced as {token}; it resolves in your working tree but is absent from a clone, so the reference breaks on a remote meld. Commit it.",
                        item.key().as_str(),
                    ),
                );
            }
        }
    }
}

/// Whether the item at `root` has something at `rel`. A symlink on the way is
/// not followed (CLI-266) and counts as there: it is a finding of its own
/// (CLI-286). So does what cannot be looked at.
fn holds(root: &Path, rel: &Path) -> bool {
    use std::io::ErrorKind;
    use std::path::Component;
    let mut at = root.to_path_buf();
    for part in rel.components() {
        match part {
            Component::CurDir => continue,
            Component::Normal(name) => at.push(name),
            _ => return false,
        }
        match std::fs::symlink_metadata(&at) {
            Ok(meta) if meta.is_symlink() => return true,
            Ok(_) => {}
            Err(e) => return !matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory),
        }
    }
    true
}

/// Check 14 (existence): a file an item names that the item owning it does not
/// have: the path after a token that expands, or a tool's declared `bin`
/// (advisory). The install succeeds, and the path names nothing.
///
/// A file an install step can make is not reported: the owner has a `build` or
/// install hook, or the source has an install hook, which runs in the clone
/// before the items are copied.
// spec: CLI-304
pub(super) fn missing_file_findings(scan: &Scan, f: &mut Findings) {
    let source_installs = scan.mindfile.is_some_and(|mf| {
        mf.resolved_hooks(&scan.source_dir.join("mind.toml"))
            .is_ok_and(|hooks| {
                hooks
                    .iter()
                    .any(|h| h.event == crate::discovery::mindfile::HookEvent::Install)
            })
    });
    if source_installs {
        return;
    }
    let made_at_install =
        |owner: &CatalogItem| owner.build.is_some() || !owner.install_hooks().is_empty();
    for item in scan.items {
        let key = item.key();
        let key = key.as_str();
        if let Some(bin) = &item.bin
            && !made_at_install(item)
            && !holds(&item.path, Path::new(bin))
        {
            // spec: CLI-224 -- `bin` is free-text frontmatter.
            let bin = strip_ansi(bin);
            f.advisory(
                "missing-file",
                format!(
                    "{key}: its `bin` '{bin}' is not a file of the tool, so {{{{tools:{}}}}} names nothing. Correct `bin`, add the file, or make it with a `build` hook.",
                    item.name
                ),
            );
        }
        let mut seen: HashSet<PathBuf> = HashSet::new();
        for file in review_item_files(item) {
            if !crate::namespace::item_expands_tokens(item, &item.path, &file) {
                continue;
            }
            let Ok(content) = crate::limits::read_text_capped(&file) else {
                continue;
            };
            for (token, target, owner) in referenced_source_files(&content, item, &scan.own) {
                let rel = target.strip_prefix(&owner.path).unwrap_or(&target);
                if holds(&owner.path, rel) || made_at_install(owner) {
                    continue;
                }
                // spec: IGN-11 -- the owning item's ignore set decides.
                let ignore = owner
                    .ignore_set()
                    .unwrap_or_else(|_| crate::ignore::IgnoreSet::builtin());
                if ignore.is_under_ignored(rel) || !seen.insert(target.clone()) {
                    continue;
                }
                // spec: CLI-224 -- all are source-derived.
                let token = strip_ansi(&token);
                let rel = strip_ansi(&rel.to_string_lossy());
                let owner = owner.key();
                f.advisory(
                    "missing-file",
                    format!(
                        "{key}: {token} names nothing: {} has no '{rel}'. Correct the path or add the file.",
                        owner.as_str()
                    ),
                );
            }
        }
    }
}

/// An item whose files, or some of them, are in a git submodule, which a clone
/// does not have (advisory). Local working-tree targets only.
// spec: CLI-316
pub(super) fn submodule_findings(scan: &Scan, f: &mut Findings) {
    let links = crate::git::gitlinks(scan.source_dir);
    if links.is_empty() {
        return;
    }
    for item in scan.items {
        let ignore = item
            .ignore_set()
            .unwrap_or_else(|_| crate::ignore::IgnoreSet::builtin());
        for link in &links {
            let lost = if item.path.starts_with(link) {
                "is not offered from a clone"
            } else if let Ok(rel) = link.strip_prefix(&item.path)
                // spec: IGN-11 -- an ignored file is not part of the install.
                && !ignore.is_ignored(rel, true)
                && !ignore.is_under_ignored(rel)
            {
                "installs from a clone without the files in it"
            } else {
                continue;
            };
            let shown = link.strip_prefix(scan.source_dir).unwrap_or(link);
            f.advisory(
                "submodule",
                format!(
                    "{}: '{}' is a git submodule or a nested repository, which mind does not fetch, so the item {lost}. Commit the files to this repository, or have consumers meld the other one.",
                    item.key().as_str(),
                    // spec: CLI-224 -- the path is source-derived.
                    strip_ansi(&shown.to_string_lossy()),
                ),
            );
        }
    }
}

/// Check 15: a `{{ns:name}}` whose only matching siblings are store-only: a tool
/// or a resource (advisory, CLI-192). The harness finds neither by name, so this
/// is almost always a mistyped `{{tools:}}` or `{{resources:}}`.
pub(super) fn ns_tool_reference_findings(scan: &Scan, f: &mut Findings) {
    for item in scan.items {
        let mut flagged: HashSet<String> = HashSet::new();
        for file in review_item_files(item) {
            let Ok(content) = crate::limits::read_text_capped(&file) else {
                continue;
            };
            for name in crate::namespace::referenced_names(&content) {
                let scope = scan.scope(item);
                let Ok(named) = scope.named(&name, None) else {
                    continue;
                };
                if named.iter().any(|s| ItemKind::LINKABLE.contains(&s.kind))
                    || !flagged.insert(name.clone())
                {
                    continue;
                }
                let key = item.key();
                let key = key.as_str();
                let message = if named.iter().any(|s| s.kind == ItemKind::Tool) {
                    format!(
                        "{key}: {{{{ns:{name}}}}} names the tool '{name}' by its bare name; a tool is store-only and its bare name resolves to nothing runnable -- use {{{{tools:{name}}}}} for its entrypoint or {{{{path:tool:{name}}}}} for its directory."
                    )
                } else {
                    format!(
                        "{key}: {{{{ns:{name}}}}} names the resource '{name}' by its bare name; a resource is store-only and its bare name resolves to nothing -- use {{{{resources:{name}}}}} for its path."
                    )
                };
                f.advisory("ns-tool-reference", message);
            }
        }
    }
}

/// Check 16: an authoritative `mind.toml` git does not track (advisory,
/// CLI-193): a clone discovers a different item set. Local working-tree
/// targets only.
pub(super) fn untracked_mindfile_findings(scan: &Scan, f: &mut Findings) {
    if !scan.mindfile.is_some_and(MindToml::is_authoritative) {
        return;
    }
    let toml = scan.source_dir.join("mind.toml");
    if toml.is_file() && !crate::git::is_tracked(scan.source_dir, &toml) {
        f.advisory(
            "unshipped-tooling",
            "mind.toml: git does not track it, but it declares this source's inventory; it applies to your working tree yet is absent from a clone, so a remote meld discovers a different item set. Commit it.",
        );
    }
}

/// Check 17: a workflow the harness would not load, or would load under a name
/// mind does not report (advisory, WF-24/WF-29/WF-30). A report only (WF-31,
/// WF-32). The WF-29 comparison set is the reviewed source's own workflows.
pub(super) fn workflow_findings(scan: &Scan, f: &mut Findings) {
    let mut claims: Vec<(String, String)> = Vec::new();
    for item in scan.items {
        if item.kind != ItemKind::Workflow {
            continue;
        }
        let key = item.key();
        let key = key.as_str();
        let read = crate::workflow::check::read(&item.path);
        // spec: WF-56 -- mind's own cap is reported as itself, never as "the
        // harness will not load this".
        if let Some(notice) = crate::workflow::check::cap_notice(&read) {
            f.advisory(
                "workflow-unread",
                format!(
                    "{key}: {notice} mind's token and reference checks were skipped for this file."
                ),
            );
        }
        for reason in crate::workflow::check::skip_reasons(&read) {
            f.advisory(
                "workflow-unloadable",
                format!("{key}: the harness will not load this workflow: {reason}"),
            );
        }
        // spec: NS-42 -- predict `meta.name` exactly as installed, including
        // the bare-name rule for agent referents.
        let Some(harness) = crate::workflow::check::harness_name_in(&read.meta, scan.scope(item))
        else {
            continue;
        };
        // spec: WF-24 -- the remedy names the BARE name.
        if let Some(msg) =
            crate::workflow::check::divergence(&item.effective_name(), &item.name, Some(&harness))
        {
            f.advisory("workflow-name", format!("{key}: {msg}"));
        }
        claims.push((harness, key.to_string()));
    }
    // spec: WF-29 WF-59 -- one finding per contested harness name.
    for (subject, msg) in crate::workflow::check::collisions(&claims) {
        f.advisory("workflow-name-collision", format!("{subject}: {msg}"));
    }
}
