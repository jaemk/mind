//! Untracked-file and workflow findings.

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

/// Check 15: a `{{ns:name}}` whose only matching sibling is a tool (advisory,
/// CLI-192): a tool's bare name resolves to nothing runnable, so this is almost
/// always a mistyped `{{tools:}}`.
pub(super) fn ns_tool_reference_findings(scan: &Scan, f: &mut Findings) {
    for item in scan.items {
        let mut flagged: HashSet<String> = HashSet::new();
        for file in review_item_files(item) {
            let Ok(content) = crate::limits::read_text_capped(&file) else {
                continue;
            };
            for name in crate::namespace::referenced_names(&content) {
                let is_tool = scan
                    .own
                    .iter()
                    .any(|s| s.name == name && s.kind == ItemKind::Tool);
                let is_non_tool = scan
                    .own
                    .iter()
                    .any(|s| s.name == name && s.kind != ItemKind::Tool);
                if is_tool && !is_non_tool && flagged.insert(name.clone()) {
                    f.advisory(
                        "ns-tool-reference",
                        format!(
                            "{}: {{{{ns:{name}}}}} names the tool '{name}' by its bare name; a tool is store-only and its bare name resolves to nothing runnable -- use {{{{tools:{name}}}}} for its entrypoint or {{{{path:tool:{name}}}}} for its directory.",
                            item.key().as_str(),
                        ),
                    );
                }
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
        let Some(harness) = crate::workflow::check::harness_name_with_bare(
            &read.meta,
            &scan.prefix,
            &scan.siblings,
            &scan.bare_names,
        ) else {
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
