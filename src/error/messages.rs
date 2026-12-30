//! The multi-line message builders the error variants render through.

use super::*;

/// A path for an error message, stripped (DSC-95). A source manifest's path
/// runs through a clone directory, whose components come from the source.
pub(super) fn shown_path(path: &std::path::Path) -> String {
    crate::sanitize::strip_ansi(&path.display().to_string())
}

/// The [`MindError::AmbiguousHookTarget`] message (HOOK-105/HOOK-106): both
/// disambiguating forms it prints (`source:<target>` and the kind-qualified
/// item ref) are runnable `mind hooks run <arg>` commands, and `target` /
/// `item_forms` are exactly as attacker-influenced as a `HooksNotRun` resolved
/// identity (a source identity or `<source>#<kind>:<name>` item form under the
/// same permissive `validate_prefix`/`is_safe_manifest_path` validators, which
/// allow shell metacharacters including an embedded `'`). Each is passed
/// through [`shell_quote`] before it lands in a printed command, exactly as
/// `hooks_not_run_message` treats a resolved identity -- an unquoted value
/// here would be the same class of injection HOOK-106 already closed for
/// `HooksNotRun`, just reachable through this sibling message instead. The
/// plain-English mentions of `target` earlier in the sentence (describing
/// *what* is ambiguous, not a command to run) are left bare: they are prose,
/// not something a reader is invited to paste into a shell.
pub(super) fn ambiguous_hook_target_message(target: &str, item_forms: &[String]) -> String {
    let source_arg = shell_quote(&format!("source:{target}"));
    let item_form = item_forms.first().map(String::as_str).unwrap_or("");
    let item_arg = shell_quote(item_form);
    format!(
        "'{target}' is ambiguous: it names both the registered source '{target}' and installed item(s) matching the same string; \
         to target the source, run `mind hooks run {source_arg}`; to target an item, use a kind-qualified ref, e.g. `mind hooks run {item_arg}`"
    )
}

/// The [`MindError::HooksNotRun`] message (HOOK-106/107/108): see the
/// variant's doc comment for the single-vs-several-`resolved` distinction.
///
/// `resolved` identities are shell-quoted (HOOK-106) before they are placed
/// into the printed "re-run with ..." command: they come from source names,
/// marketplace aliases, and item-link paths, none of which are restricted
/// against shell metacharacters, so pasting the remedy verbatim must not be
/// able to run anything beyond `mind hooks run`. The single-match arm puts the
/// runnable command on its own line, indented, with no surrounding shell-quote
/// character (no `"..."` frame): the identity inside it is itself
/// single-quoted by `shell_quote`, and framing the whole command in a
/// DOUBLE-quote presentation frame (as this arm once did) is copyable in a way
/// that re-exposes `$`/backtick metacharacters -- a double-quoted context
/// keeps `$` and a backtick special, so a verbatim paste of the frame's
/// closing/opening double quotes together with the single-quoted identity
/// inside it would let a `$(...)`/backtick payload fire again, even though the
/// identity is safely single-quoted on its own. Putting the command on its own
/// line with no quote character to paste along with it removes that surface
/// entirely, while staying readable.
pub(super) fn hooks_not_run_message(
    target: &str,
    event: &str,
    skipped: usize,
    resolved: &[String],
) -> String {
    debug_assert!(
        !resolved.is_empty(),
        "hooks_not_run_message: resolved must never be empty -- both construction sites \
         (run_source_hooks/run_item_hooks) only build MindError::HooksNotRun once at least \
         one contributor pushed a resolved identity"
    );
    match resolved {
        [one] => {
            let (how, command) = crate::hook::rerun(&shell_quote(one), event);
            format!(
                "hooks run '{one}': {skipped} hook(s) had work to do but were skipped for want \
                 of consent (not a terminal); re-run {how}:\n  {command}"
            )
        }
        _ => {
            let names = if resolved.is_empty() {
                String::new()
            } else {
                let quoted: Vec<String> = resolved.iter().map(|n| shell_quote(n)).collect();
                format!(" ({})", quoted.join(", "))
            };
            let (how, command) = crate::hook::rerun("<name>", event);
            format!(
                "hooks run '{target}': {skipped} hook(s) had work to do but were skipped for \
                 want of consent (not a terminal), across {} matched target(s){names}; re-run \
                 each {how} '{command}', substituting each resolved name above for <name>",
                resolved.len()
            )
        }
    }
}

