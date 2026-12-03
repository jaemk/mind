//! Thin wrapper around the `git` CLI, surfacing failures as [`MindError::Git`].

use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::error::{MindError, Result};
use crate::source::Pin;

/// Reject a pin/ref value that starts with `-` or is otherwise unsafe to pass
/// as a positional git argument (DSC-66).
///
/// Rules (conservative, safe subset):
/// - Must not be empty.
/// - Must not begin with `-` (would be interpreted as a git option).
/// - Must not contain ASCII whitespace (shells/git split on whitespace; no ref
///   name contains internal spaces by git convention).
/// - Must not contain `..` (git range syntax, would be interpreted as a range
///   rather than a single ref).
/// - Must not contain NUL or other ASCII control characters.
///
/// These rules are not exhaustive of every invalid git ref name (see
/// `git-check-ref-format(1)`), but they catch the injection-relevant cases while
/// accepting every branch name, tag, and full SHA a legitimate caller would supply.
pub fn validate_ref_value(value: &str) -> Result<()> {
    // spec: DSC-66
    if value.is_empty() {
        return Err(MindError::InvalidRef {
            value: value.to_string(),
            reason: "ref value must not be empty".to_string(),
        });
    }
    if value.starts_with('-') {
        return Err(MindError::InvalidRef {
            value: value.to_string(),
            reason: "ref value must not begin with '-' (looks like a git option)".to_string(),
        });
    }
    if value.chars().any(|c| c.is_ascii_control()) {
        return Err(MindError::InvalidRef {
            value: value.to_string(),
            reason: "ref value must not contain control characters".to_string(),
        });
    }
    if value.chars().any(|c| c.is_ascii_whitespace()) {
        return Err(MindError::InvalidRef {
            value: value.to_string(),
            reason: "ref value must not contain whitespace".to_string(),
        });
    }
    if value.contains("..") {
        return Err(MindError::InvalidRef {
            value: value.to_string(),
            reason: "ref value must not contain '..' (ambiguous git range syntax)".to_string(),
        });
    }
    Ok(())
}

/// Detect whether a [`MindError`] is an authentication failure from a git
/// subprocess. Returns true when `err` is a [`MindError::Git`] whose stderr
/// matches at least one known credential-denial pattern (case-insensitive).
///
/// These patterns cover the common auth-failure messages from GitHub, GitLab
/// (`HTTP Basic: Access denied`), Bitbucket, and generic HTTP/SSH remotes.
pub fn is_auth_failure(err: &MindError) -> bool {
    // spec: DSC-68
    let stderr = match err {
        MindError::Git { stderr, .. } => stderr.to_ascii_lowercase(),
        _ => return false,
    };
    const PATTERNS: &[&str] = &[
        "authentication failed",
        "permission denied (publickey)",
        "could not read username",
        "could not read password",
        "the requested url returned error: 401",
        "the requested url returned error: 403",
        "invalid username or password",
        "invalid credentials",
        "http basic: access denied",
        "fatal: unable to authenticate",
    ];
    PATTERNS.iter().any(|p| stderr.contains(p))
}

/// Detect whether a [`MindError`] is a proxy interception from a git subprocess.
/// Returns true when `err` is a [`MindError::Git`] whose stderr matches at least
/// one known corporate-proxy failure pattern (case-insensitive).
///
/// These patterns cover the three most common proxy failure messages:
/// - `Received HTTP code 407 from proxy` (git HTTP backend)
/// - `The requested URL returned error: 407` (curl backend)
/// - `Could not resolve proxy` (DNS failure reaching the proxy host itself)
pub fn is_proxy_failure(err: &MindError) -> bool {
    // spec: CLI-178
    let stderr = match err {
        MindError::Git { stderr, .. } => stderr.to_ascii_lowercase(),
        _ => return false,
    };
    const PATTERNS: &[&str] = &[
        "received http code 407",
        "the requested url returned error: 407",
        "could not resolve proxy",
    ];
    PATTERNS.iter().any(|p| stderr.contains(p))
}

/// Build the hint lines to print when a top-level `meld` or `sync` operation
/// fails with an authentication error (CLI-177). The three suggested remedies are:
///   1. Retry using the SSH remote form directly.
///   2. Set `ssh = true` in `~/.mind/config.toml` so all HTTPS remotes use SSH.
///   3. Configure a git credential helper.
///
/// `ssh_url` is the `git@host:owner/repo` form of the failing remote.
pub fn auth_hint_lines(ssh_url: &str) -> Vec<String> {
    // spec: CLI-177
    vec![
        // spec: CLI-177 -- GitHub (and most forges) answer an unauthenticated
        // request for a missing, private, or mistyped repo with the same
        // credential prompt as a real auth failure, so `is_auth_failure` cannot
        // tell the two apart. Lead with this note so a typo'd repo name is not
        // sent straight into SSH-key setup before checking the simpler cause.
        "note: this can also mean the repo does not exist, is private, or the name is \
         misspelled -- double check the identity first"
            .to_string(),
        "hint: authentication failed; to use SSH:".to_string(),
        format!("  mind meld {ssh_url}"),
        "  or set `ssh = true` in ~/.mind/config.toml to always prefer SSH for HTTPS remotes"
            .to_string(),
        "  or configure a git credential helper: https://git-scm.com/doc/credential-helpers"
            .to_string(),
    ]
}

/// Build the hint lines to print when a `meld` or `sync` git operation fails
/// with a proxy error (CLI-178). Mirrors the wording used by `evolve` for the
/// same class of failure.
pub fn proxy_hint_lines() -> Vec<String> {
    // spec: CLI-178
    vec![
        "hint: a proxy may be blocking the connection; \
         set HTTPS_PROXY (e.g. export HTTPS_PROXY=http://proxy.example.com:8080) \
         or configure git's http.proxy setting"
            .to_string(),
    ]
}

/// When set, every `git` child runs non-interactively: it never prompts on the
/// controlling terminal for credentials, an SSH passphrase, or a host-key
/// confirmation. The TUI turns this on while it owns the terminal so an
/// auth-required remote fails fast with an error instead of hanging the UI on a
/// hidden prompt; the suspended interactive meld (term::with_suspended) turns it
/// back off so a real passphrase/host-key prompt works on the normal terminal.
static NONINTERACTIVE: AtomicBool = AtomicBool::new(false);

