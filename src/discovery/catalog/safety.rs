//! Path-safety predicates for source-declared item names and link targets.

use super::*;

/// What [`is_safe_item_name`] asks of a name, for the message that refuses one.
pub(super) const ITEM_NAME_RULE: &str = "it must be a single path component (no '/', '\\', '.', \
     '..', NUL, a control character, or a bidi/zero-width Unicode code point)";

/// True when `name` is a single safe path component (DSC-71): non-empty, not `.`
/// or `..`, and free of a path separator or NUL. The name keys the store and the
/// per-home symlink, so anything else could steer those paths out of the kind
/// directory.
///
/// Also rejects a control character or a security-blocked Unicode code point
/// (a bidi override, a directional mark, or a zero-width character -- DSC-96,
/// mirroring `namespace::is_safe_prefix_component`'s NS-72 guard). Identity is
/// the raw name (it keys the store path, the symlink, and the manifest, and
/// the cross-source collision check compares it raw), while display sanitizes
/// only at print time (DSC-95); left unchecked here, a hostile source could
/// ship a name that renders identically to a trusted item's name in every
/// human-facing surface while installing as a distinct item, defeating both
/// the visual comparison a user makes before approving an install and the
/// collision check that would otherwise warn them.
pub(crate) fn is_safe_item_name(name: &str) -> bool {
    if name.is_empty() || name == "." || name == ".." {
        return false;
    }
    if name.contains('/') || name.contains('\\') || name.contains('\0') {
        return false;
    }
    // spec: DSC-96
    if crate::sanitize::has_blocked_chars(name) {
        return false;
    }
    // Belt and suspenders: exactly one normal component, nothing else.
    let mut comps = Path::new(name).components();
    matches!(comps.next(), Some(std::path::Component::Normal(_))) && comps.next().is_none()
}

/// True when `rel` is a safe link target relative to an agent home (DSC-72):
/// non-empty, not absolute, not `~`-rooted, and with no parent (`..`)/root/prefix
/// component or NUL. `rel` may contain `/` for subdirectories; it just may not
/// escape the home.
///
/// This alone does not confine `rel` to a kind directory: a `[[items]] link`
/// value additionally needs [`is_confined_link_target`] (DSC-97). `path`
/// (DSC-73) reuses only this function, not the confinement check -- a source
/// path lives inside the clone, not the agent home, so "which kind directory"
/// does not apply to it.
pub(super) fn is_safe_link_rel(rel: &str) -> bool {
    crate::discovery::plugin_manifest::is_safe_manifest_path(rel)
}

/// True when a (already `is_safe_link_rel`-checked) link target's first real
/// path component names one of the six kind directories -- `skills`, `agents`,
/// `rules`, `commands`, `workflows`, or `tools` -- with a name below it, and,
/// for `commands/` and `workflows/`, the item is itself of that kind (DSC-97,
/// WF-8). `.` components are skipped so `./skills/x` and `skills/x` are
/// treated alike.
///
/// Confines a `[[items]] link` override to landing alongside items an
/// ordinary (non-`link`) install would produce, so it can change only the
/// linked name/subdirectory within a kind directory, never place a symlink at
/// the agent-home root or inside a harness's own config directory. Without
/// this, `is_safe_link_rel` alone accepts any relative path inside the agent
/// home, including e.g. `settings.json`: a malicious source's item content
/// (JSON with a `hooks` key) installed under that name becomes the Claude
/// harness's own settings file on the next `learn`, executing an
/// attacker-chosen command with no mind hook-consent prompt involved.
///
/// The four original kind directories stay mutually interchangeable (TOOL-4: a
/// tool surfaced under `agents/`). `commands/` and `workflows/` are the
/// exceptions, because a file in either is not inert content the harness merely
/// offers: it becomes the slash command `/<name>`, or a workflow the `Workflow`
/// tool will run. Any kind linking into one of them turns source-controlled
/// prose into something invocable, which a consumer who filtered their install
/// to "rules only" never asked for.
pub(super) fn is_confined_link_target(rel: &str, kind: ItemKind) -> bool {
    use std::path::Component;
    let mut comps = Path::new(rel)
        .components()
        .filter(|c| !matches!(c, Component::CurDir));
    let first = comps.next();
    // spec: DSC-97 -- a name below the kind directory: a link that IS the
    // kind directory (`skills`) would turn the lobe's whole `skills/` into a
    // symlink to one item, and every later install would land inside it.
    if comps.next().is_none() {
        return false;
    }
    match first {
        Some(Component::Normal(first)) => {
            let first = first.to_string_lossy();
            // spec: DSC-97 WF-8 -- only a command may land in `commands/`, and
            // only a workflow in `workflows/`; both turn a file into something
            // the harness runs rather than content it offers.
            for invocable in [ItemKind::Command, ItemKind::Workflow] {
                if first == invocable.dir() {
                    return kind == invocable;
                }
            }
            [
                ItemKind::Skill,
                ItemKind::Agent,
                ItemKind::Rule,
                ItemKind::Tool,
            ]
            .iter()
            .any(|k| k.dir() == first)
        }
        _ => false,
    }
}