/// The [`MindError::LinkedSourceGone`] message (CLI-212/CLI-213). The
/// `mind unmeld <source>` remedy is a copy-paste command, and `source_name` is
/// an attacker-influenced source identity (a source name, a `meld --namespace`/
/// `[source].namespace` alias, or an item-link `#<path>` segment; see
/// `validate_prefix`/`is_safe_manifest_path`, which permit shell
/// metacharacters), so the identity inside the runnable command is passed
/// through [`shell_quote`] before it lands there -- the same rule the `hooks
/// run` remedy family applies (HOOK-106, generalized by CLI-225). The earlier
/// bare mentions of `source_name`/`path` are English prose naming what is gone,
/// not a command, so they are left unquoted. This closes the same
/// single-quote-framed-raw-value injection the `hooks run` family closed:
/// before this, a `'`-carrying source name in a stale/tampered registry entry
/// broke out of the old `'mind unmeld {source_name}'` frame, and pasting the
/// suggested `mind unmeld ...` ran the injected code.
pub(super) fn linked_source_gone_message(source_name: &str, path: &str) -> String {
    let quoted = shell_quote(source_name);
    format!(
        "source '{source_name}': linked working tree '{path}' is gone; run `mind unmeld {quoted}` to drop it, or restore the directory"
    )
}

/// The [`MindError::AgentCollision`] and [`MindError::LinkCollision`] message
/// (NS-41, LIFE-67). Both remedies are copy-paste commands carrying
/// source-controlled names, which are not restricted against shell
/// metacharacters, so the argument is shell-quoted (CLI-225).
pub(super) fn link_conflict_message(c: &LinkConflict) -> String {
    let LinkConflict {
        item,
        source,
        link,
        holder,
        holder_source,
        ..
    } = c;
    if c.installed {
        let arg = shell_quote(holder);
        format!(
            "{item} from source '{source}' conflicts with the installed {holder} from \
             '{holder_source}': both link as {link} in the agent home -- run \
             `mind forget {arg}` to remove the installed one first"
        )
    } else {
        let arg = shell_quote(&format!("{holder_source}#{holder}"));
        format!(
            "{item} from source '{source}' conflicts with {holder} from '{holder_source}': both \
             link as {link} in the agent home -- learn only one of them, e.g. `mind learn {arg}`"
        )
    }
}

/// The [`MindError::UpgradeRenameCollision`] message (LIFE-46, CLI-225). The
/// `mind forget <existing>` remedy is a copy-paste command, and `existing` is
/// the manifest key (`kind:name`, the effective name) the item claiming `key` is
/// installed under -- derived from a source-controlled item name. `catalog::is_safe_item_name` rejects only `/`,
/// `\`, a NUL byte, and blocked Unicode; it does NOT restrict shell
/// metacharacters (`;`, whitespace, `$(...)`, a backtick), so a skill named e.g.
/// `x; touch /tmp/pwned` would run the attacker's command when the remedy is
/// pasted. It and the source name are passed through [`shell_quote`] before they
/// land in a command; the other mentions are prose, left unquoted.
pub(super) fn upgrade_rename_collision_message(
    key: &str,
    existing: &str,
    existing_source: &str,
    incoming: &str,
    incoming_source: &str,
) -> String {
    let forget_arg = shell_quote(existing);
    // spec: CLI-28 -- `unmeld` takes a glob.
    let unmeld_arg = shell_quote(&glob::Pattern::escape(incoming_source));
    format!(
        "upgrade cannot rename to '{key}': it is already claimed by the item from source \
         '{existing_source}', and {incoming} from source '{incoming_source}' would also resolve \
         to this key; run `mind forget {forget_arg}` to remove the first, or `mind unmeld \
         {unmeld_arg}` and meld it again with `--namespace <prefix>` to keep both"
    )
}