/// Whether the managed policy forbids cleartext transports (POL-70). Set once
/// by `main` before dispatch; every git child then carries a restricted
/// `GIT_ALLOW_PROTOCOL` (see [`allowed_protocols`]).
static FORBID_INSECURE_TRANSPORT: AtomicBool = AtomicBool::new(false);

/// Set the process-wide cleartext-transport restriction (POL-70).
pub fn set_forbid_insecure_transport(on: bool) {
    FORBID_INSECURE_TRANSPORT.store(on, Ordering::Relaxed);
}

/// The transports a git child may use under POL-70: https, ssh, and local
/// paths (`file`), narrowed further by a `GIT_ALLOW_PROTOCOL` the environment
/// already sets, so a stricter value is kept rather than widened.
// spec: POL-70
fn allowed_protocols(existing: Option<&str>) -> String {
    const SAFE: [&str; 3] = ["https", "ssh", "file"];
    match existing {
        None => SAFE.join(":"),
        Some(list) => list
            .split(':')
            .filter(|p| SAFE.contains(p))
            .collect::<Vec<_>>()
            .join(":"),
    }
}

/// Set the process-wide non-interactive git mode (see [`NONINTERACTIVE`]).
pub fn set_noninteractive(on: bool) {
    NONINTERACTIVE.store(on, Ordering::Relaxed);
}

/// Whether the process-wide non-interactive git mode is on.
pub fn is_noninteractive() -> bool {
    NONINTERACTIVE.load(Ordering::Relaxed)
}

thread_local! {
    /// Per-thread non-interactive mode, for git children spawned by a parallel
    /// fetch worker: concurrent prompts on one terminal would interleave, so a
    /// worker never prompts (CLI-248).
    static THREAD_NONINTERACTIVE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Run `f` with every `git` child it spawns on this thread non-interactive.
pub fn with_noninteractive<R>(f: impl FnOnce() -> R) -> R {
    let prev = THREAD_NONINTERACTIVE.with(|c| c.replace(true));
    let out = f();
    THREAD_NONINTERACTIVE.with(|c| c.set(prev));
    out
}

/// Whether `err` is a failure a non-interactive git child reports in place of
/// a prompt it was not allowed to show: a credential or passphrase prompt
/// (see [`is_auth_failure`]) or an ssh host-key confirmation.
pub fn is_suppressed_prompt_failure(err: &MindError) -> bool {
    is_auth_failure(err)
        || matches!(err, MindError::Git { stderr, .. }
            if stderr.to_ascii_lowercase().contains("host key verification failed"))
}

/// The env pairs that make a `git` child non-interactive. `GIT_TERMINAL_PROMPT=0`
/// stops git's own credential prompts; the prompt-free ssh command (see
/// [`prompt_free_ssh`]) stops ssh's passphrase and host-key prompts, and a
/// short `ConnectTimeout` avoids a long network hang.
// spec: TUI-45
fn noninteractive_env_pairs(ssh: &SshSetup) -> Vec<(&'static str, String)> {
    prompt_free_env(ssh, "-o BatchMode=yes -o ConnectTimeout=10")
}

/// `GIT_TERMINAL_PROMPT=0`, plus `GIT_SSH_COMMAND` when `ssh` has a
/// prompt-free form; OpenSSH gets `openssh_opts`.
fn prompt_free_env(ssh: &SshSetup, openssh_opts: &str) -> Vec<(&'static str, String)> {
    let mut pairs = vec![("GIT_TERMINAL_PROMPT", "0".to_string())];
    if let Some(command) = prompt_free_ssh(ssh, openssh_opts) {
        pairs.push(("GIT_SSH_COMMAND", command));
    }
    pairs
}

/// The ssh command and variant a `git` child would use.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SshSetup {
    /// A shell command, as `GIT_SSH_COMMAND` takes it.
    command: String,
    /// `GIT_SSH_VARIANT` or `ssh.variant`, when set.
    variant: Option<String>,
}

/// `ssh`'s command with prompts off, or `None` to leave it as configured.
/// The variant is git's own: an explicit one other than `auto` wins, else the
/// command's program name. OpenSSH takes `openssh_opts`, plink and putty take
/// `-batch`. TortoisePlink already gets `-batch` from git, and any other
/// program (a wrapper script, `simple`) may not accept either flag, so it is
/// left alone rather than broken.
// spec: PRG-6 TUI-45
fn prompt_free_ssh(ssh: &SshSetup, openssh_opts: &str) -> Option<String> {
    let variant = match ssh.variant.as_deref().map(str::trim) {
        Some(v) if !v.is_empty() && !v.eq_ignore_ascii_case("auto") => v.to_ascii_lowercase(),
        _ => program_name(&ssh.command),
    };
    let extra = match variant.as_str() {
        "ssh" => openssh_opts,
        "plink" | "putty" => "-batch",
        _ => return None,
    };
    Some(format!("{} {extra}", ssh.command))
}

/// The lowercase base name, `.exe` dropped, of a shell command's first word
/// (single- or double-quoted, or bare).
fn program_name(command: &str) -> String {
    let command = command.trim_start();
    let word = match command.chars().next() {
        Some(q @ ('\'' | '"')) => command[1..].split(q).next().unwrap_or(""),
        _ => command.split_whitespace().next().unwrap_or(""),
    };
    let base = word
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    base.strip_suffix(".exe")
        .map(str::to_string)
        .unwrap_or(base)
}

/// Whether this thread's `git` children run non-interactive (the process-wide
/// or the per-thread mode).
fn noninteractive_here() -> bool {
    NONINTERACTIVE.load(Ordering::Relaxed) || THREAD_NONINTERACTIVE.with(|c| c.get())
}

/// The ssh setup a `git` child in `cwd` would use, which the non-interactive
/// and batch wrappers extend. Setting `GIT_SSH_COMMAND` overrides
/// `core.sshCommand` and `GIT_SSH`, so the wrapper has to start from whichever
/// of them git would have used, or a configured key or proxy is silently
/// dropped.
fn ssh_setup(cwd: Option<&Path>) -> SshSetup {
    let env = crate::settings::Env;
    let config = config_ssh(cwd);
    SshSetup {
        command: resolve_ssh_base(
            env.git_ssh_command(),
            || config.command.clone(),
            env.git_ssh(),
        ),
        variant: env.git_ssh_variant().or(config.variant),
    }
}

