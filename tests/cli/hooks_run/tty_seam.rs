use super::*;

// ---------------------------------------------------------------------------
// HOOK-109: the MIND_TTY seam, and the interactive branches it makes
// reachable -- notably HOOK-106's distinction between a non-TTY skip (cause +
// remedy, an error) and an interactive decline (plain note, exit 0).
// ---------------------------------------------------------------------------

/// With `MIND_TTY` forcing the interactive branch, a declined source hook is an
/// interactive decline, not a consent failure: the plain HOOK-106 note with no
/// cause and no remedy, and exit 0 (the hook existed but nothing was skipped
/// *for want of consent*, so HOOK-107's predicate does not fire).
#[test]
fn hooks_run_interactive_decline_prints_the_plain_note_and_exits_zero() {
    // spec: HOOK-109 HOOK-106 HOOK-107
    let sb = Sandbox::new("tty-decline");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[hooks]]\n",
            "name = \"setup\"\n",
            "run = \"touch declined.sentinel\"\n",
            "event = \"install\"\n",
        ),
    );
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);

    let r = sb.mind_env_stdin(
        &["hooks", "run", "--event", "install", "tty-decline"],
        &[("MIND_TTY", "1")],
        "n\n",
    );
    assert!(
        r.stdout.contains("====== hook: setup ======"),
        "MIND_TTY must take the prompting branch, which discloses the hook \
         first: {}",
        r.stdout
    );
    assert!(
        r.stdout.contains("skipped install hook 'setup'"),
        "a declined hook is still noted as skipped: {}",
        r.stdout
    );
    assert!(
        !r.stdout.contains("not a terminal"),
        "an interactive decline has no non-TTY cause to name: {}",
        r.stdout
    );
    assert!(
        !r.stdout.contains("--accept-hooks"),
        "an interactive decline is an active choice, so no unattended remedy \
         is suggested: {}",
        r.stdout
    );
    assert!(
        r.success,
        "an interactive decline is not a consent failure, so exit 0: {}\n{}",
        r.stdout, r.stderr
    );
    assert!(
        !sb.source.join("declined.sentinel").exists(),
        "the declined hook must not have run"
    );
}

/// The other arm of the same seam: an accepted prompt runs the hook, with no
/// `--accept-hooks=install,update,uninstall` anywhere in the invocation.
#[test]
fn hooks_run_interactive_accept_runs_the_hook() {
    // spec: HOOK-109 HOOK-100
    let sb = Sandbox::new("tty-accept");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[hooks]]\n",
            "name = \"setup\"\n",
            "run = \"touch accepted.sentinel\"\n",
            "event = \"install\"\n",
        ),
    );
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);

    let r = sb.mind_env_stdin(
        &["hooks", "run", "--event", "install", "tty-accept"],
        &[("MIND_TTY", "1")],
        "y\n",
    );
    assert!(r.success, "accepted run: {}\n{}", r.stdout, r.stderr);
    assert!(
        r.stdout.contains("running install hook 'setup'"),
        "the accepted hook must be reported as running: {}",
        r.stdout
    );
    assert!(
        sb.source.join("accepted.sentinel").exists(),
        "the accepted hook must have run: {}",
        r.stdout
    );
}

