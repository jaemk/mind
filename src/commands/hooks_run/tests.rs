#![cfg(test)]

use super::*;

/// A `--since` date or time is refused when a field is out of range, not
/// only when its shape is wrong.
// spec: CLI-254
#[test]
fn since_refuses_out_of_range_fields() {
    for good in [
        "2026-10-28",
        "2026-10-28T14:00",
        "2026-10-28T23:59:59Z",
        "2026-01-01T00:00:00",
    ] {
        assert!(since_cutoff(good).is_ok(), "{good}");
    }
    for bad in [
        "2026-13-01",
        "2026-00-10",
        "2026-10-32",
        "2026-10-00",
        "2026-10-28T24:00",
        "2026-10-28T14:60",
        "2026-10-28T14:00:60",
        "2026-10-28T14",
    ] {
        assert!(since_cutoff(bad).is_err(), "{bad}");
    }
}

/// Every outcome, `interrupted` included, pads to the same width, so the
/// event column lines up across `hooks history` lines.
// spec: HOOK-167
#[test]
fn history_lines_align_for_every_outcome() {
    let rec = |outcome| HookRecord {
        at: "2026-10-28T14:03:09Z".into(),
        run: "r".into(),
        verb: "meld".into(),
        event: "install".into(),
        label: "setup".into(),
        source: "local/a/b".into(),
        item: None,
        command: "true".into(),
        replaced: Vec::new(),
        commit: None,
        outcome,
        exit_code: None,
        signal: None,
        duration_ms: None,
        error: None,
        log: None,
    };
    let columns: Vec<usize> = [
        Outcome::Ok,
        Outcome::Failed,
        Outcome::Skipped,
        Outcome::Declined,
        Outcome::Aborted,
        Outcome::Interrupted,
    ]
    .into_iter()
    .map(|o| history_line(&rec(o)).find("install").unwrap())
    .collect();
    assert!(columns.windows(2).all(|w| w[0] == w[1]), "{columns:?}");
}

/// The HOOK-107 predicate, one axis at a time. Each of the three clauses
/// has to be able to veto on its own, or the error fires on a run that
/// either had nothing to do or actually did something.
// spec: HOOK-107 HOOK-108
#[test]
fn nothing_could_consent_needs_work_no_runs_and_a_consent_failure() {
    let t = |existed, ran, skipped_for_consent| {
        HookTally {
            existed,
            ran,
            skipped_for_consent,
        }
        .nothing_could_consent()
    };
    // The one true case: there was work, none of it ran, consent failed.
    assert!(t(1, 0, 1));
    assert!(t(5, 0, 5));
    // Nothing existed: a run with nothing to do is never an error, even if
    // the other counters were somehow non-zero.
    assert!(!t(0, 0, 0));
    assert!(!t(0, 0, 1));
    // Something ran: partial progress is not "the run did nothing".
    assert!(!t(2, 1, 1));
    // Nothing was skipped for want of consent: an interactive decline (or
    // an already-satisfied run) leaves this at zero and stays exit 0.
    assert!(!t(1, 0, 0));
}

/// `offered` records HOOKS, not calls: a single call for an item with three
/// hooks contributes three, and repeated calls accumulate across the items
/// an item glob matched (CLI-194).
// spec: HOOK-108
#[test]
fn offered_accumulates_hook_counts_across_items() {
    let mut tally = HookTally::default();
    tally.offered(3, true);
    tally.offered(2, true);
    assert_eq!(
        tally,
        HookTally {
            existed: 5,
            ran: 5,
            skipped_for_consent: 0,
        }
    );
    assert!(!tally.nothing_could_consent());
}

/// A zero-hook offer moves nothing. The callers guard `hooks.is_empty()`
/// before calling, so this pins that the guard is belt-and-braces rather
/// than the only thing keeping an empty batch out of the accounting.
// spec: HOOK-108
#[test]
fn offered_zero_hooks_is_a_no_op() {
    let mut tally = HookTally::default();
    tally.offered(0, true);
    tally.offered(0, false);
    assert_eq!(tally, HookTally::default());
    assert!(!tally.nothing_could_consent());
}

/// The bypass arm of `offered` short-circuits ahead of the TTY test, so it
/// predicts "ran" without consulting the environment at all. That is what
/// makes `--accept-hooks` unable to produce a
/// `HooksNotRun` no matter how the process was launched.
// spec: HOOK-108 HOOK-83
#[test]
fn offered_under_the_bypass_predicts_ran_regardless_of_environment() {
    let mut tally = HookTally::default();
    tally.offered(4, true);
    assert_eq!(tally.ran, 4);
    assert_eq!(tally.skipped_for_consent, 0);
    assert!(!tally.nothing_could_consent());
}

/// The event labels are the literal `--event` values (CLI-195), because the
/// HOOK-106 remedy interpolates one straight into the command it tells the
/// user to run. A label that is not a valid flag value would print a
/// command that fails to parse.
// spec: HOOK-106 CLI-195
#[test]
fn event_label_matches_the_cli_event_values() {
    assert_eq!(event_label(HookEventArg::Install), "install");
    assert_eq!(event_label(HookEventArg::Uninstall), "uninstall");
    assert_eq!(event_label(HookEventArg::Build), "build");
    for arg in [
        HookEventArg::Install,
        HookEventArg::Uninstall,
        HookEventArg::Build,
    ] {
        let label = event_label(arg);
        assert!(
            !label.is_empty() && label.chars().all(|c| c.is_ascii_lowercase()),
            "{label:?} must be a bare lowercase flag value"
        );
    }
}

