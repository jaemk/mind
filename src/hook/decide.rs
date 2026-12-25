//! Deciding whether a hook runs.

use super::*;

/// The action chosen for a hook: the decision ladder shared by every source-hook
/// site. `Abort` is reached only by a required hook the user declines, `Forbid`
/// only under a managed policy (POL-78).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookAct {
    Run,
    Skip,
    Abort,
    Forbid,
}

/// Resolve whether to run a hook from its disclosure and consent: a hook the
/// managed policy forbids never runs (POL-78), one it or `--accept-hooks`
/// accepts runs unattended (POL-77, HOOK-23), a non-TTY skips (HOOK-22), an
/// optional hook prompts two-way (run/skip, HOOK-52), and a required hook
/// prompts three-way (run/skip/abort, HOOK-20). An optional hook never aborts.
///
/// `key` is the hook's identity within the run: when a unified plan listed it,
/// the plan's answer decides it without a prompt (HOOK-181), unless that
/// answer was to review each hook. An unlisted hook is prompted (HOOK-185).
pub fn decide(
    key: &crate::hook::consent::HookKey,
    disclosure: &str,
    optional: bool,
    consent: Consent,
) -> Result<HookAct> {
    match consent {
        Consent::Forbidden => return Ok(HookAct::Forbid),
        Consent::Flag | Consent::Policy => return Ok(HookAct::Run),
        Consent::Ask => {}
    }
    if !is_tty() {
        return Ok(HookAct::Skip);
    }
    // spec: HOOK-181 HOOK-185
    match crate::hook::consent::answer_for(key) {
        Some(crate::hook::consent::Answer::RunAll) => return Ok(HookAct::Run),
        Some(crate::hook::consent::Answer::SkipAll) => return Ok(HookAct::Skip),
        Some(crate::hook::consent::Answer::Review) | None => {}
    }
    if optional {
        return Ok(match prompt_choice_optional(disclosure)? {
            OptionalChoice::Run => HookAct::Run,
            OptionalChoice::Skip => HookAct::Skip,
        });
    }
    Ok(match prompt_choice(disclosure)? {
        HookChoice::RunAndContinue => HookAct::Run,
        HookChoice::SkipAndContinue => HookAct::Skip,
        HookChoice::Abort => HookAct::Abort,
    })
}

/// The fields of one hook's consent block, read by [`hook_disclosure_text`].
/// Every field except `event` is source-derived and sanitized when rendered.
#[derive(Clone, Copy)]
pub struct HookDisclosure<'a> {
    pub label: &'a str,
    /// `mind`'s own word ("install"/"update"/"uninstall"), never source text.
    pub event: &'static str,
    pub optional: bool,
    pub identity: &'a str,
    pub pin_desc: &'a str,
    pub commit: &'a str,
    pub clone_path: &'a str,
    pub command: &'a str,
    pub declared_override: Option<&'a str>,
    pub browse_url: Option<&'a str>,
}

/// Like `disclosure_text` but prefixed with the hook's label, its lifecycle
/// event, and whether it is required or optional, for the multi-hook
/// disclosures (HOOK-52). Prepends a `====== hook: {label} ======` header so the
/// block is visually distinct.
///
/// spec: HOOK-20 HOOK-120 -- the `Event:` line is what tells the user WHICH
/// step they are approving. Without it an update hook's disclosure is
/// indistinguishable from an install hook's (and an uninstall hook's from
/// either), on the one surface where the answer decides whether arbitrary
/// source code runs.
///
/// `event` is `&'static str`, mirroring `run_hook`'s `event` parameter: it is
/// mind's own word ("install"/"update"/"uninstall"), fixed by the call site
/// and never by the source, never `label` (the next parameter, which IS
/// source-controlled and IS sanitized below). The `'static` bound makes that
/// distinction a type-level fact instead of only a comment, so transposing
/// the two arguments at a call site fails to compile rather than silently
/// putting an unsanitized source string into the consent block.
pub fn hook_disclosure_text(d: &HookDisclosure<'_>) -> String {
    let HookDisclosure {
        label,
        event,
        optional,
        identity,
        pin_desc,
        commit,
        clone_path,
        command,
        declared_override,
        browse_url,
    } = *d;
    // Sanitize label for the header and "Hook:" lines; disclosure_body
    // sanitizes identity and the remaining body fields independently (HOOK-91).
    let label_clean = crate::sanitize::strip_ansi(label);
    let kind = if optional { "optional" } else { "required" };
    let mut out = String::new();
    out.push_str("====== hook: ");
    out.push_str(&label_clean);
    out.push_str(" ======\n");
    out.push_str("  Hook:      ");
    out.push_str(&label_clean);
    out.push_str(" (");
    out.push_str(kind);
    out.push_str(")\n");
    // The event is `mind`'s own word (install/update/uninstall/build), not
    // source-derived, so it needs no sanitizing.
    out.push_str("  Event:     ");
    out.push_str(event);
    out.push('\n');
    // Append the base disclosure fields (without its own header since we
    // already prepended one above; call the inner builder directly).
    out.push_str(&disclosure_body(
        identity,
        pin_desc,
        commit,
        clone_path,
        command,
        declared_override,
        browse_url,
    ));
    out
}