/// git's own order (`connect.c`): `GIT_SSH_COMMAND`, then `core.sshCommand`,
/// then the `GIT_SSH` program, then `ssh`. An empty value counts as unset.
/// `GIT_SSH` names a program, not a shell command, so it is quoted.
fn resolve_ssh_base(
    env_command: Option<String>,
    config_command: impl FnOnce() -> Option<String>,
    git_ssh: Option<String>,
) -> String {
    let set = |v: Option<String>| v.filter(|s| !s.trim().is_empty());
    set(env_command)
        .or_else(|| set(config_command()))
        .or_else(|| set(git_ssh).map(|p| format!("'{}'", p.replace('\'', r"'\''"))))
        .unwrap_or_else(|| "ssh".to_string())
}

/// `core.sshCommand` and `ssh.variant` as git config holds them.
#[derive(Debug, Default, PartialEq, Eq)]
struct ConfigSsh {
    command: Option<String>,
    variant: Option<String>,
}

/// The platform null device, a `GIT_DIR` that is never a repository.
#[cfg(windows)]
const NULL_DEVICE: &str = "NUL";
#[cfg(not(windows))]
const NULL_DEVICE: &str = "/dev/null";

/// [`ConfigSsh`] as a `git` child in `cwd` sees it, in one `git config`
/// call. With no `cwd` (a clone) it is read outside any repository, so only
/// the system and global config count, as for the clone itself.
fn config_ssh(cwd: Option<&Path>) -> ConfigSsh {
    config_ssh_in(cwd, &std::env::temp_dir())
}

/// [`config_ssh`] with the no-`cwd` working dir given, so a test can plant a
/// repository there.
fn config_ssh_in(cwd: Option<&Path>, outside: &Path) -> ConfigSsh {
    let mut cmd = Command::new("git");
    cmd.args([
        "config",
        "--get-regexp",
        r"^(core\.sshcommand|ssh\.variant)$",
    ]);
    match cwd {
        Some(dir) => {
            cmd.current_dir(dir);
        }
        // spec: CLI-269 -- the temp dir is shared, so a `.git` planted there
        // must not supply a `core.sshCommand`; a null `GIT_DIR` stops repo
        // discovery and leaves the system and global config.
        None => {
            cmd.current_dir(outside).env("GIT_DIR", NULL_DEVICE);
        }
    }
    let Ok(out) = cmd.output() else {
        return ConfigSsh::default();
    };
    parse_config_ssh(&String::from_utf8_lossy(&out.stdout))
}

/// Parse `git config --get-regexp` lines (`<key> <value>`, the key
/// lowercased). A later line wins, as the last value does for git.
fn parse_config_ssh(text: &str) -> ConfigSsh {
    let mut found = ConfigSsh::default();
    for line in text.lines() {
        let (key, value) = line.split_once(' ').unwrap_or((line, ""));
        let value = Some(value.trim().to_string()).filter(|v| !v.is_empty());
        match key {
            "core.sshcommand" => found.command = value,
            "ssh.variant" => found.variant = value,
            _ => {}
        }
    }
    found
}

/// Apply the non-interactive environment to a `git` child in `cwd` when the
/// mode is on. In the process-wide mode (the TUI), an ssh program with no
/// prompt-free form loses its controlling terminal instead, so a prompt it
/// would draw fails at once rather than hang the UI.
fn apply_noninteractive_env(cmd: &mut Command, cwd: Option<&Path>) {
    if !noninteractive_here() {
        return;
    }
    let ssh = ssh_setup(cwd);
    for (k, v) in noninteractive_env_pairs(&ssh) {
        cmd.env(k, v);
    }
    if must_detach(&ssh, is_noninteractive()) {
        detach_from_terminal(cmd);
    }
}

/// Whether a non-interactive `git` child must lose its terminal: only in the
/// process-wide mode, and only when `ssh` has no prompt-free form. A parallel
/// fetch worker keeps it, so Ctrl-C still reaches its children.
// spec: TUI-45
fn must_detach(ssh: &SshSetup, process_wide: bool) -> bool {
    process_wide && prompt_free_ssh(ssh, "").is_none()
}

/// Run `cmd` in a new session with no controlling terminal, so nothing it
/// spawns can open `/dev/tty` to prompt (TUI-45). Its stdin is null.
// spec: TUI-45
fn detach_from_terminal(cmd: &mut Command) {
    cmd.stdin(std::process::Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        // SAFETY: `setsid` is async-signal-safe and touches no Rust state; it
        // only detaches the child from the parent's session and terminal.
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }
}

/// The env pairs for a `git` child run while a spinner may be drawn (PRG-6):
/// the non-interactive pairs without the short `ConnectTimeout`, since the
/// attempt is retried with prompts on rather than failed, and a slow host
/// should not turn into a timeout.
// spec: PRG-6
fn batch_env_pairs(ssh: &SshSetup) -> Vec<(&'static str, String)> {
    prompt_free_env(ssh, "-o BatchMode=yes")
}

/// Run `attempt`, first with prompts off when `batch` is set; a failure that
/// stands in for a prompt git was not allowed to show is retried once with
/// prompts on and the spinner cleared (PRG-6).
// spec: PRG-6
fn with_prompt_retry<T>(batch: bool, mut attempt: impl FnMut(bool) -> Result<T>) -> Result<T> {
    match attempt(batch) {
        Err(e) if batch && is_suppressed_prompt_failure(&e) => {
            crate::progress::suspend(|| attempt(false))
        }
        r => r,
    }
}

/// The spinner label for a `git` subcommand that talks to the remote, or
/// `None` for a local one (PRG-4).
// spec: PRG-4
fn network_label(url: &str, args: &[&str]) -> Option<String> {
    let verb = match args.first().copied()? {
        "clone" => "cloning",
        "fetch" => "fetching",
        "ls-remote" => "listing tags of",
        _ => return None,
    };
    Some(format!("{verb} {url}"))
}