/// Priority-4 side effect of the CLI-217 fd redirect: under `--json`, fd 1 is
/// pointed at stderr for the WHOLE run (main.rs's `json_stdout`), including
/// while `hook::decide` is soliciting an interactive answer
/// (`--accept-hooks` is not passed here, and `MIND_TTY=1` forces the
/// prompting branch). The disclosure and the prompt text are `print!`/
/// `println!` in src/hook/mod.rs, exactly as exposed to the redirect as anything
/// else on this path -- this confirms they still reach the user (on stderr)
/// and that reading the answer from stdin still works with fd 1 no longer
/// pointing at the real stdout.
#[test]
fn hooks_run_json_interactive_accept_prompts_on_stderr_and_runs_the_hook() {
    // spec: CLI-217 CLI-222 HOOK-109 HOOK-100
    let sb = Sandbox::new("tty-accept-json");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[hooks]]\n",
            "name = \"setup\"\n",
            "run = \"touch accepted.sentinel\"\n",
            "event = \"install\"\n",
        ),
    );
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);

    let r = sb.mind_env_stdin(
        &[
            "--json",
            "hooks",
            "run",
            "--event",
            "install",
            "tty-accept-json",
        ],
        &[("MIND_TTY", "1")],
        "y\n",
    );
    assert!(r.success, "accepted run --json: {}\n{}", r.stdout, r.stderr);
    assert!(
        sb.source.join("accepted.sentinel").exists(),
        "the accepted hook must have run even though fd 1 is redirected under \
         --json: {} {}",
        r.stdout,
        r.stderr
    );
    // `hooks run --json` on a successful run answers with the CLI-222 tally
    // document (existed=1, ran=1, skipped=0), not silence.
    let doc: serde_json::Value = serde_json::from_str(r.stdout.trim()).unwrap_or_else(|e| {
        panic!(
            "hooks run --json stdout must parse as one JSON document ({e}): {:?}",
            r.stdout
        )
    });
    assert_eq!(doc["schema"], 1, "{doc}");
    assert_eq!(doc["action"], "hooks-run", "{doc}");
    assert_eq!(doc["target"], "tty-accept-json", "{doc}");
    assert_eq!(doc["event"], "install", "{doc}");
    assert_eq!(doc["existed"], 1, "{doc}");
    assert_eq!(doc["ran"], 1, "{doc}");
    assert_eq!(doc["skipped"], 0, "{doc}");
    assert!(
        r.stderr.contains("====== hook: setup ======") && r.stderr.contains("Run this hook?"),
        "the interactive disclosure and prompt must still reach the user, on \
         stderr, with fd 1 redirected: {:?}",
        r.stderr
    );
    assert!(
        r.stderr.contains("running install hook 'setup'"),
        "the progress line must also be visible on stderr: {:?}",
        r.stderr
    );
}

/// A falsey `MIND_TTY` value keeps the non-TTY behavior even with a real reply
/// waiting on stdin: the override decides, and `0` means "not a terminal".
#[test]
fn hooks_run_falsey_mind_tty_keeps_the_non_tty_skip() {
    // spec: HOOK-109 HOOK-106
    let sb = Sandbox::new("tty-off");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[hooks]]\n",
            "name = \"setup\"\n",
            "run = \"touch never.sentinel\"\n",
            "event = \"install\"\n",
        ),
    );
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);

    let r = sb.mind_env_stdin(
        &["hooks", "run", "--event", "install", "tty-off"],
        &[("MIND_TTY", "0")],
        "y\n",
    );
    assert!(
        r.stdout.contains("not a terminal"),
        "MIND_TTY=0 must keep the non-TTY skip and its cause: {}",
        r.stdout
    );
    assert!(
        !r.success,
        "the non-TTY skip is still a HOOK-107 error: {}\n{}",
        r.stdout, r.stderr
    );
    assert!(
        !sb.source.join("never.sentinel").exists(),
        "a hook must never run on a reply the non-TTY branch did not read"
    );
}