/// HOOK-106 (P1 injection): the source skip NOTE's runnable command must
/// shell-quote the resolved identity, exactly as the `HooksNotRun` error's
/// remedy does. A source name is not restricted against shell metacharacters
/// (`validate_prefix`/`is_safe_manifest_path` allow them), and the note
/// interpolates it into a "copy this and run it" `mind hooks run <id> ...`
/// command. On the UNFIXED note (`'mind hooks run {source_name} ...'`, framed
/// in single quotes with the raw name inside) an identity carrying a single
/// quote breaks out of the frame; this pins that it no longer can.
// spec: HOOK-106
#[test]
fn source_skip_note_shell_quotes_the_identity_in_the_runnable_command() {
    let evil = "x'; touch /tmp/mind-skip-note-pwned; echo '";
    let note = source_skip_note("install", "setup", evil);
    // The runnable command carries the shell-quoted identity, never the bare
    // injected text spliced straight into the command.
    assert!(
        note.contains(&crate::sanitize::shell_quote(evil)),
        "the note's command must carry the shell-quoted identity: {note}"
    );
    assert!(
        !note.contains("mind hooks run x'; touch"),
        "the note must never splice the raw identity into the command: {note}"
    );
}

/// HOOK-106 (P1 injection), proved by execution rather than string match:
/// extract the `mind hooks run ...` command the note prints and run it
/// through a real `sh -c`. The injected `touch` must never fire, and the
/// shell must see the identity back as a single literal argument. This is
/// the note-side counterpart of `error::tests::
/// shell_quote_round_trips_a_malicious_identity_through_a_real_shell`.
// spec: HOOK-106
#[test]
fn source_skip_note_command_is_inert_when_pasted_into_a_real_shell() {
    use std::process::Command;
    if Command::new("sh").arg("-c").arg("true").status().is_err() {
        // No `sh` on PATH (mirrors evolve.rs's skip): nothing to prove.
        return;
    }
    let sentinel = std::path::Path::new("/tmp/mind-skip-note-rt-pwned");
    let _ = std::fs::remove_file(sentinel);
    // No balancing quote in the payload, so on the UNFIXED note (bare
    // identity spliced into the command) the `;` terminates `mind hooks run`
    // and `touch` fires -- making the sentinel check below load-bearing, not
    // merely the stdout comparison.
    let evil = "x; touch /tmp/mind-skip-note-rt-pwned; echo hi";
    let note = source_skip_note("install", "setup", evil);

    // Pull out the runnable command from its own indented line (no
    // surrounding shell-quote character, HOOK-106 Fix 2).
    let lead = "re-run unattended with:\n";
    let start = note.find(lead).expect("note has a runnable command") + lead.len();
    let command = note[start..].lines().next().unwrap().trim();
    assert!(
        command.starts_with("mind hooks run "),
        "extracted command must be the mind invocation: {command:?}"
    );

    // Replace the `mind` binary name with `printf '%s\n'` so the arguments
    // the shell would hand `mind` are instead echoed: an injection would run
    // `touch` (and drop the sentinel) rather than being passed as data.
    let probe = command.replacen("mind hooks run", "printf '%s\\n'", 1);
    let out = Command::new("sh")
        .arg("-c")
        .arg(&probe)
        .output()
        .expect("sh -c must run");
    assert!(
        !sentinel.exists(),
        "the injected 'touch' must not have executed via the note's command: {probe:?}"
    );
    let _ = std::fs::remove_file(sentinel);
    // The identity must survive as one literal argument, unexecuted.
    assert!(
        String::from_utf8_lossy(&out.stdout).contains(evil),
        "the shell must see the identity back literally, proving the quote \
             was not interpreted: stdout {:?}",
        String::from_utf8_lossy(&out.stdout)
    );
}

/// HOOK-106 Fix 2: pasting the WHOLE framed remedy -- the "re-run
/// unattended with:" line and the indented command line beneath it, frame
/// included -- into a real shell must not execute an embedded `$(...)`
/// command substitution. On the OLD double-quote presentation frame
/// (`re-run with "mind hooks run '...' ..."`), copying the surrounding `"`
/// characters along with the already-single-quoted identity re-exposed
/// `$`/backtick inside it, because a double-quoted context keeps `$` and a
/// backtick special even around an inner single-quoted segment. The new
/// frame carries no shell-quote character at all, so a verbatim paste of
/// the frame is inert regardless of what a reader includes.
// spec: HOOK-106
#[test]
fn source_skip_note_whole_framed_remedy_is_inert_when_pasted_with_the_frame() {
    use std::process::Command;
    if Command::new("sh").arg("-c").arg("true").status().is_err() {
        return;
    }
    let sentinel = std::path::Path::new("/tmp/mind-skip-note-whole-frame-pwned");
    let _ = std::fs::remove_file(sentinel);
    let evil = "$(touch /tmp/mind-skip-note-whole-frame-pwned)`touch /tmp/mind-skip-note-whole-frame-pwned`";
    let note = source_skip_note("install", "setup", evil);

    // Take the remedy exactly as a reader would copy it: from "re-run
    // unattended with:" through the end of the note, frame and all.
    let lead_at = note
        .find("re-run unattended with:")
        .expect("note has a remedy frame");
    let framed_remedy = &note[lead_at..];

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