/// The [`MindError::SkillCollision`] message (NS-43/NS-45). The
/// `mind meld --namespace <prefix> <repo>` remedy is a copy-paste command
/// (once `<repo>` is filled in), and `suggested` is the prefix derived from the
/// incoming source's repo name / last URL component -- for a local-path meld
/// that is a directory basename, which can carry a `;`/`'`/space and is not
/// restricted against shell metacharacters. It is passed through [`shell_quote`]
/// before it lands in the runnable command (CLI-225, the same rule as
/// HOOK-106). The conflict list built by `format_conflicts` is a bulleted
/// listing, not a command a reader pastes, so its names are not quoted here.
pub(super) fn skill_collision_message(
    conflicts: &[(String, String, String)],
    suggested: &str,
) -> String {
    let ns = shell_quote(suggested);
    format!(
        "name collision: the following items from the incoming source conflict with \
         already-installed items:\n{}\nrun `mind meld --namespace {ns} <repo>` \
         to namespace the incoming source",
        format_conflicts(conflicts)
    )
}

/// The [`MindError::RemovedKey`] message (DSC-127): the key, what replaced it,
/// and, for a source already melded, the commands its consumer can run.
pub(super) fn removed_key_message(
    path: &std::path::Path,
    key: &str,
    instead: &str,
    melded: Option<&str>,
) -> String {
    let mut out = format!(
        "mind.toml at {} sets `{key}`, a key mind no longer reads: {instead}",
        shown_path(path)
    );
    if let Some(source) = melded {
        let source = crate::sanitize::strip_ansi(source);
        let arg = shell_quote(&source);
        out.push_str(&format!(
            "\nonly the author of '{source}' can change it: run `mind sync {arg}` once they \
             have, or `mind unmeld {arg}` to drop the source"
        ));
    }
    out
}

/// The [`MindError::UnsafePrefix`] message (NS-28/NS-72). `prefix` is
/// source-controlled (a melded repo's `[source].namespace`), so it is routed
/// through [`crate::sanitize::strip_ansi`] before display, the same pattern
/// [`unsafe_name_message`] uses: otherwise the rejection meant to stop a
/// bidi-spoofing or terminal-injecting prefix would itself write that raw
/// payload to stderr. The cause list is worded generically ("an invisible,
/// bidi, or zero-width character") rather than enumerating specific code
/// points, since the exact blocked set lives in `sanitize.rs` and can grow.
pub(super) fn unsafe_prefix_message(prefix: &str) -> String {
    format!(
        "'{}' cannot be used as a namespace prefix: it must be a single safe path component \
         (no `/`, `\\`, `:`, `.`, `..`, leading `~`, NUL, control character, or an invisible, \
         bidi, or zero-width character)",
        crate::sanitize::strip_ansi(prefix)
    )
}

/// The [`MindError::UnsafeName`] message (NS-28). The raise site
/// (`install.rs`) fires on path-traversal characters, an embedded NUL, and an
/// empty name alike, so the cause list must cover all three rather than only
/// naming path traversal -- otherwise an ordinary-looking name that failed for
/// carrying a NUL (`foo\0bar`, itself stripped for display below) is paired
/// with a cause ("contains path-traversal characters") that plainly does not
/// apply to it. `name` is routed through [`crate::sanitize::strip_ansi`]
/// before display (DSC-95); when that stripping actually changed the value,
/// the message says so explicitly, so the reader is not left comparing the
/// displayed name against what they typed and finding a mismatch with no
/// explanation.
pub(super) fn unsafe_name_message(name: &str) -> String {
    let stripped = crate::sanitize::strip_ansi(name);
    let display_note = if stripped != name {
        " (shown above with non-printing characters stripped for display)"
    } else {
        ""
    };
    format!(
        "unsafe effective name '{stripped}'{display_note}: contains path-traversal characters, \
         resolves to a relative component (`.`/`..`), contains a NUL byte, or is empty; \
         refusing to build store or link paths from it"
    )
}