/// The item-target arm of the same distinction: an interactively declined item
/// hook is not a HOOK-108 error (exit 0), and the hook does not run.
#[test]
fn hooks_run_item_interactive_decline_exits_zero() {
    // spec: HOOK-108 HOOK-109
    let sb = Sandbox::new("item-decline");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[items]]\n",
            "kind = \"skill\"\n",
            "name = \"scanner\"\n",
            "path = \"skills/scanner\"\n",
            "install = \"touch item-declined.sentinel\"\n",
        ),
    );
    sb.write_and_commit(
        "skills/scanner/SKILL.md",
        "---\ndescription: scanner\n---\n# scanner\n",
    );
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);
    let r = sb.mind(&[
        "learn",
        "scanner",
        "--accept-hooks=install,update,uninstall",
    ]);
    assert!(r.success, "learn: {}", r.stderr);

    // `learn` with the bypass already ran the item's install hook; clear its
    // sentinel so the assertion below observes only this run.
    let sentinel = sb
        .mind_home
        .join("store/skill/scanner/item-declined.sentinel");
    std::fs::remove_file(&sentinel).expect("learn should have created the sentinel");

    let r = sb.mind_env_stdin(
        &["hooks", "run", "--event", "install", "item-decline#scanner"],
        &[("MIND_TTY", "1")],
        "n\n",
    );
    assert!(
        r.success,
        "an interactively declined item hook is an active choice, not a \
         consent failure: {}\n{}",
        r.stdout, r.stderr
    );
    assert!(
        !sentinel.exists(),
        "the declined item hook must not have run: {}",
        r.stdout
    );
}

// ---------------------------------------------------------------------------
// HOOK-106 as an executable contract, not a string.
//
// The point of the remedy is that it can be pasted and run with nothing to
// fill in. Asserting the text only proves the text; these tests take the
// command the run actually printed, split it into argv, and execute it, then
// assert the *skipped hook* ran and no other did.
// ---------------------------------------------------------------------------

/// Take the `mind ...` command a HOOK-106 note or a HOOK-107/HOOK-108 error
/// offers as its remedy and return it as argv with the leading `mind` dropped,
/// ready to hand back to [`Sandbox::mind`]. Panics when `text` carries no
/// remedy, so a round-trip test can never pass by quietly finding nothing to
/// run.
///
/// The command sits on its own indented line right after a "re-run unattended
/// with:" lead, with no surrounding shell-quote character (HOOK-106 Fix 2): a
/// `"..."` presentation frame around the resolved identity's own
/// `shell_quote`-applied single quotes would re-expose `$`/backtick inside it
/// when the frame's own quotes are pasted along with the command, so neither
/// the note (`commands/hooks_run.rs`) nor the single-match error arm use one anymore.
/// Any single-quoted token on that line is unescaped via [`shell_split`]
/// before being handed back, so the returned argv is exactly what a real
/// shell would produce, not the raw quoted text.
pub(super) fn remedy_argv(text: &str) -> Vec<String> {
    const LEAD: &str = "re-run unattended with:\n";
    let start = text
        .find(LEAD)
        .unwrap_or_else(|| panic!("no remedy in output: {text:?}"));
    let after_lead = &text[start + LEAD.len()..];
    let line = after_lead.lines().next().unwrap_or(after_lead).trim();
    let mut argv = shell_split(line);
    assert_eq!(
        argv.first().map(String::as_str),
        Some("mind"),
        "the remedy must be a `mind` invocation: {text:?}"
    );
    argv.remove(0);
    assert!(
        !argv.iter().any(|a| a.contains('<') || a.contains('>')),
        "the remedy must carry no placeholder to fill in: {argv:?}"
    );
    argv
}

pub(super) fn as_args(argv: &[String]) -> Vec<&str> {
    argv.iter().map(String::as_str).collect()
}

/// The install-event round trip: the command the skip note printed, run
/// verbatim, runs the hook that was skipped.
#[test]
fn remedy_from_a_source_install_skip_runs_the_skipped_hook_verbatim() {
    // spec: HOOK-106 HOOK-107
    let sb = Sandbox::new("remedy-rt-install");
    sb.write_and_commit(
        "mind.toml",
        &format!(
            concat!(
                "[[hooks]]\n",
                "name = \"setup\"\n",
                "run = \"{}\"\n",
                "event = \"install\"\n",
            ),
            sb.touch("install-ran.sentinel")
        ),
    );
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);

    let skipped = sb.mind(&[
        "hooks",
        "run",
        "--event",
        "install",
        "--force",
        "remedy-rt-install",
    ]);
    assert!(!skipped.success, "must fail: {}", skipped.stderr);
    assert!(
        !sb.sentinel("install-ran.sentinel").exists(),
        "the hook must not have run yet"
    );

    let argv = remedy_argv(&skipped.stderr);
    let redo = sb.mind(&as_args(&argv));
    assert!(
        redo.success,
        "the printed remedy must run clean: {argv:?}\n{}\n{}",
        redo.stdout, redo.stderr
    );
    assert!(
        sb.sentinel("install-ran.sentinel").exists(),
        "the remedy must actually run the skipped install hook: {argv:?}\n{}",
        redo.stdout
    );
}

