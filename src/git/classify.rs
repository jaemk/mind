//! Ref validation and failure classification.

use super::*;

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
        "too many authentication failures",
        "could not read username",
        "could not read password",
        "the requested url returned error: 401",
        "the requested url returned error: 403",
        "invalid username or password",
        "invalid credentials",
        "http basic: access denied",
        "fatal: unable to authenticate",
    ];
    PATTERNS.iter().any(|p| stderr.contains(p)) || is_ssh_denial(&stderr)
}

/// Whether lowercase `stderr` holds ssh's `permission denied (<methods>)`. The
/// parentheses list every method the server offers, e.g.
/// `(publickey,password)`, so any known one counts.
fn is_ssh_denial(stderr: &str) -> bool {
    const METHODS: &[&str] = &[
        "publickey",
        "password",
        "keyboard-interactive",
        "hostbased",
        "gssapi-with-mic",
        "gssapi-keyex",
    ];
    stderr
        .split("permission denied (")
        .skip(1)
        .filter_map(|rest| rest.split_once(')'))
        .any(|(list, _)| list.split(',').any(|m| METHODS.contains(&m.trim())))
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
        // The owner and repo of a curated source may carry shell
        // metacharacters, so quote the url before offering it for pasting.
        format!("  mind meld {}", crate::sanitize::shell_quote(ssh_url)),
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