/// The [`MindError::ItemNotFound`] message (CLI-179). When `query` itself
/// carries a character DSC-95 would sanitize away for display (a control byte,
/// ANSI escape, or invisible/bidi code point), a plain "no item matches"
/// leaves the reader stuck comparing a name they can see (from `recall`,
/// already sanitized for display) against a ref they typed that will never
/// literally match it; a trailing hint names the likely cause instead of
/// leaving the mismatch unexplained.
pub(super) fn item_not_found_message(query: &str, sources: usize) -> String {
    let base = if sources == 0 {
        format!(
            "no item matches '{query}'; no sources are melded yet -- run `mind meld <repo>` to add one"
        )
    } else {
        // `probe` searches for a plain substring, so a `kind:` / `source#` ref
        // passes on its bare name, and a glob nothing.
        // spec: CLI-225
        let name = crate::resolve::parse_item_ref(query)
            .map_or_else(|_| query.to_string(), |parsed| parsed.name);
        let search = if name.contains(['*', '?', '[', ':', '#'])
            || crate::sanitize::has_blocked_chars(&name)
        {
            "mind probe".to_string()
        } else {
            format!("mind probe {}", crate::sanitize::shell_quote(&name))
        };
        format!(
            "no item matches '{query}' across {sources} melded source(s); run `{search}` to search available items"
        )
    };
    if crate::sanitize::has_blocked_chars(query) {
        format!(
            "{base} (note: this ref may contain a non-printing character that makes it \
             untypeable as shown; compare it byte-for-byte with `mind probe`)"
        )
    } else {
        base
    }
}

/// The [`MindError::NotInstalled`] message. DSC-95 sanitizes the *display* of
/// an installed name (e.g. in `recall`) while keeping the raw name as
/// identity, so `forget <the displayed name>` can fail here even though
/// `recall` just showed what looks like the same name -- because the raw name
/// carries a non-printing character `recall`'s display stripped. A trailing
/// hint names that possibility rather than leaving an unfalsifiable-looking
/// contradiction.
pub(super) fn not_installed_message(name: &str) -> String {
    if crate::sanitize::has_blocked_chars(name) {
        format!(
            "'{name}' is not installed (note: this ref may contain a non-printing character \
             that makes it untypeable as shown; compare it byte-for-byte with `mind recall`)"
        )
    } else {
        format!("'{name}' is not installed; run `mind recall` to see what is")
    }
}

/// ` (<text>)`, a remedy that needs a terminal, or nothing under `--json`: a
/// `--json` run asks nobody, on a terminal or not.
// spec: LIFE-45
fn terminal_remedy(text: &str) -> String {
    if crate::render::ctx().json {
        String::new()
    } else {
        format!(" ({text})")
    }
}

/// The [`MindError::ConfirmationRequired`] message.
// spec: LIFE-45
pub(super) fn confirmation_required_message(action: &str) -> String {
    format!(
        "{action} needs confirmation; re-run with --yes{}",
        terminal_remedy("or in an interactive terminal")
    )
}

/// The [`MindError::MeldUnconfirmed`] message.
// spec: CLI-306
pub(super) fn meld_unconfirmed_message(source: &str, pending: Option<usize>) -> String {
    let what = match pending {
        None => format!("{source} was not melded: installing its items needs confirmation"),
        Some(n) => format!("{source} has {n} item(s) to install, which needs confirmation"),
    };
    format!(
        "{what}; pass --yes to install them, or --register-only to leave them uninstalled{}",
        terminal_remedy("or run in an interactive terminal")
    )
}