/// The regression HOOK-106 exists for, proved by execution rather than by
/// string match: after an `--event uninstall` skip, the printed remedy must run
/// the UNINSTALL hook. Without the `--event` segment it would run the source's
/// install hook instead -- different code, silently substituted.
#[test]
fn remedy_from_an_uninstall_skip_runs_the_uninstall_hook_not_the_install_one() {
    // spec: HOOK-106
    let sb = Sandbox::new("remedy-rt-uninstall");
    sb.write_and_commit(
        "mind.toml",
        &format!(
            concat!(
                "[[hooks]]\n",
                "name = \"setup\"\n",
                "run = \"{}\"\n",
                "event = \"install\"\n",
                "\n",
                "[[hooks]]\n",
                "name = \"cleanup\"\n",
                "run = \"{}\"\n",
                "event = \"uninstall\"\n",
            ),
            sb.touch("install-ran.sentinel"),
            sb.touch("uninstall-ran.sentinel"),
        ),
    );
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);
    assert!(
        !sb.sentinel("install-ran.sentinel").exists(),
        "meld in a non-TTY must have skipped the install hook"
    );

    let skipped = sb.mind(&[
        "hooks",
        "run",
        "--event",
        "uninstall",
        "remedy-rt-uninstall",
    ]);
    assert!(!skipped.success, "must fail: {}", skipped.stderr);

    // Both the note (stdout) and the error (stderr) advertise a remedy; run
    // each of them, since HOOK-106 promises the substitution in both places.
    for (channel, text) in [("note", &skipped.stdout), ("error", &skipped.stderr)] {
        // Execute first and judge by side effect, so a failure here reports
        // what the printed command DID, not what it said.
        let argv = remedy_argv(text);
        let redo = sb.mind(&as_args(&argv));
        assert!(
            redo.success,
            "the {channel} remedy must run clean: {argv:?}\n{}\n{}",
            redo.stdout, redo.stderr
        );
        assert!(
            !sb.sentinel("install-ran.sentinel").exists(),
            "the {channel} remedy ran the source's INSTALL hook instead of the \
             uninstall hook that was skipped -- the printed command silently \
             names different code: {argv:?}\n{}",
            redo.stdout
        );
        assert!(
            sb.sentinel("uninstall-ran.sentinel").exists(),
            "the {channel} remedy must run the hook that was skipped: {argv:?}\n{}",
            redo.stdout
        );
        assert!(
            argv.windows(2)
                .any(|w| w[0] == "--event" && w[1] == "uninstall"),
            "the {channel} remedy must re-select the uninstall event: {argv:?}"
        );
        std::fs::remove_file(sb.sentinel("uninstall-ran.sentinel")).expect("clear sentinel");
    }
}

