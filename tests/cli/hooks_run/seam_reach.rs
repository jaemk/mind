use super::*;

// ---------------------------------------------------------------------------
// HOOK-109: the branches the seam makes reachable, and its blast radius.
// ---------------------------------------------------------------------------

/// The `HookAct::Abort` arm of `run_source_hooks`: a REQUIRED source hook the
/// user aborts is `HookAborted`, a non-zero exit, and stops the batch. Before
/// `MIND_TTY` existed this whole arm was unreachable from a test.
#[test]
fn hooks_run_interactive_abort_of_a_required_hook_stops_the_run() {
    // spec: HOOK-109 HOOK-100
    let sb = Sandbox::new("tty-abort");
    sb.write_and_commit(
        "mind.toml",
        &format!(
            concat!(
                "[[hooks]]\n",
                "name = \"first\"\n",
                "run = \"{}\"\n",
                "event = \"install\"\n",
                "\n",
                "[[hooks]]\n",
                "name = \"second\"\n",
                "run = \"{}\"\n",
                "event = \"install\"\n",
            ),
            sb.touch("abort-first.sentinel"),
            sb.touch("abort-second.sentinel"),
        ),
    );
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);

    // Skip the first hook, abort at the second.
    let (r, timed_out) = sb.mind_env_stdin_bounded(
        &["hooks", "run", "--event", "install", "--force", "tty-abort"],
        &[("MIND_TTY", "1")],
        "n\na\n",
        60,
    );
    assert!(
        !timed_out,
        "the run must terminate: {}\n{}",
        r.stdout, r.stderr
    );
    assert!(
        !r.success,
        "an aborted required hook is a non-zero exit: {}\n{}",
        r.stdout, r.stderr
    );
    assert_eq!(r.code, Some(1), "a MindError exits 1: {}", r.stderr);
    assert!(
        r.stderr.contains("second"),
        "the error must name the aborted hook: {}",
        r.stderr
    );
    assert!(
        !r.stderr.contains("want of consent"),
        "an abort is an active choice, not a consent failure: {}",
        r.stderr
    );
    assert!(
        !sb.sentinel("abort-first.sentinel").exists()
            && !sb.sentinel("abort-second.sentinel").exists(),
        "neither hook may run: {}",
        r.stdout
    );

    // The skip recorded before the abort must survive: `run_source_hooks`
    // saves a dirty registry on its way out of the abort arm.
    let registry = std::fs::read_to_string(sb.mind_home.join("sources.json"))
        .expect("sources.json must exist");
    assert!(
        registry.contains("abort-first.sentinel"),
        "the pre-abort skip must be persisted: {registry}"
    );
}

/// An OPTIONAL source hook prompts two-way (HOOK-52), so the abort reply has no
/// meaning there: `a` is an unrecognized answer, rejected and asked again
/// (CLI-257), never an abort. The `n` that follows skips. The run stays exit 0.
#[test]
fn hooks_run_interactive_optional_hook_never_aborts() {
    // spec: HOOK-109 HOOK-100 CLI-257
    let sb = Sandbox::new("tty-optional");
    sb.write_and_commit(
        "mind.toml",
        &format!(
            concat!(
                "[[hooks]]\n",
                "name = \"maybe\"\n",
                "run = \"{}\"\n",
                "event = \"install\"\n",
                "optional = true\n",
            ),
            sb.touch("optional-ran.sentinel")
        ),
    );
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);

    let (r, timed_out) = sb.mind_env_stdin_bounded(
        &[
            "hooks",
            "run",
            "--event",
            "install",
            "--force",
            "tty-optional",
        ],
        &[("MIND_TTY", "1")],
        "a\nn\n",
        60,
    );
    assert!(
        !timed_out,
        "the run must terminate: {}\n{}",
        r.stdout, r.stderr
    );
    assert!(
        r.stdout.contains("Run this optional hook?"),
        "an optional hook must take the two-way prompt: {}",
        r.stdout
    );
    assert!(
        r.stdout.contains("please answer y or n"),
        "`a` must be rejected and asked again: {}",
        r.stdout
    );
    assert!(
        r.success,
        "an optional hook can never abort the run: {}\n{}",
        r.stdout, r.stderr
    );
    assert!(
        !sb.sentinel("optional-ran.sentinel").exists(),
        "the `n` after the rejected reply must skip the hook: {}",
        r.stdout
    );
}

/// The bounded-input case the `mind_env_stdin` harness cannot express: two
/// hooks prompt, one reply is scripted. The second prompt reads EOF, which
/// takes the prompt's default, run (CLI-258), so the run terminates instead of
/// blocking on a reply that never comes.
#[test]
fn hooks_run_prompts_outnumbering_replies_terminate_on_eof() {
    // spec: HOOK-109 HOOK-100 CLI-258
    let sb = Sandbox::new("tty-short-input");
    sb.write_and_commit(
        "mind.toml",
        &format!(
            concat!(
                "[[hooks]]\n",
                "name = \"first\"\n",
                "run = \"{}\"\n",
                "event = \"install\"\n",
                "\n",
                "[[hooks]]\n",
                "name = \"second\"\n",
                "run = \"{}\"\n",
                "event = \"install\"\n",
            ),
            sb.touch("short-first.sentinel"),
            sb.touch("short-second.sentinel"),
        ),
    );
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);

    let (r, timed_out) = sb.mind_env_stdin_bounded(
        &[
            "hooks",
            "run",
            "--event",
            "install",
            "--force",
            "tty-short-input",
        ],
        &[("MIND_TTY", "1")],
        "n\n",
        60,
    );
    assert!(
        !timed_out,
        "a prompt with no reply left must resolve at EOF, not block: {}\n{}",
        r.stdout, r.stderr
    );
    assert!(
        r.success,
        "an EOF default is not an abort and not a consent failure: {}\n{}",
        r.stdout, r.stderr
    );
    assert!(
        !sb.sentinel("short-first.sentinel").exists(),
        "the answered hook must be skipped: {}",
        r.stdout
    );
    assert!(
        sb.sentinel("short-second.sentinel").exists(),
        "the unanswered hook takes the default, run: {}",
        r.stdout
    );
}