/// The [`MindError::UpgradeTargetNotFound`] message.
// spec: CLI-305
pub(super) fn upgrade_target_not_found_message(target: &str, source: Option<&str>) -> String {
    match source {
        Some(source) => format!(
            "no installed item from a source matching '{source}' matches '{target}'; \
             run `mind recall` to see what is installed"
        ),
        None => format!(
            "no installed item or melded source matches '{target}'; run `mind recall` to see \
             what is installed"
        ),
    }
}

/// The [`MindError::SourceNotFound`] message.
// spec: CLI-291
pub(super) fn source_not_found_message(name: &str, near: &[String]) -> String {
    let list = "`mind recall --sources`";
    if near.is_empty() {
        return format!("no melded source matches '{name}'; run {list} to list melded sources");
    }
    let near: Vec<String> = near.iter().map(|n| format!("'{n}'")).collect();
    format!(
        "no melded source matches '{name}'; did you mean {}? {list} lists melded sources",
        near.join(" or ")
    )
}

/// The [`MindError::InvalidRoot`] message (DSC-95). Both `source_name` and
/// `root` are source-controlled and reach `main.rs`'s `eprintln!("error:
/// {err}")` verbatim, so each is routed through [`crate::sanitize::strip_ansi`]
/// before display -- the same pattern [`unsafe_name_message`] uses.
pub(super) fn invalid_root_message(source_name: &str, root: &str) -> String {
    format!(
        "source '{}': scan root '{}' is not a directory in the clone",
        crate::sanitize::strip_ansi(source_name),
        crate::sanitize::strip_ansi(root)
    )
}

/// The [`MindError::PluginDirectoryMissing`] message (MKT-19), sanitized like
/// [`invalid_root_message`].
pub(super) fn plugin_directory_missing_message(source_name: &str, path: &str) -> String {
    format!(
        "source '{}': its marketplace lists the plugin at '{}', which is not a directory in \
         the clone",
        crate::sanitize::strip_ansi(source_name),
        crate::sanitize::strip_ansi(path)
    )
}

/// The [`MindError::LinkKindMismatch`] message (LNK-21). `kind` is usually one
/// of the five item-kind words ("agent" is the one that needs "an"), but for
/// the frontmatter-parse-failure call site it is arbitrary source-controlled
/// text, so this picks the article rather than hardcoding "a".
pub(super) fn link_kind_mismatch_message(
    source_name: &str,
    path: &str,
    kind: &str,
    reason: &str,
) -> String {
    let article = if kind.starts_with(['a', 'e', 'i', 'o', 'u']) {
        "an"
    } else {
        "a"
    };
    format!(
        "source '{}': linked path '{}' cannot be {article} {}: {}",
        crate::sanitize::strip_ansi(source_name),
        crate::sanitize::strip_ansi(path),
        crate::sanitize::strip_ansi(kind),
        crate::sanitize::strip_ansi(reason)
    )
}

/// The [`MindError::DuplicateItem`] message (DSC-95). Both `source_name` and
/// `name` are source-controlled and reach `main.rs`'s `eprintln!("error:
/// {err}")` verbatim, so each is routed through [`crate::sanitize::strip_ansi`]
/// before display -- the same pattern [`unsafe_name_message`] uses.
pub(super) fn duplicate_item_message(source_name: &str, kind: ItemKind, name: &str) -> String {
    format!(
        "source '{}' offers {kind} '{}' more than once; a kind and name must be unique within a \
         source",
        crate::sanitize::strip_ansi(source_name),
        crate::sanitize::strip_ansi(name)
    )
}