/// The item-target round trip in the `<source>#<item>` spelling: the HOOK-108
/// error's remedy, run verbatim, runs that item's hook.
#[test]
fn remedy_from_an_item_target_runs_the_items_hook_verbatim() {
    // spec: HOOK-106 HOOK-108
    let sb = Sandbox::new("remedy-rt-item");
    sb.write_and_commit(
        "mind.toml",
        &format!(
            concat!(
                "[[items]]\n",
                "kind = \"skill\"\n",
                "name = \"scanner\"\n",
                "path = \"skills/scanner\"\n",
                "install = \"{}\"\n",
            ),
            sb.touch("item-install-ran.sentinel")
        ),
    );
    sb.write_and_commit(
        "skills/scanner/SKILL.md",
        "---\ndescription: scanner\n---\n# scanner\n",
    );
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);
    let r = sb.mind(&["learn", "scanner"]);
    assert!(r.success, "learn: {}", r.stderr);
    assert!(
        !sb.sentinel("item-install-ran.sentinel").exists(),
        "a non-TTY learn must have skipped the item hook"
    );

    let skipped = sb.mind(&[
        "hooks",
        "run",
        "--event",
        "install",
        "remedy-rt-item#scanner",
    ]);
    assert!(!skipped.success, "must fail: {}", skipped.stderr);

    let argv = remedy_argv(&skipped.stderr);
    let redo = sb.mind(&as_args(&argv));
    assert!(
        redo.success,
        "the printed remedy must run clean: {argv:?}\n{}\n{}",
        redo.stdout, redo.stderr
    );
    assert!(
        sb.sentinel("item-install-ran.sentinel").exists(),
        "the remedy must actually run the skipped item hook: {argv:?}\n{}",
        redo.stdout
    );
}

/// The `mind ...` commands of a run's closing HOOK-200 note, each as argv.
fn closing_note_commands(text: &str) -> Vec<Vec<String>> {
    let Some(at) = text.find("skipped (not a terminal); to run") else {
        return Vec::new();
    };
    text[at..]
        .lines()
        .skip(1)
        .take_while(|l| l.starts_with("  mind "))
        .map(|l| shell_split(l.trim()).split_off(1))
        .collect()
}

/// A verb other than `hooks run` ends with the commands that run what it
/// skipped, and each one, run verbatim, runs its hook.
#[test]
fn a_meld_that_skips_hooks_closes_with_the_commands_that_run_them() {
    // spec: HOOK-200 HOOK-22
    let sb = Sandbox::new("closing-note");
    sb.write_and_commit(
        "mind.toml",
        &format!(
            concat!(
                "[[hooks]]\nname = \"one\"\nrun = \"{}\"\nevent = \"install\"\n\n",
                "[[hooks]]\nname = \"two\"\nrun = \"{}\"\nevent = \"install\"\n\n",
                "[[items]]\nkind = \"skill\"\nname = \"scanner\"\npath = \"skills/scanner\"\n",
                "install = \"{}\"\nuninstall = \"true\"\n\n",
                "[[items]]\nkind = \"tool\"\nname = \"built\"\npath = \"tools/built\"\n",
                "build = \"{}\"\n",
            ),
            sb.touch("one.sentinel"),
            sb.touch("two.sentinel"),
            sb.touch("item.sentinel"),
            sb.touch("build.sentinel"),
        ),
    );
    sb.write_and_commit(
        "skills/scanner/SKILL.md",
        "---\ndescription: scanner\n---\n# scanner\n",
    );
    sb.write_and_commit("tools/built/run.sh", "true\n");

    let r = sb.mind(&["meld", &sb.source_spec(), "--yes"]);
    assert!(r.success, "meld: {}", r.stderr);
    assert!(
        r.stdout.contains("4 hooks skipped (not a terminal)"),
        "every skipped hook counts: {}",
        r.stdout
    );
    let commands = closing_note_commands(&r.stdout);
    assert_eq!(
        commands.len(),
        3,
        "the source's two install hooks share one command: {commands:?}"
    );
    for argv in &commands {
        let redo = sb.mind(&as_args(argv));
        assert!(redo.success, "{argv:?}: {}\n{}", redo.stdout, redo.stderr);
    }
    for name in ["one", "two", "item", "build"] {
        assert!(
            sb.sentinel(&format!("{name}.sentinel")).exists(),
            "the printed commands must run hook {name}: {commands:?}"
        );
    }

    // An uninstall hook's item is gone, so there is nothing left to run.
    let r = sb.mind(&["forget", "scanner"]);
    assert!(r.success, "forget: {}", r.stderr);
    assert!(r.stdout.contains("skipped uninstall hook"), "{}", r.stdout);
    assert!(
        closing_note_commands(&r.stdout).is_empty(),
        "a removed item's hook cannot be run later: {}",
        r.stdout
    );
}

