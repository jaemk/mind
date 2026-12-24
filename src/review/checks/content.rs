//! Findings from item descriptions, links, hooks, and content.

use super::*;

/// Check 4: missing descriptions (advisory, CLI-132).
///
/// spec: WF-54 RES-5 -- a workflow (described by `meta`, WF-4, and reported by
/// Check 17 as `workflow-unloadable`) and a resource (no frontmatter) are
/// exempt: the message would point at a site the kind does not have.
pub(super) fn description_findings(items: &[CatalogItem], f: &mut Findings) {
    for item in items {
        if matches!(item.kind, ItemKind::Workflow | ItemKind::Resource) {
            continue;
        }
        if item.description.is_none() {
            f.advisory(
                "missing-description",
                format!(
                    "{}: no description in frontmatter or mind.toml",
                    item.key().as_str()
                ),
            );
        }
    }
}

/// Check 4a: a symlink in an item, which fails its install (hard).
///
/// spec: CLI-286
pub(super) fn symlink_findings(scan: &Scan, f: &mut Findings) {
    for item in scan.items {
        // A set that does not compile fails the scan (IGN-4).
        let ignore = item
            .ignore_set()
            .unwrap_or_else(|_| crate::ignore::IgnoreSet::builtin());
        for path in crate::install::symlinks_in(&item.path, &ignore).unwrap_or_default() {
            let shown = path.strip_prefix(scan.source_dir).unwrap_or(&path);
            f.hard(
                "item-symlink",
                format!(
                    "{}: '{}' is a symlink, which an item must not contain; put the file \
                     itself there, or exclude it with `ignore`",
                    item.key().as_str(),
                    // spec: CLI-224
                    strip_ansi(&shown.display().to_string())
                ),
            );
        }
    }
}

/// Check 8a: disclose every item with a custom `[[items]] link` target
/// (advisory). The scan already refused a link outside a kind directory, so
/// this is disclosure, not a safety check.
///
/// spec: DSC-97
pub(super) fn custom_link_findings(items: &[CatalogItem], f: &mut Findings) {
    for item in items {
        if let Some(link) = &item.link_rel {
            // spec: CLI-224 -- `is_safe_link_rel` checks path shape only, so
            // sanitize before composing.
            let link = strip_ansi(link);
            f.advisory(
                "custom-link",
                format!(
                    "{}: links to a custom target '{link}' instead of the default location",
                    item.key().as_str()
                ),
            );
        }
    }
}

/// Check 8: disclose each item lifecycle hook (advisory), read from the item's
/// RESOLVED hook list so every declaring site is covered (HOOK-134).
///
/// spec: HOOK-85 HOOK-134 CLI-238
pub(super) fn item_hook_findings(items: &[CatalogItem], f: &mut Findings) {
    for item in items {
        for hook in &item.hooks {
            let event = hook.event.as_str();
            let req_str = required_or_optional(hook.optional);
            // spec: CLI-224 HOOK-199 -- escaped rather than stripped.
            let cmd = crate::sanitize::show_command(&hook.run, "\\n");
            f.advisory(
                "item-hook",
                format!(
                    "{}: declares {req_str} {event} hook '{cmd}'",
                    item.key().as_str()
                ),
            );
        }
        // spec: HOOK-85 HOOK-70 -- a tool's build hook also runs at install,
        // and a failed build fails the install, so it reads as required.
        if let Some(build) = item.build.as_deref().filter(|b| !b.trim().is_empty()) {
            let cmd = crate::sanitize::show_command(build, "\\n");
            f.advisory(
                "item-hook",
                format!(
                    "{}: declares a required build hook '{cmd}'",
                    item.key().as_str()
                ),
            );
        }
    }
}

/// Check 8b: disclose a command's `allowed-tools` frontmatter and `!` bash
/// directives (advisory), the payload the harness runs with no mind hook
/// (CMD-3). Disclosure, not a gate.
///
/// The file is attacker-controlled, so it is read through the size cap
/// (DSC-91); an over-cap file is a hard finding.
///
/// spec: CLI-237, DSC-91
pub(super) fn command_content_findings(items: &[CatalogItem], f: &mut Findings) {
    for item in items {
        if item.kind != ItemKind::Command {
            continue;
        }
        let content = match crate::discovery::frontmatter::text_capped(&item.path) {
            Ok(c) => c,
            Err(err @ MindError::MetadataTooLarge { .. }) => {
                f.hard("metadata-too-large", format!("{err}"));
                continue;
            }
            Err(_) => continue,
        };
        let allowed_tools = crate::discovery::frontmatter::field(&content, "allowed-tools");
        let has_bash_directive = content.contains("!`");
        if allowed_tools.is_none() && !has_bash_directive {
            continue;
        }
        let mut parts: Vec<String> = Vec::new();
        if let Some(tools) = &allowed_tools {
            // spec: CLI-224 -- sanitize before composing.
            parts.push(format!("declares allowed-tools: {}", strip_ansi(tools)));
        }
        if has_bash_directive {
            parts.push("contains a `!` bash-execution directive".to_string());
        }
        f.advisory(
            "command-content",
            format!(
                "{}: {} -- this runs as the harness executes it; mind neither reads nor \
                 validates a command's frontmatter or body (spec/commands.md CMD-3)",
                item.key().as_str(),
                parts.join(" and "),
            ),
        );
    }
}

/// Check 8c: disclose every workflow (advisory). A workflow is JavaScript the
/// harness evaluates (WF-1, WF-5); mind reads only its `meta`, so the
/// disclosure is unconditional and the file is not opened here (WF-55).
///
/// spec: WF-53, WF-55, CLI-237
pub(super) fn workflow_content_findings(items: &[CatalogItem], f: &mut Findings) {
    for item in items {
        if item.kind != ItemKind::Workflow {
            continue;
        }
        f.advisory(
            "workflow-content",
            format!(
                "{}: this is JavaScript the harness evaluates to drive subagents -- mind \
                 neither reads nor validates a workflow's body (spec/workflows.md WF-53)",
                item.key().as_str()
            ),
        );
    }
}
