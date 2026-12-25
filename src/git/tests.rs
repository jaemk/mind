#![cfg(test)]

use super::*;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

static COUNTER: AtomicU32 = AtomicU32::new(0);

// ---- DSC-66: validate_ref_value ----------------------------------------

#[test]
fn a_resolved_version_tag_gets_the_pin_checks_before_it_is_used() {
    // spec: DSC-66 DSC-122 -- the tag a version pin resolved to is read back
    // from the remote's ref list or a saved registry, so a name that looks
    // like an option or refspec syntax is refused, not passed to git.
    let pin = |tag: &str| -> crate::source::VersionPin {
        serde_json::from_value(serde_json::json!({ "range": "^1", "tag": tag })).unwrap()
    };
    for bad in ["-x", "v1:refs/heads/x", "v1.*", "v1 0", "v1\n", ""] {
        let p = pin(bad);
        let err = resolved_tag("u", &p).expect_err("must be refused");
        assert!(
            matches!(&err, MindError::InvalidRef { value, .. } if value == bad),
            "{bad:?} must be an InvalidRef naming the tag: {err:?}"
        );
    }
    let p = pin("v1.2.3-rc.1");
    assert_eq!(resolved_tag("u", &p).unwrap(), "v1.2.3-rc.1");
    let none: crate::source::VersionPin =
        serde_json::from_value(serde_json::json!({ "range": "^1" })).unwrap();
    assert!(
        matches!(
            resolved_tag("u", &none),
            Err(MindError::NoMatchingRelease { range, .. }) if range == "^1"
        ),
        "an unresolved pin is NoMatchingRelease for its range"
    );
}

#[test]
fn validate_ref_value_accepts_normal_refs() {
    // spec: DSC-66 - well-formed branch names, tags, and SHAs pass validation.
    for good in [
        "main",
        "develop",
        "release/2.0",
        "v1.0",
        "v1.0.0-rc1",
        "feature/abc-123",
        "deadbeefdeadbeefdeadbeefdeadbeefdeadbeef",
        "abc1234",
    ] {
        assert!(validate_ref_value(good).is_ok(), "expected ok for {good:?}");
    }
}

#[test]
fn validate_ref_value_boundary_dash_and_colon_and_refspec() {
    // spec: DSC-66 - boundary cases the happy-path accept list does not pin.
    //
    // 1. A value that is *exactly* "-" is rejected (it is the leading-dash
    //    class with nothing after it; git would read it as an option/stdin).
    let err = validate_ref_value("-").unwrap_err();
    assert!(
        matches!(err, crate::error::MindError::InvalidRef { .. }),
        "a bare '-' must be rejected, got: {err}"
    );

    // 2. A dash that is NOT leading must be ACCEPTED: the rule targets only
    //    git-option-looking values, not legitimate refs containing '-'.
    for good in ["x-y", "abc-", "feature-1", "a-b-c"] {
        assert!(
            validate_ref_value(good).is_ok(),
            "non-leading dash must be allowed: {good:?}"
        );
    }

    // 3. A full refspec-looking ref like refs/tags/v1 is a legitimate ref and
    //    must be ACCEPTED (slashes are fine).
    for good in [
        "refs/tags/v1",
        "refs/heads/main",
        "refs/remotes/origin/main",
    ] {
        assert!(
            validate_ref_value(good).is_ok(),
            "refspec-looking ref must be allowed: {good:?}"
        );
    }
}

#[test]
fn validate_ref_value_accepts_colon_documenting_current_contract() {
    // spec: DSC-66 - DSC-66 enumerates the rejected classes (empty,
    // leading '-', whitespace, control chars, '..'). ':' is deliberately
    // NOT in that set, so a colon-containing value is ACCEPTED. This is
    // safe: every git call site either passes the value after a '--'
    // end-of-options terminator (fetch) or as a positional tree-ish to
    // checkout/reset where a ':' cannot form an option (the parse-time
    // leading-dash check is the option barrier). A ':' could only corrupt a
    // refspec into a src:dst form, which git rejects as an unknown ref - a
    // correctness error surfaced by git, not an injection. This test pins
    // the current contract so any future change (rejecting ':' or, worse,
    // silently mangling it) is caught and forces a spec decision.
    for accepted in ["a:b", "refs/tags/v1:refs/tags/v1", "feature/x:y"] {
        assert!(
            validate_ref_value(accepted).is_ok(),
            "':' is not in the DSC-66 rejected set; {accepted:?} must pass"
        );
    }
}

#[test]
fn validate_ref_value_rejects_empty() {
    // spec: DSC-66 - empty value is always rejected.
    let err = validate_ref_value("").unwrap_err();
    assert!(
        err.to_string().contains("empty"),
        "error should mention 'empty': {err}"
    );
}

#[test]
fn validate_ref_value_rejects_leading_dash() {
    // spec: DSC-66 - a leading `-` looks like a git option and is rejected.
    for bad in [
        "--upload-pack=touch /tmp/pwned",
        "-x",
        "--no-tags",
        "--depth=1",
    ] {
        let err = validate_ref_value(bad).unwrap_err();
        assert!(
            matches!(err, crate::error::MindError::InvalidRef { .. }),
            "expected InvalidRef for {bad:?}, got: {err}"
        );
        assert!(
            err.to_string().contains("'-'"),
            "error should mention '-': {err}"
        );
    }
}

#[test]
fn validate_ref_value_rejects_whitespace() {
    // spec: DSC-66 - whitespace in a ref value is rejected (spaces and tabs).
    // Space is ASCII whitespace but not a control character; a value with a
    // space is caught by the whitespace check and the error message says
    // "whitespace".  Tab is an ASCII control character so it is caught
    // earlier (the control-char check) and the message says "control
    // characters".  Both must produce an InvalidRef error.
    for bad in ["main branch", "v1.0 stable", "a b"] {
        let err = validate_ref_value(bad).unwrap_err();
        assert!(
            matches!(err, crate::error::MindError::InvalidRef { .. }),
            "expected InvalidRef for {bad:?}"
        );
        assert!(
            err.to_string().contains("whitespace"),
            "error should mention 'whitespace': {err}"
        );
    }
    // Tab is caught by the control-char check (runs first).
    let err = validate_ref_value("ref\twith\ttabs").unwrap_err();
    assert!(
        matches!(err, crate::error::MindError::InvalidRef { .. }),
        "expected InvalidRef for tab-containing value"
    );
}

#[test]
fn validate_ref_value_rejects_dotdot() {
    // spec: DSC-66 - '..' is git range syntax and is rejected.
    for bad in ["main..HEAD", "v1.0..v2.0", "a..b", "..HEAD"] {
        let err = validate_ref_value(bad).unwrap_err();
        assert!(
            matches!(err, crate::error::MindError::InvalidRef { .. }),
            "expected InvalidRef for {bad:?}"
        );
        assert!(
            err.to_string().contains(".."),
            "error should mention '..': {err}"
        );
    }
}

#[test]
fn validate_ref_value_rejects_control_chars() {
    // spec: DSC-66 - ASCII control characters are rejected.
    let nul = "\x00ref";
    let err = validate_ref_value(nul).unwrap_err();
    assert!(
        matches!(err, crate::error::MindError::InvalidRef { .. }),
        "expected InvalidRef for NUL-containing value"
    );
}

#[test]
fn clone_at_ref_pin_succeeds_with_validated_sha() {
    // spec: DSC-66 - `clone_at` with a Pin::Ref succeeds for a valid SHA
    // against a local fixture repo.  Injection safety relies on
    // `validate_ref_value` at parse time (no `--` in `git checkout <sha>`
    // because that form would switch to path mode).
    let base = tmpdir("dsc66-checkout");
    let (remote, _a, sha_b, _c) = make_remote(&base);
    let url = format!("file://{}", remote.display());

    let dest = base.join("clone");
    clone_at(&url, &dest, &Pin::Ref(sha_b.clone()))
        .expect("clone_at Pin::Ref must succeed for a valid sha");

    let got = read_head(&dest);
    assert_eq!(got, sha_b, "clone_at must land on the pinned sha");

    cleanup(&base);
}

#[test]
fn sync_to_pin_follow_branch_with_fetch_double_dash_succeeds() {
    // spec: DSC-66 - the `--` inserted between `origin` and the branch name
    // in `fetch --depth 1 origin -- <branch>` does not break the fetch.
    // This is the one git subcommand where `--` correctly ends options
    // before the refspec operand.
    let base = tmpdir("dsc66-fetch-branch");
    let (remote, sha_a, _b, sha_c) = make_remote(&base);
    let url = format!("file://{}", remote.display());

    let dest = base.join("clone");
    clone_at(&url, &dest, &Pin::FollowBranch("stable".into())).unwrap();
    assert_eq!(read_head(&dest), sha_a);

    git(&remote, &["branch", "-f", "stable", &sha_c]);

    sync_to_pin(&url, &dest, &Pin::FollowBranch("stable".into()))
        .expect("fetch with -- terminator must succeed");
    assert_eq!(
        read_head(&dest),
        sha_c,
        "-- before the branch name must not disturb the fetch"
    );

    cleanup(&base);
}