/// Run `git <args>` in `cwd`, returning trimmed stdout on success. A call
/// that reaches the remote shows a progress step (PRG-4), and while progress
/// is on it runs with prompts off first (PRG-6).
fn run(url: &str, cwd: Option<&Path>, args: &[&str]) -> Result<String> {
    let label = network_label(url, args);
    // A local subcommand never prompts, so only a remote one gets the
    // prompt-free env.
    let remote = label.is_some();
    let batch = remote && crate::progress::enabled() && !noninteractive_here();
    let _step = label.map(|label| crate::progress::step_if_idle(|| label));
    with_prompt_retry(batch, |batch| exec(url, cwd, args, remote, batch))
}

/// The env pairs that append `core.fsmonitor=false` as config entry `count`
/// (the `GIT_CONFIG_COUNT` already set), raising the count by one (CLI-268).
// spec: CLI-268
fn fsmonitor_off_env(count: usize) -> [(String, String); 3] {
    [
        (
            format!("GIT_CONFIG_KEY_{count}"),
            "core.fsmonitor".to_string(),
        ),
        (format!("GIT_CONFIG_VALUE_{count}"), "false".to_string()),
        ("GIT_CONFIG_COUNT".to_string(), (count + 1).to_string()),
    ]
}

/// One `git <args>` run. A `remote` one gets the non-interactive env when
/// that mode is on; `batch` applies [`batch_env_pairs`].
fn exec(url: &str, cwd: Option<&Path>, args: &[&str], remote: bool, batch: bool) -> Result<String> {
    let mut cmd = Command::new("git");
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    cmd.args(args);
    // spec: CLI-268 -- a working tree mind did not create (`review <path>`)
    // can name a command in its own `.git/config`; `core.fsmonitor` is the one
    // a read-only call like `ls-files` runs. Set through the environment,
    // after any pairs already there, so the argv stays `git <args>`.
    for (k, v) in fsmonitor_off_env(crate::settings::Env.git_config_count()) {
        cmd.env(k, v);
    }
    // spec: POL-70 -- on every git child, not only the remote verbs: a local
    // checkout can still fetch (submodules, a partial clone's missing blobs).
    if FORBID_INSECURE_TRANSPORT.load(Ordering::Relaxed) {
        let existing = crate::settings::Env.git_allow_protocol();
        cmd.env("GIT_ALLOW_PROTOCOL", allowed_protocols(existing.as_deref()));
    }
    if remote {
        apply_noninteractive_env(&mut cmd, cwd);
    }
    if batch {
        for (k, v) in batch_env_pairs(&ssh_setup(cwd)) {
            cmd.env(k, v);
        }
    }

    let output = match cmd.output() {
        Ok(o) => o,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(MindError::GitNotFound),
        Err(e) => {
            return Err(MindError::Git {
                url: url.to_string(),
                args: args.iter().map(|s| s.to_string()).collect(),
                status: None,
                stderr: e.to_string(),
            });
        }
    };

    if !output.status.success() {
        return Err(MindError::Git {
            url: url.to_string(),
            args: args.iter().map(|s| s.to_string()).collect(),
            status: Some(output.status),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
        });
    }

    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// Clone `url` into `dest` at the point specified by `pin` (CLI-18), shallow
/// (DSC-118), then deepen it when the checked-out `mind.toml` declares
/// `[source] history = "full"` (DSC-120). For a clone that persists as a
/// melded source; a throwaway clone uses [`clone_shallow_at`].
pub fn clone_at(url: &str, dest: &Path, pin: &Pin) -> Result<()> {
    clone_shallow_at(url, dest, pin)?;
    deepen_if_declared(url, dest)
}

/// Clone `url` into `dest` at `pin` at depth 1 (DSC-118), ignoring any
/// `[source] history` declaration. For throwaway clones (`review`, the TUI
/// preview) that only read the checked-out tree.
///
/// - `DefaultBranch` — shallow clone of the remote default branch.
/// - `FollowBranch(b)` — shallow clone with `--branch <b>`.
/// - `Tag(t)` — shallow clone with `--branch <t>` (git accepts tag names here).
/// - `Ref(sha)` — shallow clone of the default branch, then a depth-1 fetch of
///   the commit itself (falling back to the full history when the remote
///   refuses a fetch by sha), then check it out.
pub fn clone_shallow_at(url: &str, dest: &Path, pin: &Pin) -> Result<()> {
    reject_pin_refspec(pin)?;
    let dest_str = dest.to_string_lossy().into_owned();
    match pin {
        Pin::DefaultBranch => {
            // spec: DSC-66 - insert `--` before the URL so a URL beginning
            // with `-` is not parsed as a git option.
            run(url, None, &["clone", "--depth", "1", "--", url, &dest_str])?;
        }
        Pin::FollowBranch(branch) => {
            // --branch consumes its next argument as a value, not a positional,
            // so it is already safe.  Validate anyway (DSC-66) so a bad value
            // is caught at parse time before reaching any subprocess.
            // `--` before the URL guards the URL positional (DSC-66).
            // spec: DSC-122 -- `--branch` takes a short name, so a value
            // spelled `refs/heads/<name>` is passed as `<name>`.
            let remote_ref = pin_refs(branch, true)?.remove(0);
            let short = remote_ref
                .strip_prefix("refs/heads/")
                .unwrap_or(&remote_ref);
            run(
                url,
                None,
                &[
                    "clone", "--depth", "1", "--branch", short, "--", url, &dest_str,
                ],
            )?;
        }
        Pin::Tag(tag) => {
            // git clone accepts a tag name as the --branch argument (value, not
            // positional).  Validate (DSC-66) for the same reason as above.
            // `--` before the URL guards the URL positional (DSC-66).
            run(
                url,
                None,
                &[
                    "clone", "--depth", "1", "--branch", tag, "--", url, &dest_str,
                ],
            )?;
            settle_on_tag(url, dest, tag)?;
        }
        Pin::Ref(sha) => {
            // spec: DSC-118 -- clone the default branch's tip at depth 1, then
            // fetch the pinned commit by itself (`ensure_commit`), rather than
            // the whole history.
            //
            // `git checkout <commit>` does not accept `--` before the commit
            // argument (that form means "path operands follow"). Injection
            // safety is provided by `validate_ref_value` at parse time (DSC-66),
            // which rejects any value starting with `-` before it reaches here.
            // `--` before the URL guards the URL positional (DSC-66).
            run(url, None, &["clone", "--depth", "1", "--", url, &dest_str])?;
            let target = ensure_commit(url, dest, sha)?;
            run(url, Some(dest), &["checkout", &target])?;
        }
        Pin::Version(v) => {
            // The caller resolves the range to a release tag first (VER-40);
            // the checkout is then a tag clone.
            let tag = resolved_tag(url, v)?;
            run(
                url,
                None,
                &[
                    "clone", "--depth", "1", "--branch", tag, "--", url, &dest_str,
                ],
            )?;
            settle_on_tag(url, dest, tag)?;
        }
    }
    Ok(())
}

/// Make sure a fresh `clone --branch <tag>` at `dir` sits on the tag (CLI-18,
/// DSC-122). `--branch` prefers a branch of the same name, so when the remote
/// has both, the clone holds the branch: fetch the tag by its qualified name
/// and detach onto its commit. The usual case, where the clone already sits on
/// the tag, fetches nothing.
// spec: DSC-122
fn settle_on_tag(url: &str, dir: &Path, tag: &str) -> Result<()> {
    let object = format!("refs/tags/{tag}^{{commit}}");
    let head = run(url, Some(dir), &["rev-parse", "HEAD"])?;
    if run(url, Some(dir), &["rev-parse", "--verify", "-q", &object]).is_ok_and(|s| s == head) {
        return Ok(());
    }
    fetch(
        url,
        dir,
        &[
            "--force",
            "origin",
            "--",
            &format!("+refs/tags/{tag}:refs/tags/{tag}"),
        ],
    )?;
    let sha = run(url, Some(dir), &["rev-parse", "--verify", &object])?;
    run(url, Some(dir), &["checkout", "-q", "--detach", &sha]).map(|_| ())
}

/// The release tag a version pin resolved to. Unresolved is a caller bug, but
/// it surfaces as an error rather than a panic.
///
/// The tag name came from the remote's own ref list (or a saved registry), so it
/// gets the checks a typed pin gets (DSC-66, DSC-122) before it is formatted
/// into a refspec: no leading `-`, no control or whitespace character, no `:`
/// or `*`.
// spec: DSC-66 DSC-122
fn resolved_tag<'a>(url: &str, v: &'a crate::source::VersionPin) -> Result<&'a str> {
    let tag = v
        .tag
        .as_deref()
        .ok_or_else(|| MindError::NoMatchingRelease {
            source_name: url.to_string(),
            range: v.range.clone(),
            highest: v.highest.clone(),
        })?;
    validate_ref_value(tag)?;
    reject_refspec_syntax(tag)?;
    Ok(tag)
}