/// The closing note is for hooks nobody was asked about, on stdout only in
/// text mode.
#[test]
fn the_closing_note_is_absent_when_hooks_ran_or_were_declined() {
    // spec: HOOK-200 CLI-217
    let make = |name: &str| {
        let sb = Sandbox::new(name);
        sb.write_and_commit(
            "mind.toml",
            "[[hooks]]\nname = \"setup\"\nrun = \"true\"\nevent = \"install\"\n",
        );
        sb
    };
    let noted =
        |r: &Run| format!("{}{}", r.stdout, r.stderr).contains("skipped (not a terminal); to run");

    let sb = make("closing-accepted");
    let r = sb.mind(&["meld", &sb.source_spec(), "--yes", "--accept-hooks"]);
    assert!(r.success && !noted(&r), "{}\n{}", r.stdout, r.stderr);

    let sb = make("closing-hooks-run");
    let r = sb.mind(&["--json", "meld", &sb.source_spec(), "--yes"]);
    assert!(r.success, "{}", r.stderr);
    assert!(
        r.stderr.contains("1 hook skipped (not a terminal)"),
        "under --json the note is on stderr: {}",
        r.stderr
    );
    serde_json::from_str::<serde_json::Value>(&r.stdout).expect("stdout is one document");
    // `hooks run` names its own remedy (HOOK-106).
    let r = sb.mind(&["hooks", "run", "closing-hooks-run"]);
    assert!(!r.success && !noted(&r), "{}\n{}", r.stdout, r.stderr);
}

/// The combination the remedy is most likely to get wrong: an ITEM target on
/// the UNINSTALL event. The error's remedy, run verbatim, must run the item's
/// uninstall hook and leave its install hook alone.
#[test]
fn remedy_from_an_item_uninstall_target_runs_the_uninstall_hook_only() {
    // spec: HOOK-106 HOOK-108
    let sb = Sandbox::new("remedy-rt-item-un");
    sb.write_and_commit(
        "mind.toml",
        &format!(
            concat!(
                "[[items]]\n",
                "kind = \"skill\"\n",
                "name = \"scanner\"\n",
                "path = \"skills/scanner\"\n",
                "install = \"{}\"\n",
                "uninstall = \"{}\"\n",
            ),
            sb.touch("item-inst.sentinel"),
            sb.touch("item-uninst.sentinel"),
        ),
    );
    sb.write_and_commit(
        "skills/scanner/SKILL.md",
        "---\ndescription: scanner\n---\n# scanner\n",
    );
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);
    let r = sb.mind(&["learn", "scanner"]);
    assert!(r.success, "learn: {}", r.stderr);

    let skipped = sb.mind(&[
        "hooks",
        "run",
        "--event",
        "uninstall",
        "remedy-rt-item-un#scanner",
    ]);
    assert!(!skipped.success, "must fail: {}", skipped.stderr);

    let argv = remedy_argv(&skipped.stderr);
    let redo = sb.mind(&as_args(&argv));
    assert!(
        redo.success,
        "the printed remedy must run clean: {argv:?}\n{}\n{}",
        redo.stdout, redo.stderr
    );
    assert!(
        sb.sentinel("item-uninst.sentinel").exists(),
        "the remedy must run the item's UNINSTALL hook: {argv:?}\n{}",
        redo.stdout
    );
    assert!(
        !sb.sentinel("item-inst.sentinel").exists(),
        "the remedy must not fall back to the item's install hook: \
         {argv:?}\n{}",
        redo.stdout
    );
}

