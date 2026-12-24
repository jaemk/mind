//! Output that cannot be written (a full disk), CLI-294. `/dev/full` takes
//! nothing and fails each write with "no space left on device"; only Linux has
//! it.
#![cfg(target_os = "linux")]

use super::*;

/// `mind <args>` in `sb` with stdout on a full disk: the exit code and stderr.
fn on_full_disk(sb: &Sandbox, args: &[&str]) -> (Option<i32>, String) {
    let full = std::fs::OpenOptions::new()
        .write(true)
        .open("/dev/full")
        .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_mind"))
        .args(args)
        .env("MIND_HOME", &sb.mind_home)
        .env("CLAUDE_HOME", &sb.claude_home)
        .stdin(Stdio::null())
        .stdout(full)
        .output()
        .expect("run mind");
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn a_report_that_cannot_be_written_is_an_error() {
    // spec: CLI-294
    let sb = Sandbox::new();
    assert!(sb.mind(&["meld", &sb.source_spec(), "--yes"]).success);
    for args in [
        &["recall"][..],
        &["recall", "--json"],
        &["dump"],
        &["completions", "bash"],
        &[],
    ] {
        let (code, stderr) = on_full_disk(&sb, args);
        assert_eq!(code, Some(1), "{args:?}: {stderr}");
        assert!(!stderr.contains("panicked"), "{args:?}: {stderr}");
        assert_eq!(
            stderr.matches("error: ").count(),
            1,
            "{args:?} reports it once: {stderr}"
        );
        assert!(stderr.contains("<stdout>"), "{args:?}: {stderr}");
    }
}

#[test]
fn a_change_is_carried_through_when_its_output_cannot_be_written() {
    // spec: CLI-294
    for json in [false, true] {
        let sb = Sandbox::new();
        let spec = sb.source_spec();
        assert!(sb.mind(&["meld", &spec, "--register-only"]).success);
        let mut args = vec!["learn", "review"];
        if json {
            args.push("--json");
        }
        let (code, stderr) = on_full_disk(&sb, &args);
        assert_eq!(code, Some(1), "json: {json}: {stderr}");
        assert!(sb.claude_home.join("skills/review/SKILL.md").is_file());
        assert_eq!(installed_keys(&sb), ["skill:review"]);
    }
}

#[test]
fn an_error_keeps_its_own_exit_code_and_message() {
    // spec: CLI-294
    let sb = Sandbox::new();
    let (code, stderr) = on_full_disk(&sb, &["forget", "nothing-here"]);
    assert_eq!(code, Some(1), "{stderr}");
    assert!(stderr.contains("nothing-here"), "{stderr}");
}
