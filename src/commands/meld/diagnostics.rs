//! Prompt answers, failure messages, and the top-level clone-error handler of a meld.

use super::*;

/// Derive a suggested namespace prefix from a source URL or local path.
///
/// Takes the last `/`-separated component and strips any `.git` suffix, so
/// `"https://github.com/foo/bar"` → `"bar"` and `"local/x/y"` → `"y"`.
pub(super) fn suggested_namespace(url: &str) -> String {
    let base = url.split('/').next_back().unwrap_or(url);
    base.strip_suffix(".git").unwrap_or(base).to_string()
}

/// Format a conflict list for the interactive collision prompt (NS-44).
///
/// Each tuple is `(kind, effective_name, existing_source)`. Produces the same
/// bullet style as the `SkillCollision` error for consistency. Item name and
/// source name are stripped of ANSI escapes so a malicious source cannot inject
/// terminal control sequences into the prompt (spec: NS-44).
pub(super) fn format_conflicts_display(conflicts: &[(String, String, String)]) -> String {
    conflicts
        .iter()
        .map(|(k, n, s)| {
            let safe_n = strip_ansi(n);
            let safe_s = strip_ansi(s);
            format!("  {k}:{safe_n} (already installed from '{safe_s}')")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The parsed outcome of a user's response to the NS-44 collision prompt.
pub(in crate::commands) enum CollisionAnswer {
    /// Accept the given prefix (empty string = no prefix, non-empty = custom prefix).
    Prefix(String),
    /// User chose to abort; stop the meld with SkillCollision.
    Abort,
}

/// Parse the user's raw answer to the NS-44 collision prompt (spec: NS-44).
///
/// - Empty (Enter) → accept the pre-populated suggested prefix.
/// - `.` → abort (same outcome as the non-interactive non-TTY path).
/// - Anything else → use as a custom prefix (caller must validate it).
pub(in crate::commands) fn parse_collision_answer(
    answer: &str,
    suggested: &str,
) -> CollisionAnswer {
    let trimmed = answer.trim();
    if trimmed.is_empty() {
        // spec: NS-44 — accepting the suggestion continues under that prefix.
        CollisionAnswer::Prefix(suggested.to_string())
    } else if trimmed == "." {
        // spec: NS-44 — aborting stops meld with a non-zero exit.
        CollisionAnswer::Abort
    } else {
        CollisionAnswer::Prefix(trimmed.to_string())
    }
}

/// Return the display token for a source's manifest origin (MKT-10).
///
/// The token is prepended with a space so it can be concatenated directly into
/// the bracketed metadata string `[commit ns hook origin]`. Returns an empty
/// string when the source has no recorded origin (convention / mind.toml source).
pub(in crate::commands) fn origin_label(origin: Option<ManifestOrigin>) -> String {
    match origin {
        None => String::new(),
        Some(ManifestOrigin::ClaudePlugin) => " origin:claude-plugin".to_string(),
        Some(ManifestOrigin::ClaudeMarketplace) => " origin:claude-marketplace".to_string(),
    }
}

/// Resolve a [`plugin_manifest::MarketplaceEntry`] to the repo spec string
/// needed by `meld_recursive`.
///
/// - `External { spec }`: the spec is used verbatim (passed to `parse_spec`).
/// - `InRepo { path }`: the path is joined onto `clone_dir` to produce an
///   absolute local path, which `parse_spec` recognises as a local source.
/// - `Unsupported`: none (MKT-20).
pub(in crate::commands) fn marketplace_entry_spec(
    entry: &plugin_manifest::MarketplaceEntry,
    clone_dir: &std::path::Path,
) -> Option<String> {
    match &entry.source {
        plugin_manifest::PluginSource::External { spec, .. } => Some(spec.clone()),
        plugin_manifest::PluginSource::InRepo { path } => {
            Some(clone_dir.join(path).to_string_lossy().into_owned())
        }
        plugin_manifest::PluginSource::Unsupported { .. } => None,
    }
}

/// Build the human-readable lines for an auth failure of a nested source, per
/// DSC-69. The first line is always the standard auth-failure line, with
/// `" (skipping)"` appended under the `"skip"` action. When `message` is set it
/// is the second line, shown immediately after.
pub(in crate::commands) fn auth_failure_lines(
    entry_name: &str,
    cfg: &crate::discovery::mindfile::OnAuthFailure,
) -> Vec<String> {
    // spec: DSC-69
    let is_skip = cfg.action == AuthFailureAction::Skip;
    let safe_name = strip_ansi(entry_name);
    let mut lines = vec![format!(
        "unable to meld source {} due to authentication failure{}",
        safe_name,
        if is_skip { " (skipping)" } else { "" }
    )];
    if let Some(msg) = &cfg.message {
        // spec: DSC-69 -- strip ANSI escape sequences and non-printable bytes so
        // a malicious curator message cannot corrupt the terminal.
        let safe_msg = strip_ansi(msg);
        lines.push(safe_msg);
    }
    lines
}

/// Build the human-readable warning lines for a nested source skipped for a
/// non-auth failure, per DSC-79. The entry name and the underlying error are both
/// passed through `strip_ansi` so a malicious remote (via error text) or entry
/// name cannot corrupt the terminal.
pub(in crate::commands) fn clone_failure_lines(entry_name: &str, err: &MindError) -> Vec<String> {
    // spec: DSC-79
    let safe_name = strip_ansi(entry_name);
    let safe_err = strip_ansi(&err.to_string());
    // spec: DSC-79 HOME-5 HOME-10 -- a source that was cloned, or refused
    // before that, says why without blaming the clone.
    let clone_failed = matches!(
        err,
        MindError::Git { .. }
            | MindError::GitNotFound
            | MindError::NotADirectory { .. }
            | MindError::InvalidRef { .. }
            | MindError::NoCommits { .. }
            | MindError::BareRepository { .. }
            | MindError::Io { .. }
    );
    if !clone_failed {
        return vec![format!("  warning: skipping '{safe_name}': {safe_err}")];
    }
    vec![format!(
        "  warning: skipping '{safe_name}': clone failed ({safe_err}), source unavailable"
    )]
}

/// The `skipped` reason for a nested entry that failed with `err` (DSC-79):
/// `home_not_allowed` for a home refusal (HOME-5, HOME-10), else
/// `clone_failure`.
pub(in crate::commands) fn nested_skip_reason(err: &MindError) -> String {
    match err {
        MindError::HomeNotAllowed { .. } => "home_not_allowed".into(),
        _ => "clone_failure".into(),
    }
}

/// Handle a top-level (direct, user-initiated) git clone failure for `meld`.
///
/// In human mode (spec: CLI-180):
/// - Prints git's stderr (sanitized via strip_ansi, spec: CLI-186) so the
///   actual cause is immediately visible.
/// - Under `--verbose` also prints the reconstructed command line and the
///   internal store path; without it those details are suppressed.
/// - Prints auth or proxy remediation hints where applicable (CLI-177, CLI-178).
/// - Returns a `MindError::Git` with args reduced to `["clone"]` and stderr set
///   to `"(git output above)"` so the display does not repeat the store path
///   and never shows the literal `<no stderr>` (CLI-185).
///
/// Under `--json` (spec: CLI-184):
/// - Skips all eprintln output (hints and stderr) so only the JSON envelope
///   appears on stdout; git's stderr is preserved in the returned error so the
///   CLI-181 envelope's `message` field carries the actual cause.
pub(super) fn handle_top_level_clone_err(
    e: MindError,
    ssh_url: Option<String>,
    store_path: &std::path::Path,
    out: crate::render::OutputCtx,
) -> MindError {
    // spec: CLI-184 -- under --json skip all stderr output; preserve the cause
    // so the JSON envelope message is informative.
    if out.json {
        // Keep git's stderr intact; reduce args to hide the internal store path.
        return match e {
            MindError::Git {
                url,
                status,
                stderr,
                ..
            } => MindError::Git {
                url,
                args: vec!["clone".to_string()],
                status,
                stderr,
            },
            other => other,
        };
    }

    // spec: CLI-180, CLI-186 -- lead with git's stderr (sanitized against
    // ANSI/bidi injection from a hostile server).
    if let MindError::Git {
        ref stderr,
        ref args,
        ..
    } = e
    {
        if !stderr.is_empty() {
            eprintln!("{}", strip_ansi_lines(stderr));
        }
        if out.verbose {
            eprintln!("  command: git {}", args.join(" "));
            eprintln!("  store:   {}", store_path.display());
        }
    }
    // spec: CLI-177 -- auth hint for non-local remotes.
    if git::is_auth_failure(&e) {
        if let Some(ref ssh) = ssh_url {
            for line in git::auth_hint_lines(ssh) {
                eprintln!("{line}");
            }
        }
    // spec: CLI-178 -- proxy hint.
    } else if git::is_proxy_failure(&e) {
        for line in git::proxy_hint_lines() {
            eprintln!("{line}");
        }
    }
    // spec: CLI-185 -- set stderr to "(git output above)" so the returned
    // error's Display never shows the misleading literal `<no stderr>` when
    // git output was already streamed to the terminal above.
    match e {
        MindError::Git { url, status, .. } => MindError::Git {
            url,
            args: vec!["clone".to_string()],
            status,
            stderr: "(git output above)".to_string(),
        },
        other => other,
    }
}