/// The same round trip for the kind-qualified spelling (`<source>#<kind>:<name>`,
/// HOOK-105's explicit item escape): the error must echo the target as typed, so
/// the remedy resolves back to the same item instead of re-entering the
/// source/item ambiguity.
#[test]
fn remedy_from_a_kind_qualified_item_target_round_trips() {
    // spec: HOOK-106 HOOK-108 HOOK-105
    let sb = Sandbox::new("remedy-rt-kind");
    sb.write_and_commit(
        "mind.toml",
        &format!(
            concat!(
                "[[items]]\n",
                "kind = \"skill\"\n",
                "name = \"scanner\"\n",
                "path = \"skills/scanner\"\n",
                "install = \"{}\"\n",
            ),
            sb.touch("kind-item-ran.sentinel")
        ),
    );
    sb.write_and_commit(
        "skills/scanner/SKILL.md",
        "---\ndescription: scanner\n---\n# scanner\n",
    );
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);
    let r = sb.mind(&["learn", "scanner"]);
    assert!(r.success, "learn: {}", r.stderr);

    let target = "remedy-rt-kind#skill:scanner";
    let skipped = sb.mind(&["hooks", "run", "--event", "install", target]);
    assert!(!skipped.success, "must fail: {}", skipped.stderr);

    let argv = remedy_argv(&skipped.stderr);
    assert!(
        argv.iter().any(|a| a == target),
        "the remedy must name the target exactly as typed: {argv:?}"
    );
    let redo = sb.mind(&as_args(&argv));
    assert!(
        redo.success,
        "the printed remedy must run clean: {argv:?}\n{}\n{}",
        redo.stdout, redo.stderr
    );
    assert!(
        sb.sentinel("kind-item-ran.sentinel").exists(),
        "the remedy must run the skipped item hook: {argv:?}\n{}",
        redo.stdout
    );
}

/// An item-link instance's identity carries its own `#<path>` (LNK-4), so the
/// remedy for a skip on that target embeds a `#` that must survive the round
/// trip and still resolve as a SOURCE (HOOK-105), not as an item ref.
#[test]
fn remedy_from_a_link_instance_identity_round_trips_as_a_source_target() {
    // spec: HOOK-106 HOOK-105 HOOK-107
    let sb = Sandbox::new("remedy-rt-link");
    sb.write_and_commit(
        "mind.toml",
        &format!(
            concat!(
                "[[hooks]]\n",
                "name = \"setup\"\n",
                "run = \"{}\"\n",
                "event = \"install\"\n",
            ),
            sb.touch("link-hook-ran.sentinel")
        ),
    );
    sb.write_and_commit(
        "skills/deep/SKILL.md",
        "---\ndescription: deep\n---\n# deep\n",
    );
    let r = sb.mind(&["learn", &sb.link("tree/main/skills/deep")]);
    assert!(r.success, "learn link: {}\n{}", r.stdout, r.stderr);

    let identity = sb.link_identity("skills/deep");
    let skipped = sb.mind(&["hooks", "run", "--event", "install", "--force", &identity]);
    assert!(
        !skipped.success,
        "must fail: {}\n{}",
        skipped.stdout, skipped.stderr
    );

    let argv = remedy_argv(&skipped.stderr);
    assert!(
        argv.contains(&identity),
        "the remedy must carry the link instance's full identity: {argv:?}"
    );
    let redo = sb.mind(&as_args(&argv));
    assert!(
        redo.success,
        "the printed remedy must run clean: {argv:?}\n{}\n{}",
        redo.stdout, redo.stderr
    );
    assert!(
        sb.sentinel("link-hook-ran.sentinel").exists(),
        "the remedy must run the link instance's skipped source hook: \
         {argv:?}\n{}",
        redo.stdout
    );
}

