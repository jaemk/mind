//! Non-interactive and SSH environment setup.

use super::*;

/// The variables that tie a `git` command to one repository, whatever directory
/// it runs in (`git rev-parse --local-env-vars`, less the config ones). Git
/// exports some of them to its hooks.
const CALLER_REPO_VARS: [&str; 15] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_QUARANTINE_PATH",
    "GIT_SHALLOW_FILE",
    "GIT_GRAFT_FILE",
    "GIT_REPLACE_REF_BASE",
    "GIT_NO_REPLACE_OBJECTS",
    "GIT_NAMESPACE",
    "GIT_PREFIX",
    "GIT_CONFIG",
];

/// Keep the repository `mind` was started from out of `cmd`'s environment, so a
/// git command in it acts on the directory it runs in. Without this, `mind`
/// started by a git hook would check a source out into the user's index.
// spec: CLI-282
pub fn leave_caller_repo(cmd: &mut Command) {
    for var in CALLER_REPO_VARS {
        cmd.env_remove(var);
    }
}

/// When set, every `git` child runs non-interactively: it never prompts on the
/// controlling terminal for credentials, an SSH passphrase, or a host-key
/// confirmation. The TUI turns this on while it owns the terminal so an
/// auth-required remote fails fast with an error instead of hanging the UI on a
/// hidden prompt; the suspended interactive meld (term::with_suspended) turns it
/// back off so a real passphrase/host-key prompt works on the normal terminal.
pub(super) static NONINTERACTIVE: AtomicBool = AtomicBool::new(false);

/// Whether the managed policy forbids cleartext transports (POL-70). Set once
/// by `main` before dispatch; every git child then carries a restricted
/// `GIT_ALLOW_PROTOCOL` (see [`allowed_protocols`]).
pub(super) static FORBID_INSECURE_TRANSPORT: AtomicBool = AtomicBool::new(false);

/// Set the process-wide cleartext-transport restriction (POL-70).
pub fn set_forbid_insecure_transport(on: bool) {
    FORBID_INSECURE_TRANSPORT.store(on, Ordering::Relaxed);
}

/// The transports a git child may use under POL-70: https, ssh, and local
/// paths (`file`), narrowed further by a `GIT_ALLOW_PROTOCOL` the environment
/// already sets, so a stricter value is kept rather than widened.
// spec: POL-70
pub(super) fn allowed_protocols(existing: Option<&str>) -> String {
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
    pub(super) static THREAD_NONINTERACTIVE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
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
pub(super) fn noninteractive_env_pairs(ssh: &SshSetup) -> Vec<(&'static str, String)> {
    prompt_free_env(ssh, "-o BatchMode=yes -o ConnectTimeout=10")
}

/// `GIT_TERMINAL_PROMPT=0`, plus `GIT_SSH_COMMAND` when `ssh` has a
/// prompt-free form; OpenSSH gets `openssh_opts`.
pub(super) fn prompt_free_env(ssh: &SshSetup, openssh_opts: &str) -> Vec<(&'static str, String)> {
    let mut pairs = vec![("GIT_TERMINAL_PROMPT", "0".to_string())];
    if let Some(command) = prompt_free_ssh(ssh, openssh_opts) {
        pairs.push(("GIT_SSH_COMMAND", command));
    }
    pairs
}

/// The ssh command and variant a `git` child would use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SshSetup {
    /// A shell command, as `GIT_SSH_COMMAND` takes it.
    pub(super) command: String,
    /// `GIT_SSH_VARIANT` or `ssh.variant`, when set.
    pub(super) variant: Option<String>,
}

/// `ssh`'s command with prompts off, or `None` to leave it as configured.
/// The variant is git's own: an explicit one other than `auto` wins, else the
/// command's program name. OpenSSH takes `openssh_opts`, plink and putty take
/// `-batch`. TortoisePlink already gets `-batch` from git, and any other
/// program (a wrapper script, `simple`) may not accept either flag, so it is
/// left alone rather than broken.
// spec: PRG-6 TUI-45
pub(super) fn prompt_free_ssh(ssh: &SshSetup, openssh_opts: &str) -> Option<String> {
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
pub(super) fn program_name(command: &str) -> String {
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
pub(super) fn noninteractive_here() -> bool {
    NONINTERACTIVE.load(Ordering::Relaxed) || THREAD_NONINTERACTIVE.with(|c| c.get())
}

/// The ssh setup a `git` child in `cwd` would use, which the non-interactive
/// and batch wrappers extend. Setting `GIT_SSH_COMMAND` overrides
/// `core.sshCommand` and `GIT_SSH`, so the wrapper has to start from whichever
/// of them git would have used, or a configured key or proxy is silently
/// dropped.
pub(super) fn ssh_setup(cwd: Option<&Path>) -> SshSetup {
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
pub(super) fn resolve_ssh_base(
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
pub(super) struct ConfigSsh {
    pub(super) command: Option<String>,
    pub(super) variant: Option<String>,
}

/// The platform null device, a `GIT_DIR` that is never a repository.
#[cfg(windows)]
pub(super) const NULL_DEVICE: &str = "NUL";
#[cfg(not(windows))]
pub(super) const NULL_DEVICE: &str = "/dev/null";

/// [`ConfigSsh`] as a `git` child in `cwd` sees it, in one `git config`
/// call. With no `cwd` (a clone) it is read outside any repository, so only
/// the system and global config count, as for the clone itself.
pub(super) fn config_ssh(cwd: Option<&Path>) -> ConfigSsh {
    config_ssh_in(cwd, &std::env::temp_dir())
}

/// [`config_ssh`] with the no-`cwd` working dir given, so a test can plant a
/// repository there.
pub(super) fn config_ssh_in(cwd: Option<&Path>, outside: &Path) -> ConfigSsh {
    let mut cmd = Command::new("git");
    leave_caller_repo(&mut cmd);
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
pub(super) fn parse_config_ssh(text: &str) -> ConfigSsh {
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
pub(super) fn apply_noninteractive_env(cmd: &mut Command, cwd: Option<&Path>) {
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
pub(super) fn must_detach(ssh: &SshSetup, process_wide: bool) -> bool {
    process_wide && prompt_free_ssh(ssh, "").is_none()
}

/// Run `cmd` in a new session with no controlling terminal, so nothing it
/// spawns can open `/dev/tty` to prompt (TUI-45). Its stdin is null.
// spec: TUI-45
pub(super) fn detach_from_terminal(cmd: &mut Command) {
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
pub(super) fn batch_env_pairs(ssh: &SshSetup) -> Vec<(&'static str, String)> {
    prompt_free_env(ssh, "-o BatchMode=yes")
}

/// Run `attempt`, first with prompts off when `batch` is set; a failure that
/// stands in for a prompt git was not allowed to show is retried once with
/// prompts on and the spinner cleared (PRG-6).
// spec: PRG-6
pub(super) fn with_prompt_retry<T>(
    batch: bool,
    mut attempt: impl FnMut(bool) -> Result<T>,
) -> Result<T> {
    match attempt(batch) {
        Err(e) if batch && is_suppressed_prompt_failure(&e) => {
            crate::progress::suspend(|| attempt(false))
        }
        r => r,
    }
}
