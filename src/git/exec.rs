//! Running git commands.

use super::*;

/// The spinner label for a `git` subcommand that talks to the remote, or
/// `None` for a local one (PRG-4).
// spec: PRG-4
pub(super) fn network_label(url: &str, args: &[&str]) -> Option<String> {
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
pub(super) fn run(url: &str, cwd: Option<&Path>, args: &[&str]) -> Result<String> {
    let label = network_label(url, args);
    // A local subcommand never prompts, so only a remote one gets the
    // prompt-free env.
    let remote = label.is_some();
    let batch = remote && crate::progress::enabled() && !noninteractive_here();
    let _step = label.map(|label| crate::progress::step_if_idle(|| label));
    with_prompt_retry(batch, |batch| exec(url, cwd, args, remote, batch))
}

/// The git settings every `git` child runs with, whatever the user's config
/// says: `core.fsmonitor` names a command a read-only call would run (CLI-268),
/// and `clone.defaultRemoteName` renames the `origin` that fetches ask for
/// (CLI-280).
// spec: CLI-268 CLI-280
const FORCED_CONFIG: [(&str, &str); 2] = [
    ("core.fsmonitor", "false"),
    ("clone.defaultRemoteName", "origin"),
];

/// The env pairs that append [`FORCED_CONFIG`] after the `count` config entries
/// already set (`GIT_CONFIG_COUNT`), raising the count to match.
pub(super) fn forced_config_env(count: usize) -> Vec<(String, String)> {
    let mut env = Vec::new();
    for (i, (key, value)) in FORCED_CONFIG.iter().enumerate() {
        let n = count + i;
        env.push((format!("GIT_CONFIG_KEY_{n}"), key.to_string()));
        env.push((format!("GIT_CONFIG_VALUE_{n}"), value.to_string()));
    }
    let total = count + FORCED_CONFIG.len();
    env.push(("GIT_CONFIG_COUNT".to_string(), total.to_string()));
    env
}

/// One `git <args>` run. A `remote` one gets the non-interactive env when
/// that mode is on; `batch` applies [`batch_env_pairs`].
pub(super) fn exec(
    url: &str,
    cwd: Option<&Path>,
    args: &[&str],
    remote: bool,
    batch: bool,
) -> Result<String> {
    let mut cmd = Command::new("git");
    leave_caller_repo(&mut cmd);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    cmd.args(args);
    // spec: CLI-268 -- a working tree mind did not create (`review <path>`)
    // can name a command in its own `.git/config`; `core.fsmonitor` is the one
    // a read-only call like `ls-files` runs. Set through the environment,
    // after any pairs already there, so the argv stays `git <args>`.
    for (k, v) in forced_config_env(crate::settings::Env.git_config_count()) {
        cmd.env(k, v);
    }
    // spec: CLI-272 -- failures are classified by their text (`classify.rs`),
    // so ask for it untranslated. `LANGUAGE` selects gettext's catalog alone;
    // `LC_ALL` would also change the character set a credential helper or
    // askpass program sees.
    cmd.env("LANGUAGE", "en");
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