/// The [`MindError::LearnPatternNoMatch`] message (CLI-236, CLI-225, DSC-95).
/// See the variant's doc comment for why `source_name` is both sanitized and,
/// for the occurrence inside the backticked `mind probe` command, shell-quoted:
/// it is source-controlled (an item-link identity embeds a repo-controlled
/// path) and this message is its own suggested remedy, so an unquoted
/// occurrence would let a hostile repo turn the remedy into an injection when
/// pasted, exactly the class of bug `hooks_not_run_message` closed for HOOK-106
/// and generalized here as CLI-225. `pattern` never appears inside a command
/// here, but is sanitized too, defensively.
pub(super) fn learn_no_match_message(pattern: &str, source_name: &str) -> String {
    let pattern = crate::sanitize::strip_ansi(pattern);
    let source_name = crate::sanitize::strip_ansi(source_name);
    let quoted = shell_quote(&source_name);
    format!(
        "--learn pattern '{pattern}' matches no item in source '{source_name}'; run `mind probe --source {quoted} --no-tui` to list what it offers. An item the source's inventory does not declare needs `--add-root <dir>` at the meld that registers the source (`unmeld` first if it is already melded), and a curated super-source's nested sources register as their own sources"
    )
}

/// The [`MindError::ProfileNotFound`] message (PROF-14, DSC-95). The profile
/// and declared names are sanitized too, defensively: a declared name has
/// passed PROF-2, but the queried one may come from a curator entry.
pub(super) fn profile_not_found_message(
    profile: &str,
    source_name: &str,
    declared: &[String],
) -> String {
    let profile = crate::sanitize::strip_ansi(profile);
    let source_name = crate::sanitize::strip_ansi(source_name);
    if declared.is_empty() {
        format!("source '{source_name}' declares no profiles, so it has no profile '{profile}'")
    } else {
        let names: Vec<String> = declared
            .iter()
            .map(|d| crate::sanitize::strip_ansi(d))
            .collect();
        format!(
            "source '{source_name}' declares no profile '{profile}'; declared profiles: {}",
            names.join(", ")
        )
    }
}

/// The [`MindError::Git`] message (CLI-186). git's stderr carries the remote's
/// own `remote:` lines, and the url and args can come from a curator's
/// `mind.toml`, so each is sanitized here, wherever the error is printed. The
/// stderr is sanitized line by line, so its lines stay lines.
pub(super) fn git_failure_message(
    url: &str,
    args: &[String],
    status: Option<ExitStatus>,
    stderr: &str,
) -> String {
    let stderr = if stderr.is_empty() {
        "<no stderr>".to_string()
    } else {
        crate::sanitize::strip_ansi_lines(stderr)
    };
    let args: Vec<String> = args
        .iter()
        .map(|a| crate::sanitize::strip_ansi(a))
        .collect();
    format!(
        "git {} failed for {}{}: {stderr}",
        args.join(" "),
        crate::sanitize::strip_ansi(url),
        status_suffix(status)
    )
}

pub(super) fn status_suffix(status: Option<ExitStatus>) -> String {
    match status.and_then(|s| s.code()) {
        Some(code) => format!(" (exit {code})"),
        None => String::new(),
    }
}

/// Whose hook it is: a source's, or an item's with the source it is from.
// spec: HOOK-205
pub(crate) fn hook_owner(source: &str, item: Option<&str>) -> String {
    let source = crate::sanitize::strip_ansi(source);
    match item {
        Some(item) => format!("{} from '{source}'", crate::sanitize::strip_ansi(item)),
        None => format!("source '{source}'"),
    }
}

/// Name a hook by its event, its label, and its owner. The label is what the
/// hook's frame is headed with: the author's `[[hooks]].name` or, absent one,
/// the command itself (HOOK-51). It equals the event for an item's lifecycle
/// hook, and is then left out.
pub(crate) fn hook_title(event: &str, label: &str, owner: &str) -> String {
    if event == label {
        format!("{event} hook for {owner}")
    } else {
        format!("{event} hook '{label}' for {owner}")
    }
}