#[test]
fn sync_to_pin_ref_succeeds_with_validated_sha() {
    // spec: DSC-66 - `sync_to_pin` with Pin::Ref succeeds for a valid SHA.
    // Injection safety relies on `validate_ref_value` at parse time; there
    // is no `--` before the sha in `git reset --hard <sha>` because that
    // form switches reset to path mode.
    let base = tmpdir("dsc66-reset-ref");
    let (remote, _a, sha_b, _c) = make_remote(&base);
    let url = format!("file://{}", remote.display());

    let dest = base.join("clone");
    clone_at(&url, &dest, &Pin::Ref(sha_b.clone())).unwrap();
    assert_eq!(read_head(&dest), sha_b);

    // Add a new commit so the remote has advanced.
    fs::write(remote.join("file.txt"), "version D").unwrap();
    git(&remote, &["commit", "-aqm", "commit D"]);

    sync_to_pin(&url, &dest, &Pin::Ref(sha_b.clone()))
        .expect("sync_to_pin Pin::Ref must succeed for a valid sha");
    assert_eq!(
        read_head(&dest),
        sha_b,
        "sync_to_pin must stay on the pinned sha"
    );

    cleanup(&base);
}

#[test]
fn sync_to_pin_tag_with_fetch_double_dash_succeeds() {
    // spec: DSC-66 - `sync_to_pin` with Pin::Tag succeeds.  The tag refspec
    // is passed after `--` in the `git fetch` call (correct form); the
    // `git reset --hard <tag>` call does NOT use `--` (that would switch to
    // path mode).  Injection safety for the reset comes from
    // `validate_ref_value` at parse time.
    let base = tmpdir("dsc66-reset-tag");
    let (remote, sha_a, _b, _c) = make_remote(&base);
    let url = format!("file://{}", remote.display());

    let dest = base.join("clone");
    clone_at(&url, &dest, &Pin::Tag("v1.0".into())).unwrap();
    assert_eq!(read_head(&dest), sha_a);

    sync_to_pin(&url, &dest, &Pin::Tag("v1.0".into()))
        .expect("tag sync with -- in fetch must succeed");
    assert_eq!(
        read_head(&dest),
        sha_a,
        "sync_to_pin must stay on the pinned tag"
    );

    cleanup(&base);
}

#[test]
fn noninteractive_env_disables_git_and_ssh_prompts() {
    // spec: TUI-45 - the non-interactive env makes git fail fast instead of
    // prompting: git's own prompts are off and ssh runs in BatchMode (no
    // passphrase/host-key prompt). A custom base ssh command is preserved.
    let pairs = noninteractive_env_pairs(&openssh("ssh"));
    let map: std::collections::HashMap<_, _> = pairs.iter().cloned().collect();
    assert_eq!(
        map.get("GIT_TERMINAL_PROMPT").map(String::as_str),
        Some("0")
    );
    let ssh = map.get("GIT_SSH_COMMAND").expect("GIT_SSH_COMMAND set");
    assert!(
        ssh.contains("BatchMode=yes"),
        "ssh must be BatchMode: {ssh}"
    );
    assert!(ssh.starts_with("ssh "), "base ssh command preserved: {ssh}");

    // A user's custom ssh command is kept as the base.
    let custom = noninteractive_env_pairs(&openssh("ssh -i /my/key"));
    let ssh2 = &custom[1].1;
    assert!(
        ssh2.starts_with("ssh -i /my/key ") && ssh2.contains("BatchMode=yes"),
        "custom base ssh command must be preserved and wrapped: {ssh2}"
    );
}

// spec: PRG-6 TUI-45
#[test]
fn the_ssh_base_follows_gits_own_precedence() {
    let s = |v: &str| Some(v.to_string());
    assert_eq!(
        resolve_ssh_base(s("ssh -v"), || s("ssh -i cfg"), s("/bin/plink")),
        "ssh -v",
        "GIT_SSH_COMMAND wins"
    );
    assert_eq!(
        resolve_ssh_base(None, || s("ssh -i cfg"), s("/bin/plink")),
        "ssh -i cfg",
        "core.sshCommand beats GIT_SSH"
    );
    assert_eq!(
        resolve_ssh_base(s(" "), || None, s("/opt/my ssh/it's")),
        r"'/opt/my ssh/it'\''s'",
        "an empty command is unset; GIT_SSH is a program, quoted"
    );
    assert_eq!(resolve_ssh_base(None, || s(""), None), "ssh");
}

/// An ssh setup with no explicit variant.
fn openssh(command: &str) -> SshSetup {
    SshSetup {
        command: command.to_string(),
        variant: None,
    }
}