/// `MIND_TTY` set to the empty string is "not a terminal". A naive
/// implementation reading the variable as `var().ok().filter(non-empty)` would
/// fall through to `is_terminal()` instead; `var_os` returns `Some("")` here,
/// so the override applies and the non-TTY skip stands.
#[test]
fn empty_mind_tty_is_not_a_terminal_end_to_end() {
    // spec: HOOK-109
    let sb = Sandbox::new("tty-empty");
    sb.write_and_commit(
        "mind.toml",
        &format!(
            concat!(
                "[[hooks]]\n",
                "name = \"setup\"\n",
                "run = \"{}\"\n",
                "event = \"install\"\n",
            ),
            sb.touch("empty-tty.sentinel")
        ),
    );
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);

    let (r, timed_out) = sb.mind_env_stdin_bounded(
        &["hooks", "run", "--event", "install", "--force", "tty-empty"],
        &[("MIND_TTY", "")],
        "y\n",
        60,
    );
    assert!(!timed_out, "must terminate: {}\n{}", r.stdout, r.stderr);
    assert!(
        r.stdout.contains("not a terminal"),
        "an empty MIND_TTY must keep the non-TTY skip: {}",
        r.stdout
    );
    assert!(!r.success, "still a HOOK-107 error: {}", r.stdout);
    assert!(
        !sb.sentinel("empty-tty.sentinel").exists(),
        "the waiting reply must not be read: {}",
        r.stdout
    );
}

/// With `MIND_TTY` UNSET the seam is invisible: the answer comes from
/// `stdin().is_terminal()`, and a pipe is not a terminal, so a run with a real
/// reply waiting behaves exactly as the pre-seam binary did. This is the
/// control for every other test in the file, which relies on the unset default.
#[test]
fn unset_mind_tty_leaves_a_piped_stdin_non_interactive() {
    // spec: HOOK-109 HOOK-22
    let sb = Sandbox::new("tty-unset");
    sb.write_and_commit(
        "mind.toml",
        &format!(
            concat!(
                "[[hooks]]\n",
                "name = \"setup\"\n",
                "run = \"{}\"\n",
                "event = \"install\"\n",
            ),
            sb.touch("unset-tty.sentinel")
        ),
    );
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);

    let (piped, timed_out) = sb.mind_env_stdin_bounded(
        &["hooks", "run", "--event", "install", "--force", "tty-unset"],
        &[],
        "y\n",
        60,
    );
    assert!(
        !timed_out,
        "must terminate: {}\n{}",
        piped.stdout, piped.stderr
    );
    assert!(
        piped.stdout.contains("not a terminal"),
        "a pipe is not a terminal when MIND_TTY is unset: {}",
        piped.stdout
    );
    assert!(
        !sb.sentinel("unset-tty.sentinel").exists(),
        "the reply on the pipe must not be read as consent: {}",
        piped.stdout
    );

    // Byte-for-byte the same as the /dev/null stdin path the rest of the suite
    // uses, so the seam changed nothing when the variable is absent.
    let null = sb.mind(&["hooks", "run", "--event", "install", "--force", "tty-unset"]);
    assert_eq!(
        null.stdout, piped.stdout,
        "an unset MIND_TTY must produce identical output on a pipe and on \
         /dev/null"
    );
    assert_eq!(null.code, piped.code, "and the same exit code");
}

/// `MIND_TTY` is process-wide, so it turns on the prompt paths of every other
/// verb too. The CLI-23 post-meld install prompt is the widest of them: it must
/// become reachable and correct, not reachable and broken. Both arms are
/// exercised -- an explicit `n` declines (and installs nothing), EOF takes the
/// default and installs (CLI-258) -- and neither may hang.
#[test]
fn mind_tty_makes_other_verbs_prompts_reachable_and_correct() {
    // spec: HOOK-109 CLI-23 CLI-258
    let sb = Sandbox::new("tty-other-verb");
    sb.write_and_commit(
        "skills/widget/SKILL.md",
        "---\ndescription: widget\n---\n# widget\n",
    );

    // `n` at the prompt declines: nothing is installed, and the run ends.
    let (r, timed_out) = sb.mind_env_stdin_bounded(
        &["meld", &sb.source_spec()],
        &[("MIND_TTY", "1")],
        "n\n",
        60,
    );
    assert!(
        !timed_out,
        "an EOF at another verb's prompt must not hang: {}\n{}",
        r.stdout, r.stderr
    );
    assert!(r.success, "meld: {}\n{}", r.stdout, r.stderr);
    assert!(
        r.stdout.contains("install these"),
        "MIND_TTY must make the CLI-23 prompt reachable: {}",
        r.stdout
    );
    assert!(
        !sb.claude_home.join("skills/widget").exists(),
        "an `n` reply must decline, not install: {}",
        r.stdout
    );

    // And EOF takes the default, yes, so the prompt is not merely printed.
    let (r, timed_out) =
        sb.mind_env_stdin_bounded(&["meld", &sb.source_spec()], &[("MIND_TTY", "1")], "", 60);
    assert!(!timed_out, "must terminate: {}\n{}", r.stdout, r.stderr);
    assert!(r.success, "learn: {}\n{}", r.stdout, r.stderr);
    assert!(
        sb.claude_home.join("skills/widget").exists(),
        "the item must install: {}",
        r.stdout
    );
}