/// The fields-only portion of a disclosure block (no header line). Used by
/// both `disclosure_text` (which prepends its own header) and
/// `hook_disclosure_text` (which prepends a different header then calls this).
///
/// All source-derived fields are sanitized (ANSI/control/bidi stripped) before
/// being included in the returned string (HOOK-91). When `browse_url` is
/// `Some`, a `Browse:` line is emitted after `Clone:` (HOOK-24).
pub(super) fn disclosure_body(
    identity: &str,
    pin_desc: &str,
    commit: &str,
    clone_path: &str,
    command: &str,
    declared_override: Option<&str>,
    browse_url: Option<&str>,
) -> String {
    // Sanitize all source-derived fields: ANSI escapes, C0/DEL/C1 control
    // characters, and bidi-override code points are stripped so a malicious
    // source cannot use cursor/line-clear sequences or bidi reordering to make
    // a dangerous command appear innocuous on the exact surface where the user
    // consents to run it (HOOK-91, S8).
    let identity = crate::sanitize::strip_ansi(identity);
    let pin_desc = crate::sanitize::strip_ansi(pin_desc);
    let commit = crate::sanitize::strip_ansi(commit);
    let clone_path = crate::sanitize::strip_ansi(clone_path);
    // spec: HOOK-199 -- the commands are shown escaped, never stripped: a
    // stripped escape sequence would hide bytes `sh -c` still runs. A
    // continuation line is indented to the value column.
    let show = |c: &str| crate::sanitize::show_command(c, "\n             ");
    let command = show(command);
    let declared_override_owned: Option<String> = declared_override.map(show);
    let declared_override = declared_override_owned.as_deref();
    // spec: HOOK-24, HOOK-91 - browse URL is source-derived and must be sanitized.
    let browse_url_owned: Option<String> = browse_url.map(crate::sanitize::strip_ansi);
    let browse_url = browse_url_owned.as_deref();

    let mut out = String::new();

    out.push_str("  Source:    ");
    out.push_str(&identity);
    out.push('\n');

    out.push_str("  Pin:       ");
    out.push_str(&pin_desc);
    out.push('\n');

    out.push_str("  Commit:    ");
    out.push_str(&commit);
    out.push('\n');

    out.push_str("  Clone:     ");
    out.push_str(&clone_path);
    out.push('\n');

    // spec: HOOK-24 - emit Browse: line only when a URL is available.
    if let Some(url) = browse_url {
        out.push_str("  Browse:    ");
        out.push_str(url);
        out.push('\n');
    }

    if let Some(declared) = declared_override {
        out.push_str("  Declared:  ");
        out.push_str(declared);
        out.push('\n');
        out.push_str("  Override:  ");
        out.push_str(&command);
        out.push('\n');
        out.push_str("  NOTE: the user-supplied command replaces the source's declared command.\n");
    } else {
        out.push_str("  Command:   ");
        out.push_str(&command);
        out.push('\n');
    }

    out.push('\n');
    out.push_str("  WARNING: this executes arbitrary code from the source with your privileges.\n");

    out
}

/// Apply a user-supplied hook override for one event (HOOK-56, HOOK-59).
///
/// Replaces every hook of `event` in `resolved` with one required hook of that
/// event running `supplied`, leaving the other event's hooks in their order.
/// `supplied` is the user command (None or empty/whitespace => no override).
/// Returns the resulting hook list plus, when the override replaced declared
/// hook(s) of that event, the list of declared commands it replaced (for the
/// loud override note). `meld --install-hook` uses `Install`; `unmeld
/// --uninstall-hook` uses `Uninstall`.
pub fn apply_hook_override(
    resolved: Vec<crate::discovery::mindfile::ResolvedHook>,
    supplied: Option<&str>,
    event: crate::discovery::mindfile::HookEvent,
) -> (
    Vec<crate::discovery::mindfile::ResolvedHook>,
    Option<Vec<String>>,
) {
    use crate::discovery::mindfile::ResolvedHook;

    // Treat empty/whitespace as absent.
    let effective = match supplied.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => s,
        None => return (resolved, None),
    };

    // Split into the overridden event's commands vs. the other event's hooks.
    let mut replaced: Vec<String> = Vec::new();
    let mut others: Vec<ResolvedHook> = Vec::new();
    for hook in resolved {
        if hook.event == event {
            replaced.push(hook.run);
        } else {
            others.push(hook);
        }
    }

    // Result: the override hook first, then the untouched other-event hooks.
    let override_hook = ResolvedHook {
        run: effective.to_owned(),
        name: None,
        optional: false,
        event,
    };
    let mut result = Vec::with_capacity(1 + others.len());
    result.push(override_hook);
    result.extend(others);

    let replaced = if replaced.is_empty() {
        None
    } else {
        Some(replaced)
    };
    (result, replaced)
}

/// Apply a `meld --install-hook` override to a source's resolved hooks (HOOK-56):
/// `apply_hook_override` specialized to the install event.
pub fn apply_install_override(
    resolved: Vec<crate::discovery::mindfile::ResolvedHook>,
    supplied: Option<&str>,
) -> (
    Vec<crate::discovery::mindfile::ResolvedHook>,
    Option<Vec<String>>,
) {
    apply_hook_override(
        resolved,
        supplied,
        crate::discovery::mindfile::HookEvent::Install,
    )
}