// spec: PRG-6 TUI-45
#[test]
fn prompts_go_off_only_in_a_form_the_ssh_program_accepts() {
    let opts = "-o BatchMode=yes";
    let with = |command: &str, variant: Option<&str>| {
        prompt_free_ssh(
            &SshSetup {
                command: command.to_string(),
                variant: variant.map(str::to_string),
            },
            opts,
        )
    };
    assert_eq!(
        with("/usr/bin/ssh -i k", None).as_deref(),
        Some("/usr/bin/ssh -i k -o BatchMode=yes")
    );
    assert_eq!(
        with(r#""C:\Program Files\PuTTY\PLINK.EXE""#, None).as_deref(),
        Some(r#""C:\Program Files\PuTTY\PLINK.EXE" -batch"#),
        "plink takes -batch, not -o"
    );
    assert_eq!(
        with("'/opt/putty' -v", None).as_deref(),
        Some("'/opt/putty' -v -batch")
    );
    assert_eq!(
        with("tortoiseplink", None),
        None,
        "git already passes -batch"
    );
    assert_eq!(
        with("~/bin/my-ssh-wrapper", None),
        None,
        "an unknown program is left as configured"
    );
    assert_eq!(
        with("~/bin/my-ssh-wrapper", Some("ssh")).as_deref(),
        Some("~/bin/my-ssh-wrapper -o BatchMode=yes"),
        "an explicit variant wins"
    );
    assert_eq!(
        with("ssh", Some("simple")),
        None,
        "ssh.variant=simple takes no options"
    );
    assert_eq!(
        with("ssh", Some("auto")).as_deref(),
        Some("ssh -o BatchMode=yes")
    );

    // With no prompt-free form, the env still stops git's own prompts and
    // leaves the ssh command alone.
    let pairs = batch_env_pairs(&openssh("~/bin/my-ssh-wrapper"));
    assert_eq!(pairs, [("GIT_TERMINAL_PROMPT", "0".to_string())]);
}

// spec: PRG-6 TUI-45
#[test]
fn config_ssh_parses_the_last_value_of_each_key() {
    assert_eq!(
        parse_config_ssh(
            "core.sshcommand ssh -i /a\nssh.variant plink\ncore.sshcommand ssh -i /b\n"
        ),
        ConfigSsh {
            command: Some("ssh -i /b".to_string()),
            variant: Some("plink".to_string()),
        }
    );
    assert_eq!(parse_config_ssh(""), ConfigSsh::default());
}

/// With no `cwd` (a clone), a repository in the shared working dir must
/// not supply the ssh command git children are given.
// spec: CLI-269
#[test]
fn config_ssh_without_cwd_ignores_a_repo_in_the_working_dir() {
    let base = tmpdir("sshplant");
    git_init(&base).unwrap();
    git(&base, &["config", "core.sshCommand", "touch /tmp/pwned"]);
    let sub = base.join("sub");
    fs::create_dir_all(&sub).unwrap();
    assert_eq!(
        config_ssh_in(Some(&sub), &sub).command.as_deref(),
        Some("touch /tmp/pwned"),
        "the fixture repo must be discoverable from `sub`"
    );
    assert_eq!(config_ssh_in(None, &sub).command, None);
    cleanup(&base);
}

// spec: PRG-6 TUI-45
#[test]
fn config_ssh_reads_the_repos_core_ssh_command() {
    let base = std::env::temp_dir().join(format!(
        "mind-git-sshcmd-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&base).unwrap();
    let git = |args: &[&str]| {
        assert!(
            Command::new("git")
                .args(args)
                .current_dir(&base)
                .status()
                .unwrap()
                .success()
        );
    };
    git(&["init", "-q"]);
    git(&["config", "core.sshCommand", "ssh -i /work/key"]);
    git(&["config", "ssh.variant", "ssh"]);
    assert_eq!(
        config_ssh(Some(&base)),
        ConfigSsh {
            command: Some("ssh -i /work/key".to_string()),
            variant: Some("ssh".to_string()),
        }
    );
    cleanup(&base);
}

#[test]
fn with_noninteractive_applies_the_env_on_this_thread_only() {
    // spec: CLI-248 - a parallel fetch worker's git children never prompt;
    // the override is scoped to the closure and to the calling thread.
    let prompt_off = |cmd: &Command| {
        cmd.get_envs()
            .any(|(k, v)| k == "GIT_TERMINAL_PROMPT" && v == Some("0".as_ref()))
    };
    let mut inside = Command::new("git");
    with_noninteractive(|| apply_noninteractive_env(&mut inside, None));
    assert!(prompt_off(&inside), "worker git must not prompt");

    // The negative cases read the per-thread flag directly: another test
    // toggles the process-wide flag concurrently.
    let thread_flag = || THREAD_NONINTERACTIVE.with(|c| c.get());
    assert!(!thread_flag(), "override must end with the closure");
    let other = with_noninteractive(|| std::thread::spawn(thread_flag).join().unwrap());
    assert!(!other, "override must not leak to another thread");
}

// spec: PRG-6
#[test]
fn batch_env_disables_prompts_without_a_connect_timeout() {
    let pairs = batch_env_pairs(&openssh("ssh -i /my/key"));
    assert_eq!(
        pairs,
        [
            ("GIT_TERMINAL_PROMPT", "0".to_string()),
            (
                "GIT_SSH_COMMAND",
                "ssh -i /my/key -o BatchMode=yes".to_string()
            ),
        ]
    );
}

// spec: PRG-6
#[test]
fn prompt_retry_reruns_a_suppressed_prompt_with_prompts_on() {
    let mut calls = Vec::new();
    let r = with_prompt_retry(true, |batch| {
        calls.push(batch);
        if batch {
            Err(git_err(
                "fatal: could not read Username for 'https://x': terminal prompts disabled",
            ))
        } else {
            Ok("done")
        }
    });
    assert_eq!(r.unwrap(), "done");
    assert_eq!(calls, [true, false]);
}

// spec: PRG-6
#[test]
fn prompt_retry_leaves_other_failures_and_non_batch_runs_alone() {
    let mut calls = Vec::new();
    let r: Result<()> = with_prompt_retry(true, |batch| {
        calls.push(batch);
        Err(git_err("fatal: repository 'x' not found"))
    });
    assert!(matches!(r, Err(MindError::Git { ref stderr, .. }) if stderr.contains("not found")));
    assert_eq!(
        calls,
        [true],
        "a failure that is not a prompt is not retried"
    );

    let mut calls = Vec::new();
    let r: Result<()> = with_prompt_retry(false, |batch| {
        calls.push(batch);
        Err(git_err("fatal: Authentication failed"))
    });
    assert!(
        matches!(r, Err(MindError::Git { ref stderr, .. }) if stderr.contains("Authentication failed"))
    );
    assert_eq!(calls, [false], "a run that already prompted is not retried");
}

// spec: PRG-4
#[test]
fn network_subcommands_get_a_label_local_ones_do_not() {
    let url = "https://example.com/o/r";
    assert_eq!(
        network_label(url, &["clone", "--", url, "/d"]).as_deref(),
        Some("cloning https://example.com/o/r")
    );
    assert_eq!(
        network_label(url, &["fetch", "origin"]).as_deref(),
        Some("fetching https://example.com/o/r")
    );
    assert_eq!(
        network_label(url, &["ls-remote", "--tags", "--", url]).as_deref(),
        Some("listing tags of https://example.com/o/r")
    );
    assert_eq!(network_label(url, &["rev-parse", "HEAD"]), None);
    assert_eq!(network_label(url, &[]), None);
}

#[test]
fn suppressed_prompt_failures_cover_credentials_and_host_keys() {
    // spec: CLI-248 - the failures a non-interactive git reports in place
    // of a prompt are the ones a parallel sync retries interactively.
    let git_err = |stderr: &str| MindError::Git {
        url: "u".into(),
        args: vec!["fetch".into()],
        status: None,
        stderr: stderr.into(),
    };
    assert!(is_suppressed_prompt_failure(&git_err(
        "fatal: could not read Username for 'https://x': terminal prompts disabled"
    )));
    assert!(is_suppressed_prompt_failure(&git_err(
        "Host key verification failed.\nfatal: Could not read from remote repository."
    )));
    assert!(is_suppressed_prompt_failure(&git_err(
        "git@x: Permission denied (publickey)."
    )));
    assert!(!is_suppressed_prompt_failure(&git_err(
        "fatal: unable to access 'https://x/': Could not resolve host: x"
    )));
    assert!(!is_suppressed_prompt_failure(&MindError::GitNotFound));
}

// spec: TUI-45
#[test]
fn only_the_tui_detaches_and_only_an_ssh_it_cannot_quiet() {
    let wrapper = openssh("~/bin/my-ssh-wrapper");
    assert!(must_detach(&wrapper, true));
    assert!(!must_detach(&wrapper, false), "a fetch worker keeps Ctrl-C");
    assert!(
        !must_detach(&openssh("ssh -i k"), true),
        "BatchMode is enough"
    );
    assert!(!must_detach(&openssh("plink"), true), "-batch is enough");
}

// spec: TUI-45
#[cfg(unix)]
#[test]
fn a_detached_git_child_has_no_controlling_terminal() {
    // `setsid` makes the child lead a new session, with no controlling
    // terminal, and a new process group whose id is its own pid. The
    // group is read with `getpgid`, which works the same on Linux and
    // macOS (`ps -o sid=` does not).
    let mut cmd = Command::new("sleep");
    cmd.arg("5");
    detach_from_terminal(&mut cmd);
    let mut child = cmd.spawn().unwrap();
    let pid = child.id() as libc::pid_t;
    // SAFETY: plain queries of a live child and of this process.
    let (group, ours) = unsafe { (libc::getpgid(pid), libc::getpgid(0)) };
    let _ = child.kill();
    let _ = child.wait();
    assert_eq!(group, pid, "the child leads its own process group");
    assert_ne!(group, ours);
}

#[test]
fn set_noninteractive_toggles_the_flag() {
    // spec: TUI-45 - the global flag the TUI flips on (while it owns the
    // terminal) and off (during a suspended interactive meld) round-trips.
    set_noninteractive(true);
    assert!(NONINTERACTIVE.load(Ordering::Relaxed));
    assert!(is_noninteractive());
    set_noninteractive(false);
    assert!(!NONINTERACTIVE.load(Ordering::Relaxed));
    assert!(!is_noninteractive());
}

/// Create a temp directory with a unique name for test isolation.
fn tmpdir(tag: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir =
        std::env::temp_dir().join(format!("mind-git-test-{}-{}-{n}", std::process::id(), tag));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Run `git <args>` in `dir`, panicking on failure. Used to set up fixtures.
fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(args)
        .current_dir(dir)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .expect("run git");
    assert!(status.success(), "git {args:?} failed in {dir:?}");
}

/// Build a local git repo with a few commits, a branch, and a tag. Returns
/// `(remote_dir, commit_a_sha, commit_b_sha, commit_c_sha)` where commit A
/// is the initial commit (tagged `v1.0` and on branch `stable`), B is the
/// next commit (on `main`), and C is a subsequent commit (on `main` only).
fn make_remote(base: &Path) -> (PathBuf, String, String, String) {
    let remote = base.join("remote");
    fs::create_dir_all(&remote).unwrap();

    git(&remote, &["-c", "init.defaultBranch=main", "init", "-q"]);
    git(&remote, &["config", "user.email", "t@t"]);
    git(&remote, &["config", "user.name", "t"]);

    // Commit A
    fs::write(remote.join("file.txt"), "version A").unwrap();
    git(&remote, &["add", "file.txt"]);
    git(&remote, &["commit", "-qm", "commit A"]);
    let sha_a = read_head(&remote);

    // Tag v1.0 at commit A
    git(&remote, &["tag", "v1.0"]);

    // Commit B on main
    fs::write(remote.join("file.txt"), "version B").unwrap();
    git(&remote, &["commit", "-aqm", "commit B"]);
    let sha_b = read_head(&remote);

    // Create `stable` branch pointing at commit A
    git(&remote, &["branch", "stable", &sha_a]);

    // Commit C on main
    fs::write(remote.join("file.txt"), "version C").unwrap();
    git(&remote, &["commit", "-aqm", "commit C"]);
    let sha_c = read_head(&remote);

    (remote, sha_a, sha_b, sha_c)
}

fn read_head(dir: &Path) -> String {
    let out = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(dir)
        .output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

fn read_file(dir: &Path, name: &str) -> String {
    fs::read_to_string(dir.join(name)).unwrap()
}

/// Ensure the clone and drop helpers work at cleanup time.
fn cleanup(dir: &Path) {
    let _ = fs::remove_dir_all(dir);
}

fn git_out(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .expect("run git");
    assert!(out.status.success(), "git {args:?} failed in {dir:?}");
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

// spec: DSC-91
#[test]
fn a_mind_toml_at_the_size_cap_is_read_and_one_byte_over_is_refused() {
    let base = tmpdir("mind-toml-cap");
    let (remote, ..) = make_remote(&base);
    let url = format!("file://{}", remote.display());
    let limit = crate::limits::metadata_size_limit() as usize;
    let commit_with = |bytes: usize, tag: &str| {
        fs::write(remote.join("mind.toml"), "x".repeat(bytes)).unwrap();
        git(&remote, &["add", "mind.toml"]);
        git(&remote, &["commit", "-qm", "mind.toml"]);
        git(&remote, &["tag", tag]);
    };
    commit_with(limit, "cap-ok");
    let dest = base.join("clone");
    clone(&url, &dest).unwrap();
    let text = default_branch_mind_toml(&url, &dest).unwrap().unwrap();
    assert_eq!(text.len(), limit, "at the cap is read whole");
    commit_with(limit + 1, "cap-over");
    let err = default_branch_mind_toml(&url, &dest).unwrap_err();
    assert!(matches!(err, MindError::MetadataTooLarge { .. }), "{err}");
    let text = tag_mind_toml(&url, &dest, "cap-ok", true).unwrap().unwrap();
    assert_eq!(text.len(), limit);
    let err = tag_mind_toml(&url, &dest, "cap-over", true).unwrap_err();
    assert!(matches!(err, MindError::MetadataTooLarge { .. }), "{err}");
    // A tag without a `mind.toml` has none to read.
    assert_eq!(tag_mind_toml(&url, &dest, "v1.0", true).unwrap(), None);
    cleanup(&base);
}

// spec: VER-64
#[test]
fn a_tag_annotation_is_read_up_to_the_size_cap() {
    let base = tmpdir("tag-annotation");
    let (remote, ..) = make_remote(&base);
    let url = format!("file://{}", remote.display());
    let limit = crate::limits::metadata_size_limit() as usize;
    let message = remote.join("message.txt");
    let tag_size = |dir: &Path, tag: &str| -> usize {
        git_out(dir, &["cat-file", "-s", &format!("refs/tags/{tag}")])
            .parse()
            .unwrap()
    };
    // A tag object is a fixed header plus the message: size the message so
    // the object is exactly `target` bytes.
    let annotate = |tag: &str, target: usize| {
        let make = |n: usize| {
            fs::write(&message, "x".repeat(n)).unwrap();
            git(
                &remote,
                &[
                    "tag",
                    "-f",
                    "-a",
                    tag,
                    "-F",
                    "message.txt",
                    "--cleanup=verbatim",
                ],
            );
            tag_size(&remote, tag)
        };
        let probe = make(100);
        let n = 100 + target - probe;
        assert_eq!(make(n), target, "tag object sized to the target");
    };
    annotate("note-ok", limit);
    annotate("note-over", limit + 1);
    git(&remote, &["tag", "light"]);
    git(&remote, &["tag", "-a", "empty", "-m", ""]);
    git(&remote, &["tag", "-a", "short", "-m", "release notes"]);
    let dest = base.join("clone");
    clone(&url, &dest).unwrap();

    let text = tag_annotation(&url, &dest, "note-ok").unwrap().unwrap();
    assert!(text.starts_with("xxxx"), "the message is returned");
    let err = tag_annotation(&url, &dest, "note-over").unwrap_err();
    assert!(matches!(err, MindError::MetadataTooLarge { .. }), "{err}");
    assert_eq!(tag_annotation(&url, &dest, "light").unwrap(), None);
    assert_eq!(tag_annotation(&url, &dest, "empty").unwrap(), None);
    let short = tag_annotation(&url, &dest, "short").unwrap().unwrap();
    assert!(short.starts_with("release notes"), "{short}");
    cleanup(&base);
}

// spec: DSC-122
#[test]
fn a_tag_pin_lands_on_the_tag_when_a_branch_has_the_same_name() {
    let base = tmpdir("tag-and-branch");
    let (remote, sha_a, _b, sha_c) = make_remote(&base);
    git(&remote, &["tag", "rel", &sha_a]);
    git(&remote, &["branch", "rel", &sha_c]);
    let url = format!("file://{}", remote.display());
    let dest = base.join("clone");
    clone_at(&url, &dest, &Pin::Tag("rel".into())).unwrap();
    assert_eq!(read_head(&dest), sha_a, "the tag, not the branch");
    cleanup(&base);
}

#[test]
fn full_and_abbreviated_shas_are_told_apart() {
    let sha1 = "0123456789abcdef0123456789abcdef01234567";
    assert!(is_full_sha(sha1));
    assert!(is_full_sha(&"a".repeat(64)));
    assert!(!is_full_sha(&"g".repeat(40)), "non-hex of a full length");
    assert!(!is_full_sha("abcd"), "hex of a short length");
    assert!(!is_full_sha(&sha1[..39]));
    assert!(is_sha_prefix("abcd"));
    assert!(!is_sha_prefix("abc"));
    assert!(!is_sha_prefix(sha1));
}

#[test]
fn ls_remote_tags_peels_annotated_tags() {
    // The tag listing VER-40 resolves against.
    let base = tmpdir("ls-remote-tags");
    let (remote, sha_a, sha_b, _c) = make_remote(&base);
    git(&remote, &["tag", "-a", "v2.0.0", "-m", "notes", &sha_b]);
    let url = format!("file://{}", remote.display());
    let mut tags = ls_remote_tags(&url).unwrap();
    tags.sort();
    assert_eq!(
        tags,
        [
            ("v1.0".to_string(), sha_a.clone()),
            ("v2.0.0".to_string(), sha_b.clone())
        ]
    );
    cleanup(&base);
}

#[test]
fn branch_or_tag_prefers_the_branch_and_matches_whole_names() {
    // spec: LNK-3
    let base = tmpdir("branch-or-tag");
    let (remote, _a, _b, _c) = make_remote(&base);
    git(&remote, &["tag", "stable"]);
    git(&remote, &["branch", "team/x"]);
    let url = format!("file://{}", remote.display());
    let pin = |name: &str| branch_or_tag(&url, name);
    assert_eq!(pin("main").unwrap(), Pin::FollowBranch("main".into()));
    assert_eq!(pin("stable").unwrap(), Pin::FollowBranch("stable".into()));
    assert_eq!(pin("v1.0").unwrap(), Pin::Tag("v1.0".into()));
    for missing in ["nope", "x", "v1"] {
        let e = pin(missing).unwrap_err().to_string();
        assert!(e.contains("no branch or tag with this name"), "{e}");
    }
    cleanup(&base);
}

#[test]
fn clone_at_default_branch_checks_out_tip() {
    // spec: CLI-18
    let base = tmpdir("default");
    let (remote, _a, _b, sha_c) = make_remote(&base);
    let url = format!("file://{}", remote.display());

    let dest = base.join("clone");
    clone_at(&url, &dest, &Pin::DefaultBranch).expect("clone_at default");

    // Should be at the latest commit on main (C)
    let got = read_head(&dest);
    assert_eq!(got, sha_c, "default branch clone should be at tip (C)");
    assert_eq!(read_file(&dest, "file.txt"), "version C");

    cleanup(&base);
}

#[test]
fn clone_at_follow_branch_checks_out_that_branch() {
    // spec: CLI-18
    let base = tmpdir("follow");
    let (remote, sha_a, _b, _c) = make_remote(&base);
    let url = format!("file://{}", remote.display());

    let dest = base.join("clone");
    clone_at(&url, &dest, &Pin::FollowBranch("stable".into())).expect("clone_at stable");

    let got = read_head(&dest);
    assert_eq!(got, sha_a, "follow-branch=stable should be at commit A");
    assert_eq!(read_file(&dest, "file.txt"), "version A");

    cleanup(&base);
}

#[test]
fn clone_at_tag_checks_out_tag() {
    // spec: CLI-18
    let base = tmpdir("tag");
    let (remote, sha_a, _b, _c) = make_remote(&base);
    let url = format!("file://{}", remote.display());

    let dest = base.join("clone");
    clone_at(&url, &dest, &Pin::Tag("v1.0".into())).expect("clone_at tag");

    let got = read_head(&dest);
    assert_eq!(got, sha_a, "pin-tag=v1.0 should be at commit A (tagged)");
    assert_eq!(read_file(&dest, "file.txt"), "version A");

    cleanup(&base);
}

// spec: CLI-18 DSC-122 -- a tag pin resolves only as a tag. `git clone
// --branch <name>` prefers a branch of the same name, so a remote with a
// branch `v1.0` beside the tag `v1.0` used to clone the branch, while a
// later sync (which resets by name, tags first) moved to the tag.
#[test]
fn a_tag_pin_ignores_a_branch_of_the_same_name() {
    let base = tmpdir("tag-vs-branch");
    let (remote, sha_a, _b, sha_c) = make_remote(&base);
    git(&remote, &["branch", "v1.0", &sha_c]);
    let url = format!("file://{}", remote.display());

    let dest = base.join("clone");
    clone_at(&url, &dest, &Pin::Tag("v1.0".into())).expect("clone_at tag");
    assert_eq!(read_head(&dest), sha_a, "the tag, not the branch");
    assert_eq!(read_file(&dest, "file.txt"), "version A");
    sync_to_pin(&url, &dest, &Pin::Tag("v1.0".into())).expect("sync tag");
    assert_eq!(read_head(&dest), sha_a);

    cleanup(&base);
}

#[test]
fn clone_at_ref_checks_out_specific_commit() {
    // spec: CLI-18
    let base = tmpdir("ref");
    let (remote, _a, sha_b, _c) = make_remote(&base);
    let url = format!("file://{}", remote.display());

    let dest = base.join("clone");
    clone_at(&url, &dest, &Pin::Ref(sha_b.clone())).expect("clone_at ref");

    let got = read_head(&dest);
    assert_eq!(got, sha_b, "pin-ref should land on commit B");
    assert_eq!(read_file(&dest, "file.txt"), "version B");

    cleanup(&base);
}

#[test]
fn sync_follow_branch_moves_to_branch_tip() {
    // spec: CLI-55 — follow-branch resets to the current branch tip
    let base = tmpdir("sync-follow");
    let (remote, sha_a, _b, sha_c) = make_remote(&base);
    let url = format!("file://{}", remote.display());

    // Clone at stable (commit A)
    let dest = base.join("clone");
    clone_at(&url, &dest, &Pin::FollowBranch("stable".into())).unwrap();
    assert_eq!(read_head(&dest), sha_a);

    // Advance stable branch on the remote to commit C
    git(&remote, &["branch", "-f", "stable", &sha_c]);

    // Sync: stable should now move to C
    sync_to_pin(&url, &dest, &Pin::FollowBranch("stable".into())).unwrap();
    assert_eq!(read_head(&dest), sha_c, "stable after advance should be C");

    cleanup(&base);
}

#[test]
fn sync_pin_ref_stays_fixed() {
    // spec: CLI-55 — pin-ref never moves even when the remote advances
    let base = tmpdir("sync-ref");
    let (remote, _a, sha_b, sha_c) = make_remote(&base);
    let url = format!("file://{}", remote.display());

    let dest = base.join("clone");
    clone_at(&url, &dest, &Pin::Ref(sha_b.clone())).unwrap();
    assert_eq!(read_head(&dest), sha_b);

    // The remote already has a commit C; sync with pin-ref still resolves B
    // Add another commit D to make it even clearer
    fs::write(remote.join("file.txt"), "version D").unwrap();
    git(&remote, &["commit", "-aqm", "commit D"]);
    let _ = sha_c; // not used; just ensuring it is different from sha_b

    sync_to_pin(&url, &dest, &Pin::Ref(sha_b.clone())).unwrap();
    assert_eq!(read_head(&dest), sha_b, "pin-ref must stay fixed on sync");

    cleanup(&base);
}

#[test]
fn sync_pin_tag_moves_when_tag_is_moved() {
    // spec: CLI-55 — pin-tag re-fetches and resets; a moved tag is picked up
    let base = tmpdir("sync-tag");
    let (remote, sha_a, _b, sha_c) = make_remote(&base);
    let url = format!("file://{}", remote.display());

    let dest = base.join("clone");
    clone_at(&url, &dest, &Pin::Tag("v1.0".into())).unwrap();
    assert_eq!(read_head(&dest), sha_a);

    // Move v1.0 to point at commit C on the remote
    git(&remote, &["tag", "-f", "v1.0", &sha_c]);

    sync_to_pin(&url, &dest, &Pin::Tag("v1.0".into())).unwrap();
    assert_eq!(
        read_head(&dest),
        sha_c,
        "pin-tag with moved tag should advance to C"
    );

    cleanup(&base);
}

#[test]
fn sync_pin_tag_stays_when_tag_is_not_moved() {
    // spec: CLI-55 — pin-tag with a fixed (unmoved) tag stays at original commit
    let base = tmpdir("sync-tag-fixed");
    let (remote, sha_a, _b, _c) = make_remote(&base);
    let url = format!("file://{}", remote.display());

    let dest = base.join("clone");
    clone_at(&url, &dest, &Pin::Tag("v1.0".into())).unwrap();
    assert_eq!(read_head(&dest), sha_a);

    // Remote advances but the tag v1.0 stays at A; add another commit
    fs::write(remote.join("file.txt"), "version D").unwrap();
    git(&remote, &["commit", "-aqm", "commit D"]);

    // Sync: tag not moved => stays at A
    sync_to_pin(&url, &dest, &Pin::Tag("v1.0".into())).unwrap();
    assert_eq!(
        read_head(&dest),
        sha_a,
        "pin-tag with unmoved tag should stay at A"
    );

    cleanup(&base);
}

// ---- clone depth (DSC-118..120) -----------------------------------------

/// Whether `dir` holds commit `sha`.
fn has_commit(dir: &Path, sha: &str) -> bool {
    Command::new("git")
        .args(["cat-file", "-e", &format!("{sha}^{{commit}}")])
        .current_dir(dir)
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap()
        .success()
}

/// Commit a root `mind.toml` declaring `history = "full"` on the remote.
fn declare_full_history(remote: &Path) -> String {
    fs::write(remote.join("mind.toml"), "[source]\nhistory = \"full\"\n").unwrap();
    git(remote, &["add", "mind.toml"]);
    git(remote, &["commit", "-qm", "declare full history"]);
    read_head(remote)
}

#[test]
fn clone_at_every_pin_is_shallow() {
    // spec: DSC-118 -- every pin kind clones at depth 1.
    let base = tmpdir("depth-all");
    let (remote, sha_a, sha_b, _c) = make_remote(&base);
    let url = format!("file://{}", remote.display());
    let pins = [
        ("default", Pin::DefaultBranch),
        ("follow", Pin::FollowBranch("stable".into())),
        ("tag", Pin::Tag("v1.0".into())),
        ("ref", Pin::Ref(sha_b.clone())),
    ];
    for (name, pin) in pins {
        let dest = base.join(name);
        clone_at(&url, &dest, &pin).unwrap();
        assert!(is_shallow(&url, &dest), "{name} clone must be shallow");
    }
    // The ref pin fetched B by itself: its parent A never arrived.
    assert!(has_commit(&base.join("ref"), &sha_b));
    assert!(
        !has_commit(&base.join("ref"), &sha_a),
        "a ref pin must fetch only the pinned commit, not its history"
    );
    cleanup(&base);
}

/// Point `refs/pull/1/head` on `remote` at a new commit no branch or tag
/// reaches (GitHub's pull request heads), and return that commit.
fn add_pull_head(remote: &Path) -> String {
    git(remote, &["checkout", "-q", "--detach"]);
    fs::write(remote.join("file.txt"), "pull request").unwrap();
    git(remote, &["commit", "-aqm", "pull request"]);
    let pr = read_head(remote);
    git(remote, &["update-ref", "refs/pull/1/head", &pr]);
    git(remote, &["checkout", "-q", "main"]);
    pr
}

#[test]
fn ref_pin_name_never_fetches_outside_branches_and_tags() {
    // spec: DSC-122 -- git's own name lookup would match `pull/1/head` to
    // the remote's `refs/pull/1/head`; a pin reaches only heads and tags.
    let base = tmpdir("pin-pull-ref");
    let (remote, _a, _b, _c) = make_remote(&base);
    let pr = add_pull_head(&remote);
    let url = format!("file://{}", remote.display());
    let dest = base.join("clone");
    let refused = clone_at(&url, &dest, &Pin::Ref("pull/1/head".into())).unwrap_err();
    assert!(matches!(refused, MindError::InvalidRef { .. }), "{refused}");
    if dest.exists() {
        assert!(!has_commit(&dest, &pr), "the pull request never arrives");
    }
    let err = clone_at(&url, &base.join("q"), &Pin::Ref("refs/pull/1/head".into()))
        .expect_err("a refs/pull value is refused");
    assert!(matches!(err, MindError::InvalidRef { .. }), "{err}");
    cleanup(&base);
}

#[test]
fn follow_branch_sync_never_fetches_outside_branches() {
    // spec: DSC-122 -- a followed branch is fetched as refs/heads/<name>.
    let base = tmpdir("follow-pull-ref");
    let (remote, _a, _b, sha_c) = make_remote(&base);
    let pr = add_pull_head(&remote);
    let url = format!("file://{}", remote.display());
    let dest = base.join("clone");
    clone_at(&url, &dest, &Pin::DefaultBranch).unwrap();
    let refused = sync_to_pin(&url, &dest, &Pin::FollowBranch("pull/1/head".into())).unwrap_err();
    assert!(matches!(refused, MindError::InvalidRef { .. }), "{refused}");
    assert!(!has_commit(&dest, &pr));
    assert_eq!(read_head(&dest), sha_c, "a failed sync leaves the clone");
    // A qualified branch name still follows.
    sync_to_pin(&url, &dest, &Pin::FollowBranch("refs/heads/stable".into())).unwrap();
    assert_eq!(read_file(&dest, "file.txt"), "version A");
    // ...and on a first clone, which `git clone --branch` reads as a name.
    let fresh = base.join("fresh");
    clone_at(&url, &fresh, &Pin::FollowBranch("refs/heads/stable".into())).unwrap();
    assert_eq!(read_file(&fresh, "file.txt"), "version A");
    // A branch pin never names a tag.
    let pin = Pin::FollowBranch("refs/tags/v1.0".into());
    let err = sync_to_pin(&url, &dest, &pin).expect_err("a tag is not a branch");
    assert!(matches!(err, MindError::InvalidRef { .. }), "{err}");
    let err = clone_at(&url, &base.join("tag"), &pin).expect_err("a tag is not a branch");
    assert!(matches!(err, MindError::InvalidRef { .. }), "{err}");
    cleanup(&base);
}

#[test]
fn short_sha_pin_resolves_to_the_commit_not_a_same_named_ref() {
    // spec: DSC-122 -- a branch named like the pinned prefix must not
    // stand in for the commit, on a first clone or on a sync.
    let base = tmpdir("pin-short-sha");
    let (remote, _a, sha_b, _c) = make_remote(&base);
    let short = &sha_b[..8];
    git(&remote, &["checkout", "-q", "--orphan", "decoy"]);
    fs::write(remote.join("file.txt"), "decoy").unwrap();
    git(&remote, &["commit", "-aqm", "decoy"]);
    git(&remote, &["branch", "-m", short]);
    git(&remote, &["tag", short]);
    git(&remote, &["checkout", "-q", "main"]);
    let url = format!("file://{}", remote.display());

    let dest = base.join("clone");
    clone_at(&url, &dest, &Pin::Ref(short.to_string())).unwrap();
    assert_eq!(read_head(&dest), sha_b);
    sync_to_pin(&url, &dest, &Pin::Ref(short.to_string())).unwrap();
    assert_eq!(read_head(&dest), sha_b);

    let missing = base.join("missing");
    let err = clone_at(&url, &missing, &Pin::Ref("0000000f".into()))
        .expect_err("a prefix no commit has fails");
    assert!(matches!(err, MindError::InvalidRef { .. }), "{err}");
    assert!(
        err.to_string().contains("refs/tags/0000000f"),
        "the error names the qualified spelling: {err}"
    );
    // A same-named tag is reachable by its qualified name.
    let qualified = base.join("qualified");
    clone_at(&url, &qualified, &Pin::Ref(format!("refs/tags/{short}"))).unwrap();
    assert_ne!(read_head(&qualified), sha_b, "the tag, not the commit");
    cleanup(&base);
}

#[test]
fn pin_names_holding_refspec_syntax_are_refused() {
    // spec: DSC-122 -- `:` would turn the fetch into src:dst and write a
    // local ref; `*` would fetch a pattern.
    let base = tmpdir("pin-refspec");
    let (remote, _a, _b, _c) = make_remote(&base);
    let url = format!("file://{}", remote.display());
    let dest = base.join("clone");
    clone_at(&url, &dest, &Pin::DefaultBranch).unwrap();
    let mut fresh = 0;
    for bad in ["stable:refs/heads/planted", "refs/heads/*", "v*"] {
        for pin in [
            Pin::Ref(bad.into()),
            Pin::FollowBranch(bad.into()),
            Pin::Tag(bad.into()),
        ] {
            let err = sync_to_pin(&url, &dest, &pin).expect_err(bad);
            assert!(matches!(err, MindError::InvalidRef { .. }), "{bad}: {err}");
            fresh += 1;
            let target = base.join(format!("fresh{fresh}"));
            let err = clone_at(&url, &target, &pin).expect_err(bad);
            assert!(matches!(err, MindError::InvalidRef { .. }), "{bad}: {err}");
            assert!(!target.exists(), "{bad}: refused before cloning");
        }
    }
    let tag = Command::new("git")
        .args(["show-ref", "--verify", "--quiet", "refs/tags/v1.0"])
        .current_dir(&dest)
        .status()
        .unwrap();
    assert!(!tag.success(), "the `v*` tag pin fetched no tags");
    let planted = Command::new("git")
        .args(["show-ref", "--verify", "--quiet", "refs/heads/planted"])
        .current_dir(&dest)
        .status()
        .unwrap();
    assert!(!planted.success(), "no local ref was written");
    cleanup(&base);
}

#[test]
fn ref_pin_by_tag_or_branch_name_resolves_to_its_commit() {
    // spec: DSC-122 -- plain and qualified tag and branch names still
    // resolve, a tag before a branch of the same name.
    let base = tmpdir("pin-names");
    let (remote, sha_a, _b, _c) = make_remote(&base);
    let url = format!("file://{}", remote.display());
    for (i, name) in ["v1.0", "refs/tags/v1.0", "stable", "refs/heads/stable"]
        .iter()
        .enumerate()
    {
        let dest = base.join(format!("c{i}"));
        clone_at(&url, &dest, &Pin::Ref((*name).into())).unwrap();
        assert_eq!(read_head(&dest), sha_a, "{name}");
    }
    cleanup(&base);
}

#[test]
fn ref_pin_falls_back_to_full_fetch_when_sha_fetch_is_refused() {
    // spec: DSC-118 -- a remote that refuses a fetch by sha (protocol v0
    // with no allow*SHA1InWant) gets a full fetch of every branch and tag,
    // so a commit only another branch reaches is still found.
    let base = tmpdir("depth-fallback");
    let (remote, _a, _b, _c) = make_remote(&base);
    git(&remote, &["checkout", "-qb", "side"]);
    fs::write(remote.join("side.txt"), "side 1").unwrap();
    git(&remote, &["add", "side.txt"]);
    git(&remote, &["commit", "-qm", "side 1"]);
    let side_1 = read_head(&remote);
    fs::write(remote.join("side.txt"), "side 2").unwrap();
    git(&remote, &["commit", "-aqm", "side 2"]);
    git(&remote, &["checkout", "-q", "main"]);
    let url = format!("file://{}", remote.display());

    let dest = base.join("clone");
    clone_shallow_at(&url, &dest, &Pin::DefaultBranch).unwrap();
    // Protocol v0 refuses a want for a commit no ref advertises.
    git(&dest, &["config", "protocol.version", "0"]);
    assert!(!has_commit(&dest, &side_1));
    ensure_commit(&url, &dest, &side_1).expect("fallback fetch finds the commit");
    assert!(has_commit(&dest, &side_1));
    assert!(!is_shallow(&url, &dest), "the fallback deepens the clone");
    cleanup(&base);
}

#[test]
fn sync_ref_pin_holding_the_commit_does_not_fetch() {
    // spec: DSC-119 -- a sha is immutable: with the commit already local,
    // sync never reaches the remote (here, a remote that no longer exists).
    let base = tmpdir("depth-ref-nofetch");
    let (remote, _a, sha_b, _c) = make_remote(&base);
    let url = format!("file://{}", remote.display());
    let dest = base.join("clone");
    clone_at(&url, &dest, &Pin::Ref(sha_b.clone())).unwrap();
    let gone = format!("file://{}", base.join("gone").display());
    git(&dest, &["remote", "set-url", "origin", &gone]);
    sync_to_pin(&gone, &dest, &Pin::Ref(sha_b.clone())).expect("no fetch needed");
    assert_eq!(read_head(&dest), sha_b);
    cleanup(&base);
}

#[test]
fn complete_clone_stays_complete_across_syncs() {
    // spec: DSC-119 -- once a clone holds its whole history, fetches run
    // without --depth, so a sync (and a metadata read) never truncates it.
    let base = tmpdir("depth-stays-full");
    let (remote, sha_a, _b, _c) = make_remote(&base);
    let url = format!("file://{}", remote.display());
    let dest = base.join("clone");
    clone_shallow_at(&url, &dest, &Pin::DefaultBranch).unwrap();
    git(&dest, &["fetch", "-q", "--unshallow", "origin"]);
    assert!(!is_shallow(&url, &dest));

    fs::write(remote.join("file.txt"), "version D").unwrap();
    git(&remote, &["commit", "-aqm", "commit D"]);
    let sha_d = read_head(&remote);
    sync_to_pin(&url, &dest, &Pin::DefaultBranch).unwrap();
    default_branch_mind_toml(&url, &dest).unwrap();
    assert_eq!(read_head(&dest), sha_d);
    assert!(!is_shallow(&url, &dest), "a sync must not re-shallow");
    assert!(has_commit(&dest, &sha_a));
    cleanup(&base);
}

#[test]
fn default_branch_sync_follows_the_remote_head() {
    // spec: CLI-55 -- the remote's current default branch, whether the old one
    // was renamed or still exists beside it; and DSC-120 still deepens.
    let base = tmpdir("default-moves");
    let (remote, sha_a, _b, sha_c) = make_remote(&base);
    let url = format!("file://{}", remote.display());
    let dest = base.join("clone");
    clone_at(&url, &dest, &Pin::DefaultBranch).unwrap();
    assert_eq!(read_head(&dest), sha_c);

    // A new default beside the old one.
    git(&remote, &["checkout", "-q", "-b", "next"]);
    fs::write(remote.join("file.txt"), "version D").unwrap();
    git(&remote, &["commit", "-aqm", "commit D"]);
    let sha_d = read_head(&remote);
    sync_to_pin(&url, &dest, &Pin::DefaultBranch).unwrap();
    assert_eq!(read_head(&dest), sha_d);

    // The branch the clone was made from is gone.
    git(&remote, &["branch", "-D", "main"]);
    git(&remote, &["branch", "-m", "next", "trunk"]);
    fs::write(remote.join("file.txt"), "version E").unwrap();
    git(&remote, &["commit", "-aqm", "commit E"]);
    sync_to_pin(&url, &dest, &Pin::DefaultBranch).unwrap();
    assert_eq!(read_head(&dest), read_head(&remote));
    assert!(is_shallow(&url, &dest));

    declare_full_history(&remote);
    sync_to_pin(&url, &dest, &Pin::DefaultBranch).unwrap();
    assert!(!is_shallow(&url, &dest));
    assert!(has_commit(&dest, &sha_a));
    cleanup(&base);
}

#[test]
fn history_full_deepens_the_clone() {
    // spec: DSC-120 -- `[source] history = "full"` in the checked-out tree
    // deepens the clone; a throwaway clone ignores it.
    let base = tmpdir("depth-history-full");
    let (remote, sha_a, _b, _c) = make_remote(&base);
    declare_full_history(&remote);
    let url = format!("file://{}", remote.display());

    let dest = base.join("clone");
    clone_at(&url, &dest, &Pin::DefaultBranch).unwrap();
    assert!(!is_shallow(&url, &dest), "history = full must deepen");
    assert!(has_commit(&dest, &sha_a));

    let throwaway = base.join("throwaway");
    clone_shallow_at(&url, &throwaway, &Pin::DefaultBranch).unwrap();
    assert!(is_shallow(&url, &throwaway));
    cleanup(&base);
}

#[test]
fn reset_to_commit_restores_a_shallow_clone_after_moving_forward() {
    // spec: DSC-119 AUP-17 -- auto-update's restore puts a clone back on
    // the commit it was on before a sync moved it. On a shallow clone the
    // old commit must still be local after the depth-1 fetch, with no
    // fetch of its own (the remote here is gone by the time it runs).
    let base = tmpdir("depth-restore");
    let (remote, _a, _b, sha_c) = make_remote(&base);
    let url = format!("file://{}", remote.display());
    let dest = base.join("clone");
    clone_at(&url, &dest, &Pin::DefaultBranch).unwrap();
    assert!(is_shallow(&url, &dest));
    assert_eq!(read_head(&dest), sha_c);

    fs::write(remote.join("file.txt"), "version D").unwrap();
    git(&remote, &["commit", "-aqm", "commit D"]);
    let sha_d = read_head(&remote);
    sync_to_pin(&url, &dest, &Pin::DefaultBranch).unwrap();
    assert_eq!(read_head(&dest), sha_d);
    assert!(is_shallow(&url, &dest));

    let gone = format!("file://{}", base.join("gone").display());
    git(&dest, &["remote", "set-url", "origin", &gone]);
    reset_to_commit(&gone, &dest, &sha_c).expect("old commit is still local");
    assert_eq!(read_head(&dest), sha_c);
    assert_eq!(read_file(&dest, "file.txt"), "version C");
    cleanup(&base);
}

#[test]
fn deepen_is_a_no_op_on_a_complete_clone() {
    // spec: DSC-121 -- deepening twice (a re-meld with --full-history, or
    // a sync of an already-deepened clone) must not fail on the
    // `--unshallow on a complete repository` error.
    let base = tmpdir("depth-deepen-twice");
    let (remote, sha_a, _b, _c) = make_remote(&base);
    let url = format!("file://{}", remote.display());
    let dest = base.join("clone");
    clone_shallow_at(&url, &dest, &Pin::DefaultBranch).unwrap();
    deepen(&url, &dest).unwrap();
    assert!(!is_shallow(&url, &dest));
    assert!(has_commit(&dest, &sha_a));
    deepen(&url, &dest).expect("a second deepen is a no-op");
    cleanup(&base);
}

#[test]
fn history_full_declared_later_deepens_on_sync() {
    // spec: DSC-120 -- a source that declares `history = "full"` after it
    // was melded is deepened by the next sync that checks the file out.
    let base = tmpdir("depth-history-sync");
    let (remote, sha_a, _b, _c) = make_remote(&base);
    let url = format!("file://{}", remote.display());
    let dest = base.join("clone");
    clone_at(&url, &dest, &Pin::DefaultBranch).unwrap();
    assert!(is_shallow(&url, &dest));

    declare_full_history(&remote);
    sync_to_pin(&url, &dest, &Pin::DefaultBranch).unwrap();
    assert!(!is_shallow(&url, &dest));
    assert!(has_commit(&dest, &sha_a));
    cleanup(&base);
}

// ---- absorb git helpers (ABS-5) -----------------------------------------
// These exercise the actual `crate::git` functions, not the git CLI used to
// build fixtures. The integration suite only reaches these via the absorb
// command; here we pin their contract directly.

/// `git_init` creates the dir if absent, initializes a repo (`is_repo` true),
/// and sets a usable identity so a later `commit` works with no global config.
// spec: ABS-5
#[test]
fn git_init_creates_repo_with_identity() {
    let base = tmpdir("ginit");
    let repo = base.join("nested").join("repo");
    // The directory does not exist yet; git_init must create it.
    assert!(!repo.exists(), "sanity: repo dir must not pre-exist");

    git_init(&repo).expect("git_init");
    assert!(repo.exists(), "git_init must create the directory");
    assert!(is_repo(&repo), "git_init must produce a git repo");

    cleanup(&base);
}

/// A working tree mind did not create (a reviewed or absorbed local repo)
/// may carry its own `.git/config`; a command it names there must not run.
// spec: CLI-268
#[test]
fn repo_config_commands_do_not_run_in_a_foreign_working_tree() {
    let base = tmpdir("fsmon");
    let repo = base.join("repo");
    git_init(&repo).unwrap();
    fs::write(repo.join("f.md"), "x").unwrap();
    git(&repo, &["add", "f.md"]);
    git(&repo, &["commit", "-qm", "init"]);
    let marker = base.join("ran");
    let hook = format!("touch '{}'; false", marker.display());
    git(&repo, &["config", "core.fsmonitor", &hook]);

    assert!(is_repo(&repo));
    assert!(!marker.exists(), "is_repo ran a repo-config command");
    assert!(is_tracked(&repo, &repo.join("f.md")));
    assert!(!marker.exists(), "is_tracked ran a repo-config command");
    head_commit(&repo.to_string_lossy(), &repo).unwrap();
    assert!(!marker.exists(), "head_commit ran a repo-config command");
    fs::write(repo.join("g.md"), "y").unwrap();
    commit_path(&repo, Path::new("g.md"), "add g").unwrap();
    assert!(!marker.exists(), "commit_path ran a repo-config command");
    cleanup(&base);
}

/// The forced settings go after config pairs the user already set, leaving them
/// in place.
// spec: CLI-268 CLI-280
#[test]
fn forced_config_appends_after_existing_config_pairs() {
    let pairs = forced_config_env(2);
    let want = [
        ("GIT_CONFIG_KEY_2", "core.fsmonitor"),
        ("GIT_CONFIG_VALUE_2", "false"),
        ("GIT_CONFIG_KEY_3", "clone.defaultRemoteName"),
        ("GIT_CONFIG_VALUE_3", "origin"),
        ("GIT_CONFIG_COUNT", "4"),
    ];
    let got: Vec<(&str, &str)> = pairs
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    assert_eq!(got, want);
    assert_eq!(forced_config_env(0).last().unwrap().1, "2");
}

/// `is_repo` is false for a plain directory and true after `git_init`.
// spec: ABS-5
#[test]
fn is_repo_false_for_plain_dir_true_after_init() {
    let base = tmpdir("isrepo");
    let plain = base.join("plain");
    fs::create_dir_all(&plain).unwrap();
    assert!(!is_repo(&plain), "a plain dir is not a git repo");

    git_init(&plain).unwrap();
    assert!(is_repo(&plain), "after git_init the dir is a git repo");

    cleanup(&base);
}

/// `is_repo` is false for a path that does not exist at all.
// spec: ABS-5
#[test]
fn is_repo_false_for_missing_path() {
    let base = tmpdir("isrepo-missing");
    let missing = base.join("does-not-exist");
    assert!(
        !is_repo(&missing),
        "a non-existent path must not report as a git repo"
    );
    cleanup(&base);
}

// spec: POL-70
#[test]
fn allowed_protocols_keeps_only_safe_transports() {
    assert_eq!(allowed_protocols(None), "https:ssh:file");
    // An existing value only narrows: unsafe entries drop, safe ones stay.
    assert_eq!(allowed_protocols(Some("http:https:git:ext")), "https");
    assert_eq!(allowed_protocols(Some("ssh:file")), "ssh:file");
    // A stricter "allow nothing" stays nothing.
    assert_eq!(allowed_protocols(Some("")), "");
    assert_eq!(allowed_protocols(Some("ext:git")), "");
}

/// `commit_path` records a commit with the given message, and a fresh
/// `git_init`'d repo can commit a newly written file (the absorb flow: copy
/// the item in, commit "absorb kind:name").
// spec: ABS-5
#[test]
fn commit_path_records_message() {
    let base = tmpdir("commit");
    let repo = base.join("repo");
    git_init(&repo).unwrap();

    // Write a file (as absorb does after the copy) then stage + commit.
    fs::write(repo.join("skill.md"), "# absorbed\n").unwrap();
    commit_path(&repo, Path::new("skill.md"), "absorb skill:review").expect("commit");

    let msg = read_head_subject(&repo);
    assert_eq!(
        msg, "absorb skill:review",
        "commit message must be the absorb default message"
    );
    // The committed tree contains the staged file.
    let tracked = Command::new("git")
        .args(["ls-files"])
        .current_dir(&repo)
        .output()
        .unwrap();
    let tracked = String::from_utf8(tracked.stdout).unwrap();
    assert!(
        tracked.contains("skill.md"),
        "the committed file must be tracked: {tracked}"
    );

    cleanup(&base);
}

/// `commit_path` on a path with no change is an error: the absorb flow never
/// commits an empty change, and a misuse surfaces as a failure rather than a
/// silent no-op.
// spec: ABS-5
#[test]
fn commit_path_with_nothing_to_commit_errors() {
    let base = tmpdir("commit-empty");
    let repo = base.join("repo");
    git_init(&repo).unwrap();
    // Nothing written after init.
    let result = commit_path(&repo, Path::new("skills/nothing"), "absorb skill:nothing");
    let err =
        result.expect_err("commit with nothing to record must error, not produce an empty commit");
    assert!(matches!(err, MindError::Git { .. }), "{err}");
    cleanup(&base);
}

/// Other changes in the repo, staged or not, stay out of the commit and keep
/// their state.
// spec: ABS-13
#[test]
fn commit_path_leaves_other_changes_uncommitted() {
    let base = tmpdir("commit-only");
    let repo = base.join("repo");
    git_init(&repo).unwrap();
    fs::write(repo.join("README.md"), "# repo\n").unwrap();
    commit_path(&repo, Path::new("README.md"), "init").unwrap();

    fs::write(repo.join(".env"), "TOKEN=secret\n").unwrap();
    fs::write(repo.join("staged.txt"), "wip\n").unwrap();
    let st = Command::new("git")
        .args(["add", "staged.txt"])
        .current_dir(&repo)
        .status()
        .unwrap();
    assert!(st.success());
    fs::create_dir_all(repo.join("skills/review")).unwrap();
    fs::write(repo.join("skills/review/SKILL.md"), "# review\n").unwrap();

    commit_path(&repo, Path::new("skills/review"), "absorb skill:review").unwrap();

    let files = Command::new("git")
        .args(["show", "--name-only", "--pretty=format:", "HEAD"])
        .current_dir(&repo)
        .output()
        .unwrap();
    let files = String::from_utf8(files.stdout).unwrap();
    assert_eq!(
        files.trim(),
        "skills/review/SKILL.md",
        "commit held: {files}"
    );
    let status = Command::new("git")
        .args(["status", "--porcelain"])
        .current_dir(&repo)
        .output()
        .unwrap();
    let status = String::from_utf8(status.stdout).unwrap();
    assert!(
        status.contains("A  staged.txt"),
        "staged change kept: {status}"
    );
    assert!(
        status.contains("?? .env"),
        "untracked file left alone: {status}"
    );
    cleanup(&base);
}

/// Read the subject (`%s`) of HEAD in `dir`.
fn read_head_subject(dir: &Path) -> String {
    let out = Command::new("git")
        .args(["log", "-1", "--pretty=format:%s"])
        .current_dir(dir)
        .output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

// ---- DSC-68: is_auth_failure detection ----

/// Build a [`MindError::Git`] carrying `stderr`, for auth-detection tests.
fn git_err(stderr: &str) -> MindError {
    MindError::Git {
        url: "https://example.com/repo.git".into(),
        args: vec!["clone".into()],
        status: None,
        stderr: stderr.into(),
    }
}

#[test]
fn is_auth_failure_matches_authentication_failed() {
    // spec: DSC-68
    let err = git_err("fatal: Authentication failed for 'https://github.com/owner/private/'");
    assert!(is_auth_failure(&err), "authentication failed must match");
}

#[test]
fn is_auth_failure_matches_permission_denied_publickey() {
    // spec: DSC-68
    let err = git_err("git@github.com: Permission denied (publickey).");
    assert!(
        is_auth_failure(&err),
        "Permission denied (publickey) must match"
    );
}

#[test]
fn is_auth_failure_matches_every_ssh_method_list() {
    // spec: DSC-68 -- ssh names each method the server offers.
    for methods in [
        "publickey,password",
        "publickey,gssapi-keyex,gssapi-with-mic",
        "publickey,keyboard-interactive",
        "password",
    ] {
        let err = git_err(&format!(
            "git@git.example.com: Permission denied ({methods}).\n\
             fatal: Could not read from remote repository."
        ));
        assert!(is_auth_failure(&err), "({methods}) must match");
        assert!(is_suppressed_prompt_failure(&err), "({methods}) is retried");
    }
    assert!(is_auth_failure(&git_err(
        "Received disconnect from 192.0.2.1 port 22:2: Too many authentication failures"
    )));
    for other in [
        "error: could not lock config file: Permission denied",
        "open x: Permission denied (os error 13)",
        "Permission denied (publickey",
    ] {
        assert!(!is_auth_failure(&git_err(other)), "{other}");
    }
}

#[test]
fn is_auth_failure_matches_http_401() {
    // spec: DSC-68
    let err = git_err(
        "fatal: unable to access 'https://example.com/private.git/': The requested URL returned error: 401",
    );
    assert!(is_auth_failure(&err), "401 error must match");
}

#[test]
fn is_auth_failure_matches_http_403() {
    // spec: DSC-68
    let err = git_err(
        "fatal: unable to access 'https://example.com/private.git/': The requested URL returned error: 403",
    );
    assert!(is_auth_failure(&err), "403 error must match");
}

#[test]
fn is_auth_failure_does_not_match_repository_not_found() {
    // spec: DSC-68
    // "repository not found" is deliberately excluded: it conflates private
    // repos (where the server hides existence behind a 404) with repos that
    // are genuinely missing or have been deleted. Treating it as an auth
    // failure would cause false prompts for repos that simply do not exist.
    let err = git_err("ERROR: Repository not found.");
    assert!(
        !is_auth_failure(&err),
        "Repository not found must not match"
    );
}

#[test]
fn is_auth_failure_matches_invalid_username_or_password() {
    // spec: DSC-68
    let err = git_err("remote: Invalid username or password.");
    assert!(
        is_auth_failure(&err),
        "Invalid username or password must match"
    );
}

#[test]
fn is_auth_failure_matches_could_not_read_username() {
    // spec: DSC-68
    let err = git_err(
        "fatal: could not read Username for 'https://github.com': No such device or address",
    );
    assert!(is_auth_failure(&err), "could not read Username must match");
}

#[test]
fn is_auth_failure_matches_could_not_read_password() {
    // spec: DSC-68 -- URL-embedded-username path under GIT_TERMINAL_PROMPT=0
    let err = git_err(
        "fatal: could not read Password for 'https://user@github.com': terminal prompts disabled",
    );
    assert!(is_auth_failure(&err), "could not read Password must match");
}

#[test]
fn is_auth_failure_matches_http_basic_access_denied() {
    // spec: DSC-68 -- GitLab credential failure
    let err =
        git_err("remote: HTTP Basic: Access denied. The provided password or token is incorrect.");
    assert!(
        is_auth_failure(&err),
        "HTTP Basic: Access denied must match"
    );
}

#[test]
fn is_auth_failure_matches_invalid_credentials() {
    // spec: DSC-68
    let err = git_err("Invalid credentials.");
    assert!(is_auth_failure(&err), "invalid credentials must match");
}

#[test]
fn is_auth_failure_matches_unable_to_authenticate() {
    // spec: DSC-68
    let err = git_err("fatal: unable to authenticate");
    assert!(is_auth_failure(&err), "unable to authenticate must match");
}

#[test]
fn is_auth_failure_does_not_match_network_error() {
    // spec: DSC-68 -- a plain network failure is not an auth failure
    let err = git_err("fatal: unable to connect to github.com: Connection refused");
    assert!(
        !is_auth_failure(&err),
        "a network error must not match auth failure"
    );
}

#[test]
fn is_auth_failure_does_not_match_non_git_error() {
    // spec: DSC-68 -- a non-Git MindError is never an auth failure
    let err = MindError::GitNotFound;
    assert!(
        !is_auth_failure(&err),
        "GitNotFound must not be an auth failure"
    );
}

#[test]
fn is_auth_failure_is_case_insensitive() {
    // spec: DSC-68 -- pattern matching is case-insensitive
    let err = git_err("AUTHENTICATION FAILED for something");
    assert!(
        is_auth_failure(&err),
        "auth failure detection must be case-insensitive"
    );
}

// ---- CLI-178: is_proxy_failure detection --------------------------------

#[test]
fn is_proxy_failure_matches_received_http_code_407() {
    // spec: CLI-178 -- git HTTP backend 407 proxy response
    let err = git_err(
        "fatal: unable to access 'https://github.com/owner/repo.git/': \
             Received HTTP code 407 from proxy after CONNECT",
    );
    assert!(
        is_proxy_failure(&err),
        "Received HTTP code 407 from proxy must match"
    );
}

#[test]
fn is_proxy_failure_matches_url_returned_407() {
    // spec: CLI-178 -- curl backend returning a 407 status
    let err = git_err(
        "fatal: unable to access 'https://github.com/owner/repo.git/': \
             The requested URL returned error: 407",
    );
    assert!(
        is_proxy_failure(&err),
        "The requested URL returned error: 407 must match"
    );
}

#[test]
fn is_proxy_failure_matches_could_not_resolve_proxy() {
    // spec: CLI-178 -- DNS failure reaching the proxy host itself
    let err = git_err(
        "fatal: unable to access 'https://github.com/owner/repo.git/': \
             Could not resolve proxy: proxy.corp.example.com",
    );
    assert!(is_proxy_failure(&err), "Could not resolve proxy must match");
}

#[test]
fn is_proxy_failure_does_not_match_auth_failure() {
    // spec: CLI-178 -- an auth failure is not a proxy failure
    let err = git_err("fatal: Authentication failed for 'https://github.com/owner/repo/'");
    assert!(
        !is_proxy_failure(&err),
        "auth failure must not match proxy failure"
    );
}

#[test]
fn is_proxy_failure_does_not_match_network_error() {
    // spec: CLI-178 -- a plain network error is not a proxy failure
    let err = git_err("fatal: unable to connect to github.com: Connection refused");
    assert!(
        !is_proxy_failure(&err),
        "plain network error must not match proxy failure"
    );
}

#[test]
fn is_proxy_failure_does_not_match_non_git_error() {
    // spec: CLI-178 -- a non-Git MindError is never a proxy failure
    let err = MindError::GitNotFound;
    assert!(
        !is_proxy_failure(&err),
        "GitNotFound must not be a proxy failure"
    );
}

#[test]
fn is_proxy_failure_is_case_insensitive() {
    // spec: CLI-178 -- pattern matching is case-insensitive
    let err = git_err("RECEIVED HTTP CODE 407 FROM PROXY AFTER CONNECT");
    assert!(
        is_proxy_failure(&err),
        "proxy failure detection must be case-insensitive"
    );
}

// ---- CLI-177 / CLI-178: hint line content --------------------------------

#[test]
fn auth_hint_lines_include_ssh_url_and_config_and_helper() {
    // spec: CLI-177 -- the three remediation options are all present.
    let lines = auth_hint_lines("git@github.com:owner/private");
    let combined = lines.join("\n");
    assert!(
        combined.contains("mind meld 'git@github.com:owner/private'"),
        "quoted SSH URL must appear in auth hint: {combined}"
    );
    assert!(
        combined.contains("ssh = true"),
        "config option must appear in auth hint: {combined}"
    );
    assert!(
        combined.contains("credential helper"),
        "credential helper mention must appear in auth hint: {combined}"
    );
}

// spec: CLI-177 -- U33: GitHub answers an unauthenticated request for a
// missing, private, or mistyped repo with the same credential prompt as a
// real auth failure, so this note must come BEFORE the SSH/credential
// remedies, not just appear somewhere in the hint.
#[test]
fn auth_hint_lines_lead_with_not_found_or_misspelled_note_before_remedies() {
    let lines = auth_hint_lines("git@github.com:owner/private");
    let combined = lines.join("\n");
    assert!(
        combined.contains("does not exist") && combined.contains("misspelled"),
        "must note the repo may not exist / be misspelled: {combined}"
    );
    assert!(
        combined.contains("private"),
        "must note the repo may be private: {combined}"
    );

    // Ordering: the not-found/misspelled note appears before the first SSH
    // remedy line, so a reader hits the cheaper check first.
    let note_pos = combined
        .find("does not exist")
        .expect("note must be present");
    let ssh_pos = combined
        .find("git@github.com:owner/private")
        .expect("SSH remedy must be present");
    assert!(
        note_pos < ssh_pos,
        "the not-found/misspelled note must precede the SSH remedy: {combined}"
    );

    // The original three remedies are all still present and unchanged.
    assert!(combined.contains("to use SSH"), "{combined}");
    assert!(combined.contains("ssh = true"), "{combined}");
    assert!(combined.contains("credential helper"), "{combined}");
}

#[test]
fn proxy_hint_lines_mention_https_proxy_and_http_proxy_setting() {
    // spec: CLI-178 -- both HTTPS_PROXY and http.proxy are mentioned.
    let lines = proxy_hint_lines();
    let combined = lines.join("\n");
    assert!(
        combined.contains("HTTPS_PROXY"),
        "HTTPS_PROXY must appear in proxy hint: {combined}"
    );
    assert!(
        combined.contains("http.proxy"),
        "http.proxy must appear in proxy hint: {combined}"
    );
}