/// Clone `url` into `dest` at the default branch, the same as `clone_at` with
/// `Pin::DefaultBranch` (so a `history = "full"` declaration is honored).
pub fn clone(url: &str, dest: &Path) -> Result<()> {
    clone_at(url, dest, &Pin::DefaultBranch)
}

/// Whether the clone at `dir` is shallow (`rev-parse
/// --is-shallow-repository`). A failed check reads as shallow, which keeps
/// the fetch at depth 1 (the default) rather than pulling the full history.
fn is_shallow(url: &str, dir: &Path) -> bool {
    run(url, Some(dir), &["rev-parse", "--is-shallow-repository"]).map_or(true, |s| s != "false")
}

/// The depth arguments for a fetch into the clone at `dir` (DSC-119):
/// `--depth 1` while the clone is shallow, none once it holds the complete
/// history, so a fetch never truncates history the clone already has.
// spec: DSC-119
fn fetch_depth(url: &str, dir: &Path) -> &'static [&'static str] {
    if is_shallow(url, dir) {
        &["--depth", "1"]
    } else {
        &[]
    }
}

/// `git fetch <depth> <rest>` in `dir`, with the depth from [`fetch_depth`].
fn fetch(url: &str, dir: &Path, rest: &[&str]) -> Result<String> {
    let mut args: Vec<&str> = vec!["fetch"];
    args.extend_from_slice(fetch_depth(url, dir));
    args.extend_from_slice(rest);
    run(url, Some(dir), &args)
}

/// Make sure the commit `rev` names is in the clone at `dir` (DSC-118,
/// DSC-119), returning the revision to check out. `rev` is usually a sha, but
/// a `--pin <ref>` freeze (CLI-200) resolves a branch or tag name through the
/// same path. A commit already present is not fetched (a sha is immutable).
/// Otherwise it is fetched by itself; a remote that refuses that fetch gets a
/// full-history fetch of every branch and tag instead ([`fetch_all_history`]).
///
/// A name is fetched only as `refs/tags/<name>` or `refs/heads/<name>`
/// ([`pin_refs`]), never through git's own name lookup, and a hex prefix
/// resolves only to a commit, never to a ref spelled the same (DSC-122). The
/// result is always a full sha.
// spec: DSC-118 DSC-119 DSC-122
fn ensure_commit(url: &str, dir: &Path, rev: &str) -> Result<String> {
    if is_sha_prefix(rev) {
        if let Some(sha) = commit_with_prefix(url, dir, rev)? {
            return Ok(sha);
        }
        fetch_all_history(url, dir)?;
        return commit_with_prefix(url, dir, rev)?.ok_or_else(|| MindError::InvalidRef {
            value: rev.to_string(),
            reason: format!(
                "no commit on the remote's branches or tags starts with it (to pin a \
                 branch or tag with this name, use refs/heads/{rev} or refs/tags/{rev})"
            ),
        });
    }
    let object = format!("{rev}^{{commit}}");
    if is_full_sha(rev) {
        if run(url, Some(dir), &["cat-file", "-e", &object]).is_err() {
            if fetch(url, dir, &["origin", "--", rev]).is_err() {
                fetch_all_history(url, dir)?;
            }
            run(url, Some(dir), &["cat-file", "-e", &object])?;
        }
        return Ok(rev.to_string());
    }
    let refs = pin_refs(rev, false)?;
    if run(url, Some(dir), &["cat-file", "-e", &object]).is_ok() {
        return run(url, Some(dir), &["rev-parse", "--verify", &object]);
    }
    for remote_ref in &refs {
        if fetch(url, dir, &["origin", "--", remote_ref]).is_ok() {
            return run(url, Some(dir), &["rev-parse", "FETCH_HEAD^{commit}"]);
        }
    }
    // Not a plain branch or tag (e.g. `main~1`): resolve it against the
    // remote's branches and tags, the only refs the fallback fetches.
    fetch_all_history(url, dir)?;
    run(url, Some(dir), &["rev-parse", "--verify", &object])
}

