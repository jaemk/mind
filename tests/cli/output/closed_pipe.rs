//! Output whose reader is gone (`mind recall | head -1`), CLI-287.

use super::*;

/// The write end of a pipe nothing reads.
fn closed_pipe() -> Stdio {
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    Stdio::from(writer)
}

/// `mind <args>` in `sb`, with stdout, or else stderr, a closed pipe. Returns
/// the exit code and what the other stream got.
fn with_closed(sb: &Sandbox, args: &[&str], stdout: bool) -> (Option<i32>, String) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_mind"));
    cmd.args(args)
        .env("MIND_HOME", &sb.mind_home)
        .env("CLAUDE_HOME", &sb.claude_home)
        .stdin(Stdio::null());
    if stdout {
        cmd.stdout(closed_pipe()).stderr(Stdio::piped());
    } else {
        cmd.stdout(Stdio::piped()).stderr(closed_pipe());
    }
    let out = cmd.output().expect("run mind");
    let other = if stdout { &out.stderr } else { &out.stdout };
    (
        out.status.code(),
        String::from_utf8_lossy(other).into_owned(),
    )
}

#[test]
fn a_closed_stdout_ends_a_report_quietly() {
    // spec: CLI-287
    let sb = Sandbox::new();
    assert!(sb.mind(&["meld", &sb.source_spec(), "--yes"]).success);
    for args in [
        &["completions", "bash"][..],
        &["man"],
        &["recall"],
        &["recall", "--json"],
        &["probe", "--no-tui"],
        &["introspect"],
        &["config", "show"],
        &["dump"],
        &[],
    ] {
        let (code, stderr) = with_closed(&sb, args, true);
        assert_eq!(code, Some(0), "{args:?}: {stderr}");
        assert!(!stderr.contains("panicked"), "{args:?}: {stderr}");
        assert!(!stderr.contains("Broken pipe"), "{args:?}: {stderr}");
    }
}

#[test]
fn a_closed_stream_does_not_stop_a_change() {
    // spec: CLI-287
    for stdout in [true, false] {
        let sb = Sandbox::new();
        let spec = sb.source_spec();
        assert!(sb.mind(&["meld", &spec, "--register-only"]).success);
        let (code, other) = with_closed(&sb, &["learn", "review"], stdout);
        assert_eq!(code, Some(0), "stdout closed: {stdout}: {other}");
        assert!(sb.claude_home.join("skills/review/SKILL.md").is_file());
        assert_eq!(installed_keys(&sb), ["skill:review"]);
    }
}

#[test]
fn a_closed_stderr_keeps_the_exit_code_of_an_error() {
    // spec: CLI-287
    let sb = Sandbox::new();
    let (code, stdout) = with_closed(&sb, &["forget", "nothing-here"], false);
    assert_eq!(code, Some(1), "{stdout}");
}