/// A glob selector matching exactly one source: the HOOK-106 note and the
/// HOOK-107 error must AGREE, both substituting the resolved source identity
/// rather than echoing the selector as typed. Before HOOK-106/107's fix, the
/// error's remedy echoed the raw `'*'` selector -- an unquoted shell glob that
/// would expand against the caller's cwd if pasted, naming something that may
/// not even be a source.
#[test]
fn glob_selector_remedy_differs_between_the_note_and_the_error() {
    // spec: HOOK-106 HOOK-107
    let sb = Sandbox::new("remedy-glob");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[hooks]]\n",
            "name = \"setup\"\n",
            "run = \"echo setup\"\n",
            "event = \"install\"\n",
        ),
    );
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);

    let identity = format!(
        "local/{}/remedy-glob",
        sb.base.file_name().unwrap().to_string_lossy()
    );
    let r = sb.mind(&["hooks", "run", "--event", "install", "*"]);
    assert!(!r.success, "must fail: {}\n{}", r.stdout, r.stderr);

    let note_argv = remedy_argv(&r.stdout);
    assert!(
        note_argv.contains(&identity),
        "the note's remedy resolves the glob to the concrete identity: \
         {note_argv:?}"
    );
    let err_argv = remedy_argv(&r.stderr);
    assert!(
        err_argv.contains(&identity),
        "the error's remedy must also resolve the glob to the concrete \
         identity, agreeing with the note: {err_argv:?}"
    );
    assert!(
        !err_argv.iter().any(|a| a.as_str() == "*"),
        "the error's remedy must never echo the raw '*' selector back into a \
         command: {err_argv:?}"
    );
    // Both remedies, unlike the raw selector, are executable as printed.
    let redo_note = sb.mind(&as_args(&note_argv));
    assert!(
        redo_note.success,
        "the note's remedy must run clean: {note_argv:?}\n{}\n{}",
        redo_note.stdout, redo_note.stderr
    );
    let redo_err = sb.mind(&as_args(&err_argv));
    assert!(
        redo_err.success,
        "the error's remedy must run clean: {err_argv:?}\n{}\n{}",
        redo_err.stdout, redo_err.stderr
    );
}

/// A glob selector matching TWO sources, both with a pending hook: the error
/// must not synthesize a single "re-run unattended with: mind hooks run
/// <target> ..." command at all (there is no one target that covers both), but it must
/// still name both resolved identities so a reader knows what to re-run.
#[test]
fn hooks_run_glob_matching_several_sources_lists_names_not_one_command() {
    // spec: HOOK-106 HOOK-107
    let sb = Sandbox::new("remedy-glob-multi-a");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[hooks]]\n",
            "name = \"a-setup\"\n",
            "run = \"echo a\"\n",
            "event = \"install\"\n",
        ),
    );
    let src_b = sb.base.join("remedy-glob-multi-b");
    init_source_repo(
        &src_b,
        concat!(
            "[[hooks]]\n",
            "name = \"b-setup\"\n",
            "run = \"echo b\"\n",
            "event = \"install\"\n",
        ),
    );
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld a: {}\n{}", r.stdout, r.stderr);
    let r = sb.mind(&["meld", src_b.to_string_lossy().as_ref(), "--register-only"]);
    assert!(r.success, "meld b: {}\n{}", r.stdout, r.stderr);

    let identity_a = format!(
        "local/{}/remedy-glob-multi-a",
        sb.base.file_name().unwrap().to_string_lossy()
    );
    let identity_b = format!(
        "local/{}/remedy-glob-multi-b",
        sb.base.file_name().unwrap().to_string_lossy()
    );

    let r = sb.mind(&["hooks", "run", "--event", "install", "*"]);
    assert!(!r.success, "must fail: {}\n{}", r.stdout, r.stderr);
    assert!(
        r.stderr.contains(&identity_a) && r.stderr.contains(&identity_b),
        "the error must name every resolved source that had a pending hook: {}",
        r.stderr
    );
    assert!(
        !r.stderr.contains("mind hooks run * --event"),
        "the error must never echo the raw '*' selector back into a \
         command-shaped string: {}",
        r.stderr
    );
    assert!(
        !r.stderr.contains(&format!(
            "mind hooks run {identity_a} --event install \
             --accept-hooks=install"
        )) && !r.stderr.contains(&format!(
            "mind hooks run {identity_b} --event install \
             --accept-hooks=install"
        )),
        "with two sources contributing, neither alone is the whole remedy, so \
         the error must not synthesize a single command naming just one: {}",
        r.stderr
    );
}