/// Fetch the complete history of every branch and tag into the clone at `dir`
/// (`--unshallow` when shallow). The explicit refspecs matter: a depth-1 clone
/// is single-branch, so a plain `fetch origin` would miss a commit that only
/// another branch or a tag reaches.
fn fetch_all_history(url: &str, dir: &Path) -> Result<()> {
    let mut args: Vec<&str> = vec!["fetch"];
    if is_shallow(url, dir) {
        args.push("--unshallow");
    }
    args.extend_from_slice(&[
        "origin",
        "--",
        "+refs/heads/*:refs/remotes/origin/*",
        "+refs/tags/*:refs/tags/*",
    ]);
    run(url, Some(dir), &args).map(|_| ())
}

/// Whether `rev` is a full commit sha (40 hex digits, or 64 for SHA-256).
fn is_full_sha(rev: &str) -> bool {
    matches!(rev.len(), 40 | 64) && rev.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Whether `rev` is an abbreviated commit sha: 4 (git's minimum) to 39 hex
/// digits (DSC-122).
fn is_sha_prefix(rev: &str) -> bool {
    (4..40).contains(&rev.len()) && rev.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The one commit in the clone at `dir` whose sha starts with `prefix`,
/// looked up among objects only (`rev-parse --disambiguate`), so a ref named
/// like the prefix never stands in for it (DSC-122). `None` when no commit
/// matches; an error when more than one does.
fn commit_with_prefix(url: &str, dir: &Path, prefix: &str) -> Result<Option<String>> {
    let arg = format!("--disambiguate={prefix}");
    let objects = run(url, Some(dir), &["rev-parse", &arg]).unwrap_or_default();
    let commits: Vec<&str> = objects
        .lines()
        .filter(|o| run(url, Some(dir), &["cat-file", "-t", o]).is_ok_and(|t| t == "commit"))
        .collect();
    match commits.as_slice() {
        [] => Ok(None),
        [one] => Ok(Some((*one).to_string())),
        _ => Err(MindError::InvalidRef {
            value: prefix.to_string(),
            reason: "more than one commit starts with it; pin the full sha".to_string(),
        }),
    }
}

/// The remote refs a pin's name may be fetched as (DSC-122): a branch
/// (`refs/heads/<name>`) or a tag (`refs/tags/<name>`), never another
/// namespace such as GitHub's `refs/pull/<n>/head`. A `ref` pin tries the tag
/// first, the order git's own lookup uses; a `follow-branch` pin asks only for
/// the branch. A value already spelled `refs/heads/...` or `refs/tags/...` is
/// used as given. Any other `refs/...` value, or one holding refspec syntax
/// (`:`, `*`), is an `InvalidRef` error.
// spec: DSC-122
fn pin_refs(name: &str, branch_only: bool) -> Result<Vec<String>> {
    let invalid = |reason: &str| MindError::InvalidRef {
        value: name.to_string(),
        reason: reason.to_string(),
    };
    reject_refspec_syntax(name)?;
    if branch_only && name.starts_with("refs/tags/") {
        return Err(invalid("a follow-branch pin names a branch, not a tag"));
    }
    if name.starts_with("refs/heads/") || name.starts_with("refs/tags/") {
        return Ok(vec![name.to_string()]);
    }
    if name.starts_with("refs/") {
        return Err(invalid(
            "a pin may name only refs/heads/<branch> or refs/tags/<tag>",
        ));
    }
    Ok(if branch_only {
        vec![format!("refs/heads/{name}")]
    } else {
        vec![format!("refs/tags/{name}"), format!("refs/heads/{name}")]
    })
}

/// [`reject_refspec_syntax`] for the value of a branch, tag, or `ref` pin, run
/// before a clone or sync touches the remote, so a refused value leaves no
/// partial clone behind.
fn reject_pin_refspec(pin: &Pin) -> Result<()> {
    match pin {
        Pin::FollowBranch(name) | Pin::Tag(name) | Pin::Ref(name) => reject_refspec_syntax(name),
        Pin::DefaultBranch | Pin::Version(_) => Ok(()),
    }
}

/// Refuse a pin value holding refspec syntax (DSC-122): `:` would turn a
/// fetch into `src:dst` and `*` into a pattern.
// spec: DSC-122
fn reject_refspec_syntax(name: &str) -> Result<()> {
    if name.contains([':', '*']) {
        return Err(MindError::InvalidRef {
            value: name.to_string(),
            reason: "a pin names a branch, tag, or commit; ':' and '*' are refspec syntax"
                .to_string(),
        });
    }
    Ok(())
}

/// Whether the tree checked out at `dir` declares `[source] history = "full"`
/// (DSC-120). An unreadable or invalid `mind.toml` reads as not declaring it:
/// the scan that follows reports the file's error.
fn declares_full_history(dir: &Path) -> bool {
    matches!(
        crate::discovery::mindfile::MindToml::load(dir),
        Ok(Some(t)) if t.source.history == Some(crate::discovery::mindfile::History::Full)
    )
}

/// Deepen the clone at `dir` to its complete history when its checked-out
/// `mind.toml` declares `history = "full"` and the clone is still shallow
/// (DSC-120). Once deepened, later fetches keep it complete (DSC-119).
// spec: DSC-120
fn deepen_if_declared(url: &str, dir: &Path) -> Result<()> {
    if declares_full_history(dir) {
        deepen(url, dir)?;
    }
    Ok(())
}

/// Deepen the clone at `dir` to its complete history (`fetch --unshallow`); a
/// no-op on a clone that is already complete. Used for the source's own
/// declaration (DSC-120) and the consumer's `meld --full-history` (DSC-121).
// spec: DSC-120 DSC-121
pub fn deepen(url: &str, dir: &Path) -> Result<()> {
    if is_shallow(url, dir) {
        run(url, Some(dir), &["fetch", "--unshallow", "origin"])?;
    }
    Ok(())
}

/// Resolve an existing clone against `pin` (CLI-55):
///
/// - `DefaultBranch` — fetch origin's default branch, reset to it.
/// - `FollowBranch(b)` — fetch that branch, reset to it.
/// - `Tag(t)` — force-fetch tags so a re-pointed tag is picked up, then reset
///   to the tag.
/// - `Ref(sha)` — fetch the pinned sha only when the clone does not already
///   hold it (DSC-119), then reset to the sha.  The recorded commit stays at
///   `sha` unless the caller changes the pin.
///
/// Fetches are depth 1 while the clone is shallow and full once it is
/// complete (DSC-119); afterwards a `history = "full"` declaration in the
/// checked-out tree deepens a shallow clone (DSC-120).
pub fn sync_to_pin(url: &str, dir: &Path, pin: &Pin) -> Result<()> {
    sync_to_pin_shallow(url, dir, pin)?;
    deepen_if_declared(url, dir)
}

fn sync_to_pin_shallow(url: &str, dir: &Path, pin: &Pin) -> Result<()> {
    reject_pin_refspec(pin)?;
    match pin {
        Pin::DefaultBranch => {
            fetch(url, dir, &["origin"])?;
            // Reset to whatever origin's HEAD points at.
            let head = run(url, Some(dir), &["rev-parse", "origin/HEAD"]).or_else(|_| {
                // Some remotes don't advertise origin/HEAD after a shallow fetch.
                run(url, Some(dir), &["rev-parse", "FETCH_HEAD"])
            })?;
            // `head` is the output of rev-parse (a full SHA), not user input.
            // `git reset --hard` does not accept `--` before the commit argument
            // (that form switches to path mode); injection safety here relies on
            // the value being a raw hex SHA from rev-parse, not user-supplied.
            run(url, Some(dir), &["reset", "--hard", &head])?;
        }
        Pin::FollowBranch(branch) => {
            // Insert `--` after `origin` so the branch name is always treated as
            // a refspec operand, never as an option (DSC-66). This is the correct
            // end-of-options form for `git fetch`. The branch is fetched by
            // its qualified name so it cannot match another namespace (DSC-122).
            let remote_ref = pin_refs(branch, true)?.remove(0);
            fetch(url, dir, &["origin", "--", &remote_ref])?;
            // FETCH_HEAD is an internal git ref, not user-supplied.
            run(url, Some(dir), &["reset", "--hard", "FETCH_HEAD"])?;
        }
        Pin::Tag(tag) => {
            // Force-fetch tags so a re-pointed tag moves the local ref.
            // The refspec `+refs/tags/{tag}:refs/tags/{tag}` already encodes the
            // tag name inside a fixed-prefix string; the `--` before the refspec
            // guards the positional argument position (DSC-66). Depth 1 while
            // the clone is shallow (DSC-119). `reject_pin_refspec` above has
            // refused a `*` (a pattern) or `:` (a second destination).
            fetch(
                url,
                dir,
                &[
                    "--force",
                    "origin",
                    "--",
                    &format!("+refs/tags/{tag}:refs/tags/{tag}"),
                ],
            )?;
            // `git reset --hard <tree-ish>`: the commit argument is positional
            // and NOT preceded by `--` because that form means "paths follow",
            // not "end of options". Injection safety is from `validate_ref_value`
            // at parse time (DSC-66), which rejects any value starting with `-`.
            // spec: DSC-122 -- the qualified name, so git's name lookup cannot
            // pick another ref spelled the same.
            run(
                url,
                Some(dir),
                &["reset", "--hard", &format!("refs/tags/{tag}^{{commit}}")],
            )?;
        }
        Pin::Ref(sha) => {
            // spec: DSC-119 -- a sha is immutable, so a clone that already
            // holds it needs no fetch; otherwise fetch just that commit.
            let target = ensure_commit(url, dir, sha)?;
            // Same as Tag: no `--` before the commit; injection safety comes
            // from `validate_ref_value` at parse time (DSC-66).
            run(url, Some(dir), &["reset", "--hard", &target])?;
        }
        Pin::Version(v) => {
            // The caller has already resolved the range and decided whether a
            // moved tag may be followed (VER-44); this only moves to the tag.
            let tag = resolved_tag(url, v)?;
            fetch(
                url,
                dir,
                &[
                    "--force",
                    "origin",
                    "--",
                    &format!("+refs/tags/{tag}:refs/tags/{tag}"),
                ],
            )?;
            // spec: DSC-122
            run(
                url,
                Some(dir),
                &["reset", "--hard", &format!("refs/tags/{tag}^{{commit}}")],
            )?;
        }
    }
    Ok(())
}

/// List the remote's tags as `(tag, commit)` pairs (VER-40). The shallow
/// clones `mind` makes carry no tag list, so this asks the remote directly. An
/// annotated tag is reported at the commit it peels to (`<tag>^{}`).
// spec: VER-40
pub fn ls_remote_tags(url: &str) -> Result<Vec<(String, String)>> {
    let out = run(url, None, &["ls-remote", "--tags", "--", url])?;
    let mut tags: Vec<(String, String)> = Vec::new();
    for line in out.lines() {
        let Some((sha, name)) = line.split_once('\t') else {
            continue;
        };
        let Some(name) = name.strip_prefix("refs/tags/") else {
            continue;
        };
        match name.strip_suffix("^{}") {
            // The peeled line follows its tag object's line; it wins.
            Some(tag) => match tags.iter_mut().find(|(t, _)| t == tag) {
                Some(entry) => entry.1 = sha.to_string(),
                None => tags.push((tag.to_string(), sha.to_string())),
            },
            None => tags.push((name.to_string(), sha.to_string())),
        }
    }
    Ok(tags)
}

/// The text of `mind.toml` at the remote default branch's tip, fetched into
/// the clone at `dir` without moving its checkout (VER-3). `None` when the tip
/// has no `mind.toml`. Size-capped like every other metadata read (DSC-91).
// spec: VER-3
pub fn default_branch_mind_toml(url: &str, dir: &Path) -> Result<Option<String>> {
    fetch(url, dir, &["origin", "HEAD"])?;
    let Ok(size) = run(url, Some(dir), &["cat-file", "-s", "FETCH_HEAD:mind.toml"]) else {
        return Ok(None);
    };
    let limit = crate::limits::metadata_size_limit();
    if size.parse::<u64>().map_or(true, |n| n > limit) {
        return Err(MindError::MetadataTooLarge {
            path: Path::new(url).join("mind.toml"),
            limit,
        });
    }
    run(
        url,
        Some(dir),
        &["cat-file", "blob", "FETCH_HEAD:mind.toml"],
    )
    .map(Some)
}

/// The message of release tag `tag`, fetched into the clone at `dir` without
/// moving its checkout (VER-64). `None` for a lightweight tag. The signature
/// block of a signed tag is left out, and the message is size-capped like
/// other metadata reads (DSC-91). The caller sanitizes it before printing.
// spec: VER-64
pub fn tag_annotation(url: &str, dir: &Path, tag: &str) -> Result<Option<String>> {
    validate_ref_value(tag)?;
    let tag_ref = format!("refs/tags/{tag}");
    fetch(
        url,
        dir,
        &["--force", "origin", "--", &format!("+{tag_ref}:{tag_ref}")],
    )?;
    if run(url, Some(dir), &["cat-file", "-t", &tag_ref])? != "tag" {
        return Ok(None);
    }
    let limit = crate::limits::metadata_size_limit();
    let size = run(url, Some(dir), &["cat-file", "-s", &tag_ref])?;
    if size.parse::<u64>().map_or(true, |n| n > limit) {
        return Err(MindError::MetadataTooLarge {
            path: Path::new(url).join(&tag_ref),
            limit,
        });
    }
    let text = run(
        url,
        Some(dir),
        &[
            "for-each-ref",
            "--format=%(contents:subject)%0a%0a%(contents:body)",
            &tag_ref,
        ],
    )?;
    Ok((!text.is_empty()).then_some(text))
}

/// The text of `mind.toml` at release tag `tag` (VER-41), or `None` when that
/// release has none. A clone (`fetch`) gets the tag from origin first, without
/// moving its checkout; a local working tree already holds it and is left
/// untouched. Size-capped like other metadata reads (DSC-91).
// spec: VER-41
pub fn tag_mind_toml(url: &str, dir: &Path, tag: &str, fetch: bool) -> Result<Option<String>> {
    validate_ref_value(tag)?;
    let tag_ref = format!("refs/tags/{tag}");
    if fetch {
        self::fetch(
            url,
            dir,
            &["--force", "origin", "--", &format!("+{tag_ref}:{tag_ref}")],
        )?;
    }
    let spec = format!("{tag_ref}:mind.toml");
    let Ok(size) = run(url, Some(dir), &["cat-file", "-s", &spec]) else {
        return Ok(None);
    };
    let limit = crate::limits::metadata_size_limit();
    if size.parse::<u64>().map_or(true, |n| n > limit) {
        return Err(MindError::MetadataTooLarge {
            path: Path::new(url).join(&spec),
            limit,
        });
    }
    run(url, Some(dir), &["cat-file", "blob", &spec]).map(Some)
}

/// Resolve the current HEAD commit sha of a clone.
pub fn head_commit(url: &str, dir: &Path) -> Result<String> {
    run(url, Some(dir), &["rev-parse", "HEAD"])
}

/// Put a clone back on `sha`, a commit it was on before a move. The object is
/// already local, so nothing is fetched, and a tag moved upstream since cannot
/// redirect it.
pub fn reset_to_commit(url: &str, dir: &Path, sha: &str) -> Result<()> {
    // `reset --hard` takes no `--` before a commit; the value comes from the
    // registry, so reject anything shaped like an option (DSC-66).
    validate_ref_value(sha)?;
    run(url, Some(dir), &["reset", "--hard", sha]).map(|_| ())
}

/// Initialize a new git repository at `dir`, creating the directory if absent.
pub fn git_init(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir).map_err(|e| crate::error::MindError::io(dir, e))?;
    run(&dir.to_string_lossy(), Some(dir), &["init", "-q"])?;
    // Set minimal identity so commits work without a global git config.
    run(
        &dir.to_string_lossy(),
        Some(dir),
        &["config", "user.email", "mind@local"],
    )?;
    run(
        &dir.to_string_lossy(),
        Some(dir),
        &["config", "user.name", "mind"],
    )?;
    Ok(())
}

/// Return `true` when `dir` is inside a git repository (i.e. `git rev-parse
/// --git-dir` succeeds). Used to validate absorb destinations (ABS-5).
pub fn is_repo(dir: &Path) -> bool {
    run(
        &dir.to_string_lossy(),
        Some(dir),
        &["rev-parse", "--git-dir"],
    )
    .is_ok()
}

/// Whether git tracks `file` in the repo at `repo`, i.e. whether the file would
/// appear in a fresh clone. Used by `review` to catch tooling that resolves in
/// the author's working tree but is gitignored/unadded and so ships broken
/// (CLI-190). Returns `true` (treat as shippable, do not flag) when `repo` is not
/// a git repository, git is unavailable, or the paths cannot be resolved, so the
/// check only ever fires on a real, assessable repo.
pub fn is_tracked(repo: &Path, file: &Path) -> bool {
    if !is_repo(repo) {
        return true;
    }
    // Resolve both to absolute and take the repo-relative path as the pathspec,
    // so a relative `repo`/`file` (e.g. `mind review ./src`) is not misread
    // relative to git's own working directory. `file` must exist on disk (callers
    // only ask about present files), so canonicalize succeeds.
    let (Ok(repo_abs), Ok(file_abs)) = (repo.canonicalize(), file.canonicalize()) else {
        return true;
    };
    let Ok(rel) = file_abs.strip_prefix(&repo_abs) else {
        return true;
    };
    // `ls-files --error-unmatch` exits 0 iff the path is tracked.
    run(
        &repo_abs.to_string_lossy(),
        Some(&repo_abs),
        &["ls-files", "--error-unmatch", "--", &rel.to_string_lossy()],
    )
    .is_ok()
}

/// Stage and commit only `path` (relative to `dir`) with `message`, leaving any
/// other staged or unstaged change in the repo as it was (ABS-13). Errors when
/// `path` has nothing to commit.
pub fn commit_path(dir: &Path, path: &Path, message: &str) -> Result<()> {
    let rel = path.to_string_lossy();
    let label = dir.to_string_lossy();
    run(&label, Some(dir), &["add", "-A", "--", &rel])?;
    // With a pathspec, `git commit` records only those paths (`--only`), so
    // whatever else the user had staged stays staged and uncommitted.
    run(
        &label,
        Some(dir),
        &["commit", "-m", message, "--only", "--", &rel],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests;
