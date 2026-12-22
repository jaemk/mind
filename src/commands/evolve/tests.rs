#![cfg(test)]

use super::*;

/// Serializes tests that mutate process-wide env vars (`PATH`,
/// `GITHUB_TOKEN`/`GH_TOKEN`) so they don't race each other. This is the
/// crate-wide lock defined in `src/paths.rs` (C18): `set_var`/`remove_var`
/// soundness is process-wide, not module-wide, and `src/paths.rs` and
/// `src/commands/` mutate their own overlapping set of env vars
/// (`MIND_AGENT_HOMES`, `MIND_POLICY_FILE`, `MIND_HOME`, `CLAUDE_HOME`, ...)
/// in the same multithreaded test binary, some via a spawned `git`, which
/// snapshots `environ`. Using one shared lock here instead of a
/// module-local one closes that gap.
use crate::paths::ENV_LOCK;
use crate::settings::GITHUB_TOKEN_VARS as AUTH_TOKEN_ENV_VARS;

/// Paths for [`run`], which reads only the managed policy through them.
fn run_paths() -> crate::paths::Paths {
    let dir = std::env::temp_dir();
    crate::paths::Paths::new(dir.clone(), dir)
}

#[test]
// spec: STO-76 STO-77
fn run_refuses_an_explicit_to_target_with_path_segments_with_no_network_call() {
    // An explicit `--to` value bypasses the network entirely for target
    // resolution (no `latest` lookup), so a malicious value must still be
    // refused purely from local validation -- no PATH stub needed; if
    // `run` somehow tried to shell out despite there being no curl/wget
    // stub on PATH, it would fail with a `DownloadFailed`/`Io` error
    // instead of `SelfUpdateInvalidTarget`, and the assertion below would
    // catch that misbehavior.
    let guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let orig_policy_file = std::env::var("MIND_POLICY_FILE").ok();
    // SAFETY: ENV_LOCK is held for the duration of the mutation and the
    // `run()` call below.
    unsafe {
        std::env::remove_var("MIND_POLICY_FILE");
    }

    let result = run(
        &run_paths(),
        true,
        false,
        Some("1/../../../../attacker/mind/releases/download/v1".to_string()),
    );

    // SAFETY: ENV_LOCK is still held.
    unsafe {
        match orig_policy_file {
            Some(v) => std::env::set_var("MIND_POLICY_FILE", v),
            None => std::env::remove_var("MIND_POLICY_FILE"),
        }
    }
    drop(guard);

    match result {
        // spec: STO-77
        Err(MindError::SelfUpdateInvalidTarget { value }) => {
            assert!(
                value.contains("attacker"),
                "must name the rejected --to value: {value}"
            );
        }
        other => panic!("expected a SelfUpdateInvalidTarget refusal, got {other:?}"),
    }
}

#[test]
// spec: STO-76 CLI-140
fn run_accepts_an_explicit_prerelease_to_target_and_reaches_decision_end_to_end() {
    // Before the STO-76 fix reused `is_plausible_version` (digits and dots
    // only) at this site, `evolve --to 1.2.3-rc1` was refused outright --
    // testing a prerelease before promoting it is legitimate, and since
    // GitHub's `releases/latest` never surfaces a prerelease, an explicit
    // `--to` is the only way to reach one. This drives the real `run()`
    // entry path (not `decision()` directly, which would mask a
    // regression at the validation site upstream of it): a prerelease
    // `--to` value must pass the STO-76 validation, reach `decision()`,
    // and (since the target is built numerically ABOVE the running
    // version) come back `Decision::Update`. No network call is possible
    // here at all (no curl/wget stub is put on PATH), so reaching the
    // `!yes` confirmation gate -- rather than a `DownloadFailed`/`Io`
    // error from an attempted shell-out, or a `SelfUpdateInvalidTarget`
    // "not a plausible" refusal -- proves both that validation accepted
    // the value AND that `decision()` classified it as an update,
    // end-to-end through production code.
    //
    // L8: the target is DERIVED from `CARGO_PKG_VERSION` (bumping the
    // major component) rather than hardcoded as `"1.2.3-rc1"`. A
    // hardcoded literal only worked because it happened to sit
    // numerically above this crate's version at the time it was written
    // (0.23.0); once the crate's own version reaches 1.2.3, the same
    // literal ties instead of exceeding it, `decision()` flips outcome,
    // and this test would fail with an unrelated-looking message far
    // from its real cause.
    let current = env!("CARGO_PKG_VERSION");
    let major: u64 = current
        .split(['.', '-', '+'])
        .next()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let target = format!("{}.0.0-rc1", major + 1);

    let guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let orig_policy_file = std::env::var("MIND_POLICY_FILE").ok();
    let orig_tty = std::env::var("MIND_TTY").ok();
    // SAFETY: ENV_LOCK is held for the duration of the mutation and the
    // `run()` call below.
    unsafe {
        std::env::remove_var("MIND_POLICY_FILE");
        std::env::set_var("MIND_TTY", "0");
    }

    let result = run(&run_paths(), false, false, Some(target.clone()));

    // SAFETY: ENV_LOCK is still held.
    unsafe {
        match orig_policy_file {
            Some(v) => std::env::set_var("MIND_POLICY_FILE", v),
            None => std::env::remove_var("MIND_POLICY_FILE"),
        }
        match orig_tty {
            Some(v) => std::env::set_var("MIND_TTY", v),
            None => std::env::remove_var("MIND_TTY"),
        }
    }
    drop(guard);

    match result {
        Err(MindError::ConfirmationRequired { action }) => {
            assert!(
                action.contains(&target),
                "must be prompting to update to the resolved prerelease target: {action}"
            );
        }
        other => panic!(
            "expected ConfirmationRequired (proving the prerelease target passed \
                 validation and reached an Update decision), got {other:?}"
        ),
    }
}

#[test]
// spec: STO-76 STO-77
fn run_refuses_traversal_smuggled_inside_an_explicit_prerelease_suffix() {
    // A `-`-prefixed suffix of dots and slashes must not become an escape
    // hatch around the STO-76 URL-path-segment check just because a
    // legitimate prerelease suffix is now accepted. Exercised through the
    // real `run()` entry path with no curl/wget stub on PATH, so any
    // attempt to shell out before validation would surface as a
    // DownloadFailed/Io error instead, which the match below would catch.
    let guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let orig_policy_file = std::env::var("MIND_POLICY_FILE").ok();
    // SAFETY: ENV_LOCK is held for the duration of the mutation and the
    // `run()` call below.
    unsafe {
        std::env::remove_var("MIND_POLICY_FILE");
    }

    let result = run(&run_paths(), true, false, Some("1.0.0-../..".to_string()));

    // SAFETY: ENV_LOCK is still held.
    unsafe {
        match orig_policy_file {
            Some(v) => std::env::set_var("MIND_POLICY_FILE", v),
            None => std::env::remove_var("MIND_POLICY_FILE"),
        }
    }
    drop(guard);

    match result {
        // spec: STO-77
        Err(MindError::SelfUpdateInvalidTarget { value }) => {
            assert!(
                value.contains("1.0.0-../.."),
                "must name the rejected --to value: {value}"
            );
        }
        other => panic!("expected a SelfUpdateInvalidTarget refusal, got {other:?}"),
    }
}

#[test]
// spec: STO-76
fn run_refuses_a_pure_dot_run_smuggled_inside_an_explicit_prerelease_suffix() {
    // L9: `run_refuses_traversal_smuggled_inside_an_explicit_prerelease_suffix`
    // (above) uses a `/`-carrying payload, which `is_plausible_version`
    // (the OLD, pre-STO-76 validator) also rejects outright -- ANY dash
    // fails that validator, since it is digits-and-dots only. So that
    // test would stay green even if the `run()` call site regressed back
    // to calling `is_plausible_version` instead of
    // `is_plausible_release_tag`, which would ALSO wrongly break every
    // legitimate `--to X-rc1` pin (covered separately by
    // `run_accepts_an_explicit_prerelease_to_target_and_reaches_decision_end_to_end`).
    //
    // This test instead pins the SPLIT ITSELF: a prerelease suffix built
    // from nothing but dots (no slash at all) is exactly the shape a
    // naive "every character is in the allowed charset" reading of
    // `is_plausible_release_tag`'s grammar would wrongly accept (`.` is
    // itself a member of the allowed suffix charset), but the real
    // implementation splits the suffix on `.` and rejects any EMPTY
    // identifier between two dots -- so it is still refused. A validator
    // that dropped that non-empty-identifier check (while still using
    // the right function at the call site) would pass this test's
    // predecessor but fail this one.
    let guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let orig_policy_file = std::env::var("MIND_POLICY_FILE").ok();
    // SAFETY: ENV_LOCK is held for the duration of the mutation and the
    // `run()` call below.
    unsafe {
        std::env::remove_var("MIND_POLICY_FILE");
    }

    let result = run(&run_paths(), true, false, Some("1.0.0-..".to_string()));

    // SAFETY: ENV_LOCK is still held.
    unsafe {
        match orig_policy_file {
            Some(v) => std::env::set_var("MIND_POLICY_FILE", v),
            None => std::env::remove_var("MIND_POLICY_FILE"),
        }
    }
    drop(guard);

    match result {
        Err(MindError::SelfUpdateInvalidTarget { value }) => {
            assert!(
                value.contains("1.0.0-.."),
                "must name the rejected --to value: {value}"
            );
        }
        other => panic!("expected a SelfUpdateInvalidTarget refusal, got {other:?}"),
    }
}

#[test]
// spec: STO-52
fn http_timeout_zero_clamped_to_default() {
    // MIND_HTTP_TIMEOUT_SECS=0 means "no limit" in both curl (--connect-timeout 0)
    // and wget (--timeout=0), silently defeating the knob. clamp_http_timeout
    // must treat 0 the same as a missing value and return the 15-second default.
    assert_eq!(
        clamp_http_timeout(Some(0)),
        15,
        "a zero value must clamp to the 15-second default"
    );
    assert_eq!(
        clamp_http_timeout(None),
        15,
        "a missing value must default to 15"
    );
    assert_eq!(
        clamp_http_timeout(Some(30)),
        30,
        "a non-zero value must pass through unchanged"
    );
    assert_eq!(
        clamp_http_timeout(Some(1)),
        1,
        "the minimum non-zero value (1) must not be altered"
    );
}

#[test]
// spec: STO-54
fn maybe_proxy_hint_strips_ansi_and_bidi_from_reason() {
    // The reason text comes from curl/wget stderr, which a MITM'd or hostile
    // endpoint controls. maybe_proxy_hint must strip ANSI escapes and bidi
    // override characters before embedding the reason in DownloadFailed.reason.
    let ansi_reason = "download error \x1b[31mred\x1b[0m text";
    let result = maybe_proxy_hint(ansi_reason);
    assert!(
        !result.contains('\x1b'),
        "ANSI escape sequences must be stripped from the reason: {result:?}"
    );
    assert!(
        result.contains("download error"),
        "visible text must be preserved after stripping: {result:?}"
    );

    // Bidi override characters (U+202E and siblings) must also be stripped.
    let bidi_reason = "pay \u{202E}oot";
    let result = maybe_proxy_hint(bidi_reason);
    assert!(
        !result.contains('\u{202E}'),
        "bidi override (U+202E) must be stripped: {result:?}"
    );

    // The proxy-hint branch must also produce a sanitized output.
    let hostile_407 = "\x1b[1m407 Proxy Auth Required\x1b[0m \u{202E}spoofed";
    let result = maybe_proxy_hint(hostile_407);
    assert!(
        !result.contains('\x1b'),
        "ANSI must be stripped even in the proxy-hint branch: {result:?}"
    );
    assert!(
        !result.contains('\u{202E}'),
        "bidi must be stripped even in the proxy-hint branch: {result:?}"
    );
    // The hint must still be appended (407 was present after sanitization).
    assert!(
        result.contains("HTTPS_PROXY"),
        "proxy hint must still be appended when 407 is present: {result:?}"
    );
}

#[test]
// spec: STO-54
fn maybe_proxy_hint_names_only_settings_that_apply() {
    // The hint must name the environment variables the updater's HTTP client
    // actually reads, and must not point at settings that do nothing for it:
    // git's `http.proxy` never applied, and `~/.curlrc` stopped applying when
    // the downloader stopped being curl.
    let hint = maybe_proxy_hint("Received HTTP code 407 from proxy");
    assert!(
        !hint.contains("http.proxy"),
        "hint must not mention git's http.proxy: {hint:?}"
    );
    assert!(
        !hint.contains("curlrc"),
        "hint must not mention ~/.curlrc, which the updater does not read: {hint:?}"
    );
    assert!(
        hint.contains("HTTPS_PROXY") && hint.contains("HTTP_PROXY"),
        "hint must name HTTPS_PROXY and HTTP_PROXY: {hint:?}"
    );
}

#[test]
// spec: STO-54
fn maybe_proxy_hint_407_in_escape_sequence_does_not_trigger_hint() {
    // Adversarial: a hostile endpoint emits an SGR color escape whose numeric
    // parameter is `407` (`ESC [ 4 0 7 m`). strip_ansi removes the whole escape
    // BEFORE the `contains("407")` test, so the digits inside the escape must
    // NOT be left behind to spuriously trigger the proxy hint. The `407` was
    // never real HTTP-407 text; it was an ANSI parameter.
    let colored = "\x1b[407mdownload timed out\x1b[0m";
    let result = maybe_proxy_hint(colored);
    assert!(
        !result.contains('\x1b'),
        "escape must be stripped: {result:?}"
    );
    assert!(
        !result.contains("407"),
        "the `407` ANSI parameter must be stripped, not surface as text: {result:?}"
    );
    assert!(
        !result.contains("HTTPS_PROXY"),
        "an ANSI-parameter 407 must NOT append the proxy hint: {result:?}"
    );
    assert_eq!(
        result, "download timed out",
        "only the visible message survives: {result:?}"
    );
}

#[test]
// spec: STO-54
fn maybe_proxy_hint_real_407_split_across_escapes_is_detected() {
    // Adversarial converse: a genuine HTTP-407 message with a color escape
    // spliced into the middle of the digits (`4 ESC[0m 07`). Because strip_ansi
    // runs FIRST, the escape is removed and the digits rejoin into `407`, so the
    // proxy hint IS correctly appended. This pins the ordering: sanitize, then
    // match -- not match, then sanitize (which would miss this).
    let split = "HTTP 4\x1b[0m07 from proxy";
    let result = maybe_proxy_hint(split);
    assert!(
        !result.contains('\x1b'),
        "escape must be stripped: {result:?}"
    );
    assert!(
        result.contains("407"),
        "digits must rejoin into 407 after stripping the interior escape: {result:?}"
    );
    assert!(
        result.contains("HTTPS_PROXY"),
        "a real 407 (revealed after sanitization) must append the proxy hint: {result:?}"
    );
}

#[test]
// spec: STO-54
fn maybe_proxy_hint_could_not_resolve_proxy_branch() {
    // The second recognized proxy-failure phrase must also append the hint, and
    // the output must still be sanitized (ANSI stripped) in that branch.
    let reason = "wget: \x1b[31mCould not resolve proxy\x1b[0m: proxy.local";
    let result = maybe_proxy_hint(reason);
    assert!(
        !result.contains('\x1b'),
        "ANSI must be stripped in the resolve-proxy branch: {result:?}"
    );
    assert!(
        result.contains("Could not resolve proxy"),
        "the recognized phrase must survive sanitization: {result:?}"
    );
    assert!(
        result.contains("HTTPS_PROXY"),
        "the resolve-proxy phrase must trigger the proxy hint: {result:?}"
    );
}

#[test]
// spec: STO-54
fn maybe_proxy_hint_non_proxy_reason_is_returned_verbatim_after_sanitizing() {
    // A non-proxy failure must be returned sanitized but WITHOUT the hint
    // appended, so ordinary download errors are not decorated with proxy advice.
    let reason = "server returned HTTP 500";
    let result = maybe_proxy_hint(reason);
    assert_eq!(
        result, "server returned HTTP 500",
        "a non-proxy reason must pass through unchanged (already ASCII): {result:?}"
    );
    assert!(
        !result.contains("HTTPS_PROXY"),
        "a non-proxy reason must NOT append the proxy hint: {result:?}"
    );
}

/// Run `body` with `GH_TOKEN`/`GITHUB_TOKEN` forced to a known state, then
/// restore whatever the process had. The lock is the crate-wide `ENV_LOCK`
/// because token state is process-wide (see the `use` above).
fn with_token_env<T>(token: Option<&str>, body: impl FnOnce() -> T) -> T {
    let guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let saved: Vec<(&str, Option<String>)> = AUTH_TOKEN_ENV_VARS
        .iter()
        .map(|var| (*var, std::env::var(var).ok()))
        .collect();
    // SAFETY: ENV_LOCK is held across every mutation and the body.
    unsafe {
        for (var, _) in &saved {
            std::env::remove_var(var);
        }
        if let Some(value) = token {
            std::env::set_var("GH_TOKEN", value);
        }
    }
    let result = body();
    // SAFETY: ENV_LOCK is still held.
    unsafe {
        for (var, value) in &saved {
            match value {
                Some(v) => std::env::set_var(var, v),
                None => std::env::remove_var(var),
            }
        }
    }
    drop(guard);
    result
}

/// The API endpoint `evolve`'s release lookup hits, as the crate reports it
/// back on a refusal.
const API_URL: &str = "https://api.github.com/repos/jaemk/mind/releases/latest";

/// A spent-quota 403: what GitHub answers an unauthenticated caller whose
/// per-IP budget is gone. The reset is `reset_in` seconds out, so the
/// rendered wait is that value less the sub-second rounding.
fn spent_quota_403(reset_in: u64) -> self_update::Error {
    let reset = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock after the epoch")
        .as_secs()
        + reset_in;
    let mut headers = self_update::http_client::HeaderMap::new();
    headers.insert("x-ratelimit-remaining", "0".parse().unwrap());
    headers.insert("x-ratelimit-reset", reset.to_string().parse().unwrap());
    self_update::Error::http_status_error_with_headers(403, API_URL, &headers)
}

/// GitHub's *secondary* rate limit: a 403 carrying an explicit `Retry-After`
/// while the primary quota is untouched. Preferred over `spent_quota_403`
/// wherever a test asserts the rendered wait, because the delay is stated by
/// the response rather than derived from the clock, so it is exact.
fn retry_after_403(secs: u64) -> self_update::Error {
    let mut headers = self_update::http_client::HeaderMap::new();
    headers.insert("retry-after", secs.to_string().parse().unwrap());
    self_update::Error::http_status_error_with_headers(403, API_URL, &headers)
}

#[test]
// spec: STO-80
fn a_refused_request_names_the_token_when_the_environment_supplies_none() {
    // The corporate-network case: GitHub's anonymous budget is per source IP,
    // so a NAT'd egress spends it on other people's requests and `evolve`
    // fails for a user who never ran it before. The remedy is a token, which
    // nothing else in the message names, and it comes with a runnable form --
    // "set GH_TOKEN" alone leaves the user hunting for a value.
    let msg = with_token_env(None, || map_update_error(spent_quota_403(2400))).to_string();
    assert!(
        msg.contains("GH_TOKEN") && msg.contains("GITHUB_TOKEN"),
        "the hint must name both variables the lookup reads: {msg:?}"
    );
    assert!(
        msg.contains("gh auth token"),
        "the hint must give a runnable way to supply a token: {msg:?}"
    );
    assert!(
        msg.contains("per source IP"),
        "the hint must explain why a shared egress exhausts the budget: {msg:?}"
    );
    assert!(
        msg.contains("HTTP 403") && msg.contains(API_URL),
        "the message must name the status and the endpoint that refused: {msg:?}"
    );
    assert!(
        msg.contains("retry in 39m") || msg.contains("retry in 40m"),
        "a known quota reset must be reported as a wait: {msg:?}"
    );
}

#[test]
// spec: STO-80
fn a_reported_wait_is_humanized_not_a_raw_second_count() {
    // The value a reader acts on. A GitHub primary limit resets up to an hour
    // out, so the raw form is four digits of seconds and the reader has to
    // divide before knowing whether to wait or give up.
    let msg = with_token_env(None, || map_update_error(retry_after_403(2411))).to_string();
    assert!(
        msg.contains("(retry in 40m11s)"),
        "the wait must be rendered in minutes and seconds: {msg:?}"
    );
    assert!(
        !msg.contains("2411"),
        "the raw second count must not survive: {msg:?}"
    );
}

#[test]
// spec: STO-80
fn humanize_secs_shows_at_most_two_units_largest_first() {
    // The boundaries, including the ones that decide whether a component is
    // omitted or padded: a zero component is dropped (`1h`, not `1h0m`), and
    // seconds disappear once there is an hour to report, where they are noise
    // against a wait the user is not going to time precisely.
    for (secs, expected) in [
        (0, "0s"),
        (1, "1s"),
        (59, "59s"),
        (60, "1m"),
        (61, "1m1s"),
        (2411, "40m11s"),
        (3599, "59m59s"),
        (3600, "1h"),
        (3601, "1h"),
        (3660, "1h1m"),
        (3661, "1h1m"),
        (7322, "2h2m"),
    ] {
        assert_eq!(
            humanize_secs(secs),
            expected,
            "humanize_secs({secs}) must render as {expected}"
        );
    }
}

#[test]
// spec: STO-80
fn a_refused_request_does_not_tell_you_to_set_a_token_you_already_set() {
    // With a token in the environment the request WAS authenticated, so the
    // "set GH_TOKEN" advice would send the user after a variable they already
    // have. A rate limit is then their own 5000/hour budget (wait), and an
    // authorization failure is a bad credential (check it) -- opposite fixes,
    // so neither may collapse into the other's wording.
    let limited = with_token_env(Some("t"), || map_update_error(spent_quota_403(60)));
    let limited = limited.to_string();
    assert!(
        limited.contains("retry once it resets"),
        "an authenticated rate limit must advise waiting: {limited:?}"
    );
    assert!(
        !limited.contains("gh auth token"),
        "an authenticated failure must NOT advise setting a token: {limited:?}"
    );

    let rejected = with_token_env(Some("t"), || {
        map_update_error(self_update::Error::http_status_error(401, API_URL))
    });
    let rejected = rejected.to_string();
    assert!(
        rejected.contains("was rejected") && rejected.contains("gh auth status"),
        "a rejected credential must advise checking the token: {rejected:?}"
    );
    assert!(
        !rejected.contains("retry once it resets"),
        "a rejected credential is not a wait: {rejected:?}"
    );
}

#[test]
// spec: STO-80
fn a_refused_request_treats_a_blank_token_as_no_token() {
    // The crate's lookup trims and skips an empty value, so a variable set to
    // whitespace sends the request unauthenticated. The hint keys on the same
    // rule; keying on `var().is_ok()` instead would print "your token was
    // rejected" for a request that carried no token at all.
    let msg = with_token_env(Some("   "), || map_update_error(spent_quota_403(60))).to_string();
    assert!(
        msg.contains("unauthenticated") && msg.contains("gh auth token"),
        "a whitespace-only token must count as no token: {msg:?}"
    );
}

#[test]
// spec: STO-80
fn a_refused_request_does_not_repeat_the_crates_generic_token_advice() {
    // The crate's own Display closes a rate limit with "set an auth token to
    // raise the limit, or check less often". Composing the message from the
    // error's accessors instead of its Display is what keeps that clause out:
    // beside the unauthenticated hint it says the same thing twice, and beside
    // the token-set hint it tells the user to set a token they just set.
    let msg = with_token_env(Some("t"), || map_update_error(spent_quota_403(60))).to_string();
    assert!(
        !msg.contains("set an auth token"),
        "the crate's generic advice must not survive into the message: {msg:?}"
    );
    assert_eq!(
        msg.matches("GH_TOKEN").count(),
        1,
        "the token must be named exactly once: {msg:?}"
    );
}

#[test]
// spec: STO-80
fn a_bare_rate_limit_reports_no_wait_it_does_not_know() {
    // A 429 from a proxy or CDN carries no quota headers at all, so there is
    // no reset to report. The message must omit the wait rather than
    // inventing one or printing "retry in 0s".
    let msg = with_token_env(None, || {
        map_update_error(self_update::Error::http_status_error(429, API_URL))
    })
    .to_string();
    assert!(
        !msg.contains("retry in"),
        "an unknown wait must be omitted, not guessed: {msg:?}"
    );
    assert!(
        msg.contains("HTTP 429"),
        "the status must still be reported: {msg:?}"
    );
}

#[test]
// spec: STO-80 STO-54
fn a_refused_request_sanitizes_the_endpoint_controlled_url() {
    // The URL is echoed back from the endpoint, which is untrusted on the
    // network this hint exists for (an intercepting proxy), so it is stripped
    // before it is embedded -- otherwise a crafted response could dress itself
    // up as mind's own output right where the user is being told to go find a
    // credential.
    let hostile = "https://api.github.com/\x1b[31mx\x1b[0m";
    let msg = with_token_env(None, || {
        map_update_error(self_update::Error::http_status_error(403, hostile))
    })
    .to_string();
    assert!(
        !msg.contains('\x1b'),
        "ANSI must be stripped from the endpoint-supplied URL: {msg:?}"
    );
}

#[test]
// spec: STO-80
fn map_update_error_routes_refusals_away_from_the_transport_hints() {
    // The two crate variants that mean "the endpoint would not let this
    // request through" must reach the token hint rather than
    // `maybe_proxy_hint`, whose advice (HTTPS_PROXY, SSL_CERT_FILE) is about
    // reaching and trusting the endpoint and does not apply here. They must
    // also leave `DownloadFailed` behind: nothing was downloaded, and that
    // variant's wording names the release page rather than the endpoint that
    // actually refused.
    // The crate's variants are `#[non_exhaustive]`, so they are built through
    // its public status constructor: 429 classifies as `RateLimited` on the
    // status alone (RFC 6585) and a header-blind 403 as `Unauthorized`.
    let rate_limited = self_update::Error::http_status_error(429, API_URL);
    let unauthorized = self_update::Error::http_status_error(403, API_URL);
    assert!(
        matches!(rate_limited, self_update::Error::RateLimited { .. })
            && matches!(unauthorized, self_update::Error::Unauthorized { .. }),
        "the fixtures must be the two variants under test"
    );

    for err in [rate_limited, unauthorized] {
        let label = err.to_string();
        let mapped = with_token_env(None, || map_update_error(err));
        assert_eq!(
            mapped.kind(),
            "self-update-refused",
            "{label} must carry its own error kind"
        );
        let msg = mapped.to_string();
        assert!(
            msg.contains("GH_TOKEN"),
            "{label} must carry the token hint: {msg:?}"
        );
        assert!(
            !msg.contains("HTTPS_PROXY") && !msg.contains("SSL_CERT_FILE"),
            "{label} must not carry transport advice: {msg:?}"
        );
        assert!(
            !msg.contains("failed to download"),
            "{label} must not be reported as a download failure: {msg:?}"
        );
    }
}

#[test]
// spec: STO-78
fn the_self_update_dependency_trusts_the_machines_certificate_store() {
    // STO-78 is a Cargo feature, not a code path, so this is where it can be
    // pinned: drop `native-certs` and every build still compiles and every
    // other test still passes, while `evolve` silently stops working on any
    // network that re-signs HTTPS with a company CA. The failure is invisible
    // to a hermetic suite and only shows up on a user's machine, which is
    // exactly the kind of regression worth a guard.
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let manifest = std::fs::read_to_string(&path).expect("Cargo.toml must be readable");
    let dep = manifest
        .split_once("self_update = {")
        .expect("Cargo.toml must declare the self_update dependency")
        .1
        .split_once('}')
        .expect("the self_update dependency table must be closed")
        .0;
    assert!(
        dep.contains("\"native-certs\""),
        "self_update must enable `native-certs` so evolve verifies against the \
             machine's certificate store (STO-78); got: {dep}"
    );
}

#[test]
// spec: STO-79
fn maybe_proxy_hint_certificate_failure_points_at_the_trust_store() {
    // The exact string rustls produces when the peer presents a cert from a CA
    // that is not in the trust store, captured from a live handshake against a
    // server holding a cert signed by an untrusted CA. This is what a user
    // behind an intercepting corporate proxy sees, so it must carry the hint
    // that names the fix (the trust store / SSL_CERT_FILE) rather than the
    // proxy hint, which would send them after the wrong setting.
    let reason = "io: invalid peer certificate: UnknownIssuer";
    let result = maybe_proxy_hint(reason);
    assert!(
        result.starts_with(reason),
        "the original reason must be preserved ahead of the hint: {result:?}"
    );
    assert!(
        result.contains("SSL_CERT_FILE"),
        "a certificate failure must name the bundle override: {result:?}"
    );
    assert!(
        result.contains("certificate store"),
        "a certificate failure must name the machine's trust store: {result:?}"
    );
    assert!(
        !result.contains("HTTPS_PROXY"),
        "a certificate failure must NOT get the proxy hint: {result:?}"
    );
}

#[test]
// spec: STO-79
fn maybe_proxy_hint_certificate_markers_are_matched_case_insensitively() {
    // The reason text is whatever the transport produced, so the marker match
    // must not depend on its casing. Each recognized spelling gets the cert
    // hint, in the casing least likely to match a naive `contains`.
    for reason in [
        "Invalid Peer Certificate: UnknownIssuer",
        "SSL certificate problem: unable to get local issuer certificate verify failed",
        "tls handshake failed: UNKNOWNISSUER",
        "Self-Signed Certificate in certificate chain",
    ] {
        let result = maybe_proxy_hint(reason);
        assert!(
            result.contains("SSL_CERT_FILE"),
            "{reason:?} must be recognized as a certificate failure: {result:?}"
        );
    }
}

#[test]
// spec: STO-54, STO-79
fn maybe_proxy_hint_prefers_the_proxy_hint_when_both_could_match() {
    // A 407 is answered by the proxy before any certificate is presented, so a
    // reason carrying both signals is a proxy problem. The two hints are
    // mutually exclusive; this pins which one wins.
    let reason = "407 Proxy Authentication Required (invalid peer certificate: UnknownIssuer)";
    let result = maybe_proxy_hint(reason);
    assert!(
        result.contains("HTTPS_PROXY"),
        "a 407 must take the proxy hint even alongside certificate wording: {result:?}"
    );
    assert!(
        !result.contains("SSL_CERT_FILE"),
        "the two hints must be mutually exclusive: {result:?}"
    );
}

#[test]
// spec: STO-79
fn maybe_proxy_hint_strips_ansi_and_bidi_from_a_certificate_reason() {
    // The certificate branch is reached with endpoint-controlled text just like
    // the proxy branch (STO-54), so it must sanitize before it embeds. A hostile
    // subject/issuer name is exactly where spoofed control sequences would ride in.
    let hostile = "\x1b[1minvalid peer certificate\x1b[0m: \u{202E}UnknownIssuer";
    let result = maybe_proxy_hint(hostile);
    assert!(
        !result.contains('\x1b'),
        "ANSI must be stripped in the certificate branch: {result:?}"
    );
    assert!(
        !result.contains('\u{202E}'),
        "bidi overrides must be stripped in the certificate branch: {result:?}"
    );
    assert!(
        result.contains("SSL_CERT_FILE"),
        "sanitization must not suppress the certificate hint: {result:?}"
    );
}

// ---- STO-53: install.sh wget invocations pass --tries=1 ------------------

/// Read the shipped `resources/install.sh` from the crate root (mirrors the
/// CHANGELOG.md resource-reading pattern in tests/changelog.rs).
fn install_sh() -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/install.sh");
    std::fs::read_to_string(&path).expect("resources/install.sh must exist and be readable")
}

#[test]
// spec: STO-53
fn install_sh_every_wget_invocation_passes_tries_1() {
    // STO-53 requires that *every* wget invocation in resources/install.sh (not
    // just the Rust downloader) pass --tries=1, so the shell installer cannot
    // hang ~20x the timeout on a blackholed endpoint. The Rust arg builders are
    // covered by wget_args_include_tries_1; this closes the shell-script half.
    let script = install_sh();
    let wget_lines: Vec<&str> = script
        .lines()
        .map(|l| l.trim())
        .filter(|l| l.starts_with("wget_deadline "))
        .collect();
    assert_eq!(
        wget_lines.len(),
        2,
        "install.sh must invoke wget exactly twice (fetch + fetch_to); found: {wget_lines:?}"
    );
    for line in &wget_lines {
        assert!(
            line.contains("--tries=1"),
            "every wget invocation in install.sh must pass --tries=1: {line:?}"
        );
    }
}

#[test]
// spec: STO-52
fn install_sh_wget_invocations_carry_a_timeout() {
    // install.sh's wget calls must also carry an explicit --timeout so a stalled
    // connect cannot hang the installer (STO-52; the fixed 15 s CONNECT_TIMEOUT).
    let script = install_sh();
    let calls: Vec<_> = script
        .lines()
        .map(|l| l.trim())
        .filter(|l| l.starts_with("wget_deadline "))
        .collect();
    assert_eq!(calls.len(), 2, "expected both wget download paths");
    for line in calls {
        assert!(
            line.contains("--timeout="),
            "every wget invocation in install.sh must pass --timeout=: {line:?}"
        );
    }
}

// ---- POL-51..54: policy control over self-update -------------------------

/// Load a `Policy` from a TOML string via a temp file (mirrors the
/// MIND_POLICY_FILE fixture pattern used in tests/cli/).
fn policy_from_toml(toml: &str) -> crate::policy::Policy {
    let dir = std::env::temp_dir();
    let path = dir.join(format!(
        "mind-selfupdate-pol-{}-{}.toml",
        std::process::id(),
        MKTEMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    std::fs::write(&path, toml).unwrap();
    let p = crate::policy::load_file(&path).unwrap();
    std::fs::remove_file(&path).ok();
    p
}

#[test]
// spec: POL-51
fn policy_absent_allows_evolve_with_no_pin() {
    // No policy -> check_policy_for_evolve returns Ok(None): unrestricted.
    let result = check_policy_for_evolve(None, None);
    assert_eq!(
        result.unwrap(),
        None,
        "absent policy must return Ok(None): unrestricted evolve"
    );
}

#[test]
// spec: POL-54
fn policy_self_update_true_allows_evolve() {
    // [binary].self-update = true is explicitly allowed (same as absent).
    let pol = policy_from_toml("[binary]\nself-update = true\n");
    let result = check_policy_for_evolve(Some(&pol), None);
    assert_eq!(
        result.unwrap(),
        None,
        "self-update = true must return Ok(None): unrestricted evolve"
    );
}

#[test]
// spec: POL-52
fn policy_disabled_denies_evolve_check_and_run() {
    // [binary].self-update = false -> Err(SelfUpdatePolicy) in all invocation modes.
    let pol = policy_from_toml("[binary]\nself-update = false\n");

    // No --version: disabled.
    let err = check_policy_for_evolve(Some(&pol), None).unwrap_err();
    match err {
        MindError::SelfUpdatePolicy { detail } => {
            assert!(
                detail.contains("disabled by the managed policy"),
                "disabled detail must say the policy disabled it: {detail}"
            );
        }
        other => panic!("expected SelfUpdatePolicy, got {other:?}"),
    }

    // With --version: still disabled (no version makes it OK).
    let err = check_policy_for_evolve(Some(&pol), Some("9.9.9")).unwrap_err();
    assert!(
        matches!(err, MindError::SelfUpdatePolicy { .. }),
        "disabled policy must error even with a --version arg: {err:?}"
    );
}

#[test]
// spec: POL-53
fn policy_pinned_no_version_arg_returns_pin() {
    // Policy pins to "0.14.0"; no --version -> return the pin, no network call.
    let pol = policy_from_toml("[binary]\nself-update = \"0.14.0\"\n");
    let pin = check_policy_for_evolve(Some(&pol), None).unwrap();
    assert_eq!(
        pin,
        Some("0.14.0".to_string()),
        "pinned policy with no --version must return the pin"
    );
}

#[test]
// spec: POL-53
fn policy_pinned_matching_version_arg_returns_pin() {
    // Policy pins to "0.14.0"; --version 0.14.0 matches -> returns the pin.
    let pol = policy_from_toml("[binary]\nself-update = \"0.14.0\"\n");
    let pin = check_policy_for_evolve(Some(&pol), Some("0.14.0")).unwrap();
    assert_eq!(
        pin,
        Some("0.14.0".to_string()),
        "matching --version must succeed with a pinned policy"
    );
}

#[test]
// spec: POL-53
fn policy_pinned_mismatched_version_arg_errors() {
    // Policy pins to "0.14.0"; --version 0.15.0 conflicts -> Err.
    let pol = policy_from_toml("[binary]\nself-update = \"0.14.0\"\n");
    let result = check_policy_for_evolve(Some(&pol), Some("0.15.0"));
    match result.unwrap_err() {
        MindError::SelfUpdatePolicy { detail } => {
            assert!(detail.contains("0.14.0"), "must name the pin: {detail}");
            assert!(
                detail.contains("0.15.0"),
                "must name the conflicting version: {detail}"
            );
            assert!(
                detail.contains("conflicts"),
                "must say 'conflicts': {detail}"
            );
            // `--to` is the canonical evolve flag (`--version` is a hidden
            // deprecated alias, commit 40c495f); the pin-conflict message
            // must name the flag `evolve --help` actually documents.
            assert!(
                detail.contains("--to 0.15.0"),
                "must name the canonical --to flag, not the hidden --version alias: {detail}"
            );
        }
        other => panic!("expected SelfUpdatePolicy, got {other:?}"),
    }
}

// spec: CLI-243
#[test]
fn is_homebrew_install_matches_only_a_cellar_component() {
    for p in [
        "/opt/homebrew/Cellar/mind/0.30.1/bin/mind",
        "/usr/local/Cellar/mind/0.30.1/bin/mind",
        "/home/linuxbrew/.linuxbrew/Cellar/mind/0.30.1/bin/mind",
    ] {
        assert!(is_homebrew_install(Path::new(p)), "{p}");
    }
    for p in [
        "/home/u/.local/bin/mind",
        "/home/u/.cargo/bin/mind",
        "/home/u/Cellars/mind",
        "/home/u/my-Cellar/bin/mind",
    ] {
        assert!(!is_homebrew_install(Path::new(p)), "{p}");
    }
}

#[test]
// spec: STO-83
fn target_triple_maps_supported_platforms() {
    assert_eq!(
        target_triple("linux", "x86_64").unwrap(),
        "x86_64-unknown-linux-musl"
    );
    assert_eq!(
        target_triple("linux", "aarch64").unwrap(),
        "aarch64-unknown-linux-musl"
    );
    assert_eq!(
        target_triple("macos", "aarch64").unwrap(),
        "aarch64-apple-darwin"
    );
    assert_eq!(
        target_triple("macos", "x86_64").unwrap(),
        "x86_64-apple-darwin"
    );
}

#[test]
// spec: CLI-142 -- a platform with no published artifact is an error and
// nothing is changed.
fn target_triple_rejects_unknown_platforms() {
    match target_triple("macos", "riscv64") {
        Err(MindError::UnsupportedPlatform { os, arch }) => {
            assert_eq!(os, "macos");
            assert_eq!(arch, "riscv64");
        }
        other => panic!("expected UnsupportedPlatform, got {other:?}"),
    }
    // An unknown architecture is also rejected on Linux.
    assert!(matches!(
        target_triple("linux", "riscv64"),
        Err(MindError::UnsupportedPlatform { .. })
    ));
    // An unknown OS is rejected.
    assert!(matches!(
        target_triple("windows", "x86_64"),
        Err(MindError::UnsupportedPlatform { .. })
    ));
}

#[test]
// spec: CLI-140
fn decision_compares_versions() {
    // current == target => up to date (explicit or not).
    assert_eq!(decision("0.3.0", "0.3.0", false), Decision::UpToDate);
    assert_eq!(decision("0.3.0", "0.3.0", true), Decision::UpToDate);
    // target newer => update.
    assert_eq!(decision("0.2.0", "0.3.0", false), Decision::Update);
    // current newer, no explicit pin => up to date.
    assert_eq!(decision("0.4.0", "0.3.0", false), Decision::UpToDate);
}

#[test]
// spec: CLI-147
fn decision_explicit_pinned_below_current_yields_pinned_below() {
    // An explicit --version strictly below the running version must NOT return
    // UpToDate; the caller needs PinnedBelowCurrent to emit a "not downgrading"
    // message rather than silently claiming up to date.
    assert_eq!(
        decision("0.3.0", "0.1.0", true),
        Decision::PinnedBelowCurrent
    );
    assert_eq!(
        decision("1.0.0", "0.9.9", true),
        Decision::PinnedBelowCurrent
    );
    // With explicit=false (latest from network) a running version >= latest is
    // still UpToDate, never PinnedBelowCurrent.
    assert_eq!(decision("0.4.0", "0.3.0", false), Decision::UpToDate);
}

#[test]
// spec: CLI-140
fn decision_explicit_equal_to_current_is_up_to_date() {
    // When the pinned version equals the running version "up to date" is correct
    // even with explicit=true; no downgrade is attempted.
    assert_eq!(decision("0.3.0", "0.3.0", true), Decision::UpToDate);
}

#[test]
// spec: CLI-140
fn decision_explicit_above_current_is_update() {
    // An explicit --version newer than the running version requests an upgrade.
    assert_eq!(decision("0.2.0", "0.3.0", true), Decision::Update);
}

#[test]
// spec: CLI-140
fn decision_prerelease_current_updates_onto_its_base_release() {
    // A source-built `-dev` binary shares the numeric view of its base
    // release, so the comparator reads them as equal; but the dev build
    // predates the release, so `decision` must offer the update rather than
    // claim up-to-date -- both when resolving latest and for an explicit
    // `--to` onto the same base version.
    assert_eq!(decision("0.23.1-dev", "0.23.1", false), Decision::Update);
    assert_eq!(decision("0.23.1-dev", "0.23.1", true), Decision::Update);
    // A genuinely newer dev build is NOT downgraded onto an older release.
    assert_eq!(decision("0.24.0-dev", "0.23.1", false), Decision::UpToDate);
    assert_eq!(
        decision("0.24.0-dev", "0.23.1", true),
        Decision::PinnedBelowCurrent
    );
    // Two prereleases of the same base stay up-to-date (no release to move to).
    assert_eq!(
        decision("0.23.1-dev", "0.23.1-dev", false),
        Decision::UpToDate
    );
    // A release current is never treated as a prerelease.
    assert_eq!(decision("0.23.1", "0.23.1", false), Decision::UpToDate);
}

#[test]
// spec: CLI-140
fn decision_dotted_prerelease_current_updates_onto_its_base_release() {
    // A DOTTED prerelease suffix (semver's `-rc.2` form, as opposed to a
    // bare `-dev`) must be handled identically to `decision_prerelease_
    // current_updates_onto_its_base_release` above. Before the
    // `version_at_least` fix (mindfile.rs), per-dotted-component suffix
    // stripping mis-parsed "1.0.0-rc.2" as [1, 0, 0, 2] -- numerically
    // ABOVE the plain "1.0.0" it should tie with -- so `is_prerelease`
    // correctly flagged the value as a prerelease, but the numeric-tie
    // guard `version_at_least(target, current)` never held, and `decision`
    // fell through to UpToDate / PinnedBelowCurrent instead of offering
    // the update that supersedes the prerelease.
    assert_eq!(decision("1.0.0-rc.2", "1.0.0", false), Decision::Update);
    assert_eq!(decision("1.0.0-rc.2", "1.0.0", true), Decision::Update);
    // A genuinely newer dotted prerelease is NOT downgraded onto an older
    // release.
    assert_eq!(decision("1.1.0-rc.2", "1.0.0", false), Decision::UpToDate);
    assert_eq!(
        decision("1.1.0-rc.2", "1.0.0", true),
        Decision::PinnedBelowCurrent
    );
    // Two dotted prereleases of the same base stay up-to-date.
    assert_eq!(
        decision("1.0.0-rc.2", "1.0.0-rc.2", false),
        Decision::UpToDate
    );
}

// ---- STO-77 / M8: numeric-tie prerelease ordering -------------------

#[test]
// spec: STO-77 CLI-140
fn decision_explicit_prerelease_to_prerelease_tie_break_orders_by_precedence() {
    // M8: before this fix, `evolve --to 0.24.0-rc2` while running
    // `0.24.0-rc1` tied numerically, and since `target` ALSO carried a
    // prerelease suffix, the old `is_prerelease(current) &&
    // !is_prerelease(target)` guard never fired -- the whole point of
    // pinning an rc release. `decision` silently returned `UpToDate`
    // ("already up to date", exit 0, nothing changed) instead of
    // offering the update. This is the headline case the fix restores:
    // moving forward between two prereleases of the same base must
    // offer `Update`, and moving backward must be refused as an explicit
    // downgrade, not silently ignored.
    assert_eq!(
        decision("0.24.0-rc1", "0.24.0-rc2", true),
        Decision::Update,
        "pinning a HIGHER rc of the same base must offer the update"
    );
    assert_eq!(
        decision("0.24.0-rc2", "0.24.0-rc1", true),
        Decision::PinnedBelowCurrent,
        "pinning a LOWER rc of the same base must be a refused downgrade, not UpToDate"
    );
    // The non-explicit path (a fetched `latest` tag, which never carries
    // a prerelease in practice) still degrades to `UpToDate` rather than
    // ever reporting a spurious downgrade refusal.
    assert_eq!(
        decision("0.24.0-rc2", "0.24.0-rc1", false),
        Decision::UpToDate
    );
    // Byte-identical prerelease strings are always up to date.
    assert_eq!(
        decision("0.24.0-rc1", "0.24.0-rc1", true),
        Decision::UpToDate
    );

    // Numeric-identifier precedence is compared NUMERICALLY, not
    // lexicographically: "9" must order below "10" (a naive string
    // compare would read "10" < "9").
    assert_eq!(decision("0.24.0-9", "0.24.0-10", true), Decision::Update);
    assert_eq!(
        decision("0.24.0-10", "0.24.0-9", true),
        Decision::PinnedBelowCurrent
    );

    // A shorter dot-identifier list has LOWER precedence than a longer
    // one that extends it (semver.org precedence rule #11: `rc.1` <
    // `rc.1.2`).
    assert_eq!(
        decision("0.24.0-rc.1", "0.24.0-rc.1.2", true),
        Decision::Update
    );
    assert_eq!(
        decision("0.24.0-rc.1.2", "0.24.0-rc.1", true),
        Decision::PinnedBelowCurrent
    );
}

#[test]
// spec: STO-77 CLI-140
fn decision_explicit_release_to_same_base_prerelease_is_pinned_below_current() {
    // M8's second silent no-op: running the RELEASED `0.24.0` and pinning
    // `--to 0.24.0-rc1` also ties numerically. A prerelease predates its
    // base release (the same rule the pre-existing "prerelease current ->
    // release target" arm already encoded in the other direction), so an
    // EXPLICIT pin back onto a same-base prerelease is a downgrade
    // request and must be refused as such, not silently reported
    // "already up to date".
    assert_eq!(
        decision("0.24.0", "0.24.0-rc1", true),
        Decision::PinnedBelowCurrent
    );
    // Without an explicit pin (unreachable in practice -- `releases/latest`
    // never returns a prerelease -- but must degrade safely rather than
    // spuriously refuse) it stays UpToDate.
    assert_eq!(decision("0.24.0", "0.24.0-rc1", false), Decision::UpToDate);
}

#[test]
fn is_prerelease_detects_only_a_dash_suffix() {
    assert!(is_prerelease("0.23.1-dev"));
    assert!(is_prerelease("1.0.0-rc.2"));
    assert!(!is_prerelease("0.23.1"));
    assert!(!is_prerelease("0.23.1+build"));
}

#[test]
// spec: CLI-141
fn check_report_reflects_the_decision_without_network() {
    // The --check branch reports pending vs up-to-date purely from the
    // decision over an explicit target version: no network is consulted.
    let pending = decision("0.2.0", "0.3.0", false);
    assert_eq!(pending, Decision::Update);
    let report = check_report("0.2.0", "0.3.0", &pending, "x86_64-unknown-linux-musl");
    assert!(report.contains("0.2.0"), "report: {report}");
    assert!(report.contains("0.3.0"), "report: {report}");
    assert!(report.contains("available"), "report: {report}");

    let current = decision("0.3.0", "0.3.0", false);
    assert_eq!(current, Decision::UpToDate);
    let report = check_report("0.3.0", "0.3.0", &current, "x86_64-unknown-linux-musl");
    assert!(report.contains("up to date"), "report: {report}");
}

#[test]
// spec: CLI-147
fn check_report_pinned_below_says_not_downgrading() {
    // The report for PinnedBelowCurrent must name both versions and say
    // "not downgrading" -- it must NOT say "up to date".
    let d = Decision::PinnedBelowCurrent;
    let report = check_report("0.3.0", "0.1.0", &d, "x86_64-unknown-linux-musl");
    assert!(report.contains("0.1.0"), "pinned version missing: {report}");
    assert!(
        report.contains("0.3.0"),
        "running version missing: {report}"
    );
    assert!(
        report.contains("not downgrading"),
        "must say 'not downgrading': {report}"
    );
    assert!(
        !report.contains("up to date"),
        "must NOT say 'up to date': {report}"
    );
}

#[test]
// spec: CLI-141
fn check_report_up_to_date_when_equal() {
    // When the running and target versions are equal, "up to date" regardless
    // of explicit; tests the UpToDate arm of check_report directly.
    let d = Decision::UpToDate;
    let report = check_report("0.3.0", "0.3.0", &d, "x86_64-unknown-linux-musl");
    assert!(report.contains("up to date"), "report: {report}");
    assert!(
        !report.contains("not downgrading"),
        "must NOT say 'not downgrading': {report}"
    );
}

// spec: STO-52
#[test]
fn the_download_budget_is_never_the_metadata_budget() {
    // The updater's timeout is a whole-request budget, body included, not a
    // connect timeout, so the value that bounds a release lookup would abort a
    // healthy multi-megabyte download on a slow link. The download gets the
    // ceiling instead, and a knob set above the ceiling still wins.
    let guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let orig = std::env::var("MIND_HTTP_TIMEOUT_SECS").ok();

    // SAFETY: ENV_LOCK is held across every mutation and read below.
    unsafe { std::env::remove_var("MIND_HTTP_TIMEOUT_SECS") };
    let (default_lookup, default_download) = (lookup_timeout(), download_timeout());

    unsafe { std::env::set_var("MIND_HTTP_TIMEOUT_SECS", "30") };
    let (raised_lookup, raised_download) = (lookup_timeout(), download_timeout());

    unsafe { std::env::set_var("MIND_HTTP_TIMEOUT_SECS", "900") };
    let above_ceiling = download_timeout();

    // Restore before any assertion can panic and leave the env corrupted.
    // SAFETY: ENV_LOCK is still held.
    unsafe {
        match orig {
            Some(v) => std::env::set_var("MIND_HTTP_TIMEOUT_SECS", v),
            None => std::env::remove_var("MIND_HTTP_TIMEOUT_SECS"),
        }
    }
    drop(guard);

    assert_eq!(default_lookup.as_secs(), 15, "the default metadata budget");
    assert_eq!(
        default_download.as_secs(),
        600,
        "the download must get the 600s ceiling, not the 15s metadata budget"
    );
    assert_eq!(
        raised_lookup.as_secs(),
        30,
        "MIND_HTTP_TIMEOUT_SECS sets the metadata budget"
    );
    assert_eq!(
        raised_download.as_secs(),
        600,
        "a knob below the ceiling must not shrink the download budget"
    );
    assert_eq!(
        above_ceiling.as_secs(),
        900,
        "a knob above the ceiling wins: raising it asks for more room, not less"
    );
}

// spec: STO-76
#[test]
fn validated_target_strips_exactly_one_leading_v() {
    assert_eq!(validated_target("1.2.3").unwrap(), "1.2.3");
    assert_eq!(
        validated_target("v1.2.3").unwrap(),
        "1.2.3",
        "`--to v1.2.3` must behave identically to `--to 1.2.3`"
    );
    assert_eq!(validated_target("v1.2.3-rc1").unwrap(), "1.2.3-rc1");
    assert!(
        validated_target("vv1.2.3").is_err(),
        "only one leading `v` is stripped, so the second one must fail validation"
    );
}

// The release tag the updater looks up is `v<version>`, built from the
// ALREADY-validated (and `v`-stripped) version. Pinning `--to v1.2.3` must
// therefore request `v1.2.3`, not `vv1.2.3`, which is a tag no release carries.
// spec: CLI-142 STO-76
#[test]
fn an_explicit_target_pins_a_single_v_prefixed_release_tag() {
    use self_update::UpdateConfig as _;
    let version = validated_target("v1.2.3").expect("a plain version validates");
    let upd = updater(
        "x86_64-unknown-linux-musl",
        Some(&version),
        download_timeout(),
    )
    .expect("building the updater must not require the network");
    assert_eq!(upd.release_tag(), Some("v1.2.3"));
}

// With no explicit target the updater is left unpinned, so the lookup goes to
// the `releases/latest` endpoint rather than to a tag.
// spec: CLI-140
#[test]
fn no_explicit_target_leaves_the_updater_unpinned() {
    use self_update::UpdateConfig as _;
    let upd = updater("x86_64-unknown-linux-musl", None, lookup_timeout())
        .expect("building the updater must not require the network");
    assert_eq!(upd.release_tag(), None);
    assert_eq!(
        upd.target(),
        "x86_64-unknown-linux-musl",
        "the resolved triple selects the release asset (STO-65)"
    );
}

// spec: STO-88
#[test]
fn the_embedded_key_is_release_pub() {
    let public = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/release.pub"))
        .expect("read release.pub");
    assert_eq!(
        public.len(),
        32,
        "release.pub is a raw ed25519 verifying key"
    );
    assert_eq!(KEYS[..], [public.as_slice()]);
}

// spec: STO-88
#[test]
fn an_unsigned_archive_is_a_signature_verification_failure() {
    let n = MKTEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("mind-evolve-unsigned-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    let archive = dir.join("mind-1.2.3-x86_64-unknown-linux-musl.tar.gz");
    // A gzip stream with no zipsign signature in it.
    std::fs::write(
        &archive,
        [
            0x1f, 0x8b, 0x08, 0, 0, 0, 0, 0, 0, 0xff, 0x03, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        ],
    )
    .expect("write archive");
    let err = self_update::verify_signature(&archive, &KEYS)
        .expect_err("an unsigned archive must not verify");
    let mapped = map_update_error(err);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        matches!(mapped, MindError::SignatureVerificationFailed { .. }),
        "{mapped:?}"
    );
    assert_eq!(mapped.kind(), "signature-verification-failed");
}

// The crate's variant is `#[non_exhaustive]`, so the error comes from a real
// capped download of a loopback response.
// spec: STO-96
#[test]
fn a_download_over_the_cap_is_refused_naming_the_limit() {
    use std::io::{Read as _, Write as _};
    let upd = updater("x86_64-unknown-linux-musl", None, download_timeout())
        .expect("building the updater must not require the network");
    // The crate keeps the accessor private, so read the setting off `Debug`.
    let set = format!("max_download_size: Some({MAX_DOWNLOAD_BYTES})");
    assert!(format!("{upd:?}").contains(&set), "{upd:?}");

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let url = format!("http://{}/mind.tar.gz", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let (mut conn, _) = listener.accept().expect("accept");
        let _ = conn.read(&mut [0u8; 4096]);
        let _ =
            conn.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 64\r\nConnection: close\r\n\r\n");
        let _ = conn.write_all(&[0u8; 64]);
    });
    let mut out = Vec::new();
    let err = self_update::Download::from_url(&url)
        .max_download_size(16)
        .download_to(&mut out)
        .expect_err("a body over the cap must fail");
    server.join().expect("server thread");
    assert!(out.is_empty(), "nothing past the cap is written");

    let mapped = map_update_error(err);
    assert_eq!(mapped.kind(), "download-failed", "{mapped:?}");
    let msg = mapped.to_string();
    assert!(
        msg.contains(&url) && msg.contains("larger than the 16 byte limit"),
        "{msg}"
    );
}

// spec: PRG-4
#[test]
fn evolve_steps_are_labeled_and_the_crate_draws_no_bar_of_its_own() {
    use self_update::UpdateConfig;
    assert_eq!(LOOKUP_STEP, "checking for the latest mind release");
    assert_eq!(download_step("1.2.3"), "downloading mind 1.2.3");
    let upd = updater(
        "x86_64-unknown-linux-musl",
        Some("1.2.3"),
        download_timeout(),
    )
    .expect("building the updater must not require the network");
    assert!(
        !upd.show_download_progress(),
        "the download is a progress step, not the crate's bar"
    );
}

// spec: CLI-217
#[test]
fn download_banner_is_suppressed_under_json() {
    // `evolve` writes its own document straight to stdout, so it is exempt from
    // CLI-217's structural fd-1 protection and this guard is the only thing
    // keeping the progress line out of a `--json` run's single document. The
    // text-mode branch is asserted too, so deleting the line outright rather
    // than routing it fails here instead of passing by coincidence.
    assert_eq!(
        download_banner(true, "1.2.3", "x86_64-unknown-linux-musl"),
        None,
        "--json must emit no progress line"
    );
    let line = download_banner(false, "1.2.3", "x86_64-unknown-linux-musl")
        .expect("text mode must still announce the download");
    assert!(
        line.contains("downloading mind 1.2.3"),
        "the banner must name the version being installed: {line}"
    );
    assert!(
        line.contains("x86_64-unknown-linux-musl"),
        "the banner must name the artifact's target triple: {line}"
    );
}

// spec: TUI-61
#[test]
fn mktemp_dir_prefixed_creates_a_fresh_directory() {
    // The directory must exist after the call returns and must be empty.
    let dir = mktemp_dir_prefixed("mind-test").expect("mktemp_dir_prefixed");
    let exists = dir.is_dir();
    let named = dir
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with("mind-test-"));
    let _ = std::fs::remove_dir_all(&dir);
    assert!(exists, "the directory must be created: {dir:?}");
    assert!(
        named,
        "the caller's prefix must name the directory: {dir:?}"
    );
}

// spec: TUI-61
#[test]
fn mktemp_dir_prefixed_yields_distinct_paths() {
    // Two successive calls must return different paths (the sequence number
    // component guarantees this within a process), and both must be creatable
    // -- proving the exclusive-create semantics would reject a pre-existing dir.
    let a = mktemp_dir_prefixed("mind-test").expect("first mktemp_dir_prefixed");
    let b = mktemp_dir_prefixed("mind-test").expect("second mktemp_dir_prefixed");
    let _ = std::fs::remove_dir_all(&a);
    let _ = std::fs::remove_dir_all(&b);
    assert_ne!(a, b, "successive calls must yield distinct paths");
}

// ---- STO-65: target triple visible before download ------------------------

#[test]
// spec: STO-65
fn check_report_includes_the_target_triple_in_every_branch() {
    // The resolved artifact target triple must be visible in the --check
    // report BEFORE anything is downloaded, in all three decision branches,
    // without disturbing the existing wording (each existing assertion in
    // check_report_reflects_the_decision_without_network /
    // check_report_pinned_below_says_not_downgrading /
    // check_report_up_to_date_when_equal must still hold).
    let triple = "x86_64-unknown-linux-musl";

    let update = decision("0.2.0", "0.3.0", false);
    let report = check_report("0.2.0", "0.3.0", &update, triple);
    assert!(
        report.contains(triple),
        "Update report must include the target triple: {report}"
    );
    assert!(
        report.contains("available"),
        "Update report must keep the existing wording: {report}"
    );

    let up_to_date = decision("0.3.0", "0.3.0", false);
    let report = check_report("0.3.0", "0.3.0", &up_to_date, triple);
    assert!(
        report.contains(triple),
        "UpToDate report must include the target triple: {report}"
    );
    assert!(
        report.contains("up to date"),
        "UpToDate report must keep the existing wording: {report}"
    );

    let pinned_below = Decision::PinnedBelowCurrent;
    let report = check_report("0.3.0", "0.1.0", &pinned_below, triple);
    assert!(
        report.contains(triple),
        "PinnedBelowCurrent report must include the target triple: {report}"
    );
    assert!(
        report.contains("not downgrading"),
        "PinnedBelowCurrent report must keep the existing wording: {report}"
    );
}

#[test]
// spec: STO-65
fn check_report_target_triple_distinguishes_musl_from_gnu() {
    // The whole point: a gnu -> musl artifact swap must be visible in the
    // report text, not just silently resolved. A musl triple must not read
    // as a gnu triple and vice versa.
    let musl_report = check_report(
        "0.2.0",
        "0.3.0",
        &Decision::Update,
        "x86_64-unknown-linux-musl",
    );
    assert!(musl_report.contains("musl"), "{musl_report}");
    assert!(!musl_report.contains("gnu"), "{musl_report}");

    let gnu_report = check_report(
        "0.2.0",
        "0.3.0",
        &Decision::Update,
        "x86_64-unknown-linux-gnu",
    );
    assert!(gnu_report.contains("gnu"), "{gnu_report}");
}

// The --json shape (the `target_triple` key added alongside the existing
// `action`/`target`/`outcome` keys, none renamed) is covered end-to-end at
// the CLI level in tests/cli/ (`evolve_check_json_includes_target_triple_key`),
// which drives the real binary and the real `print_evolve_json`, rather than
// here: `print_evolve_json` writes straight to stdout via
// `crate::render::print_json`, so a src/ unit test cannot observe its output
// without capturing process stdout.

#[test]
// spec: STO-80
fn a_refused_request_renders_as_one_status_line_and_one_hint_line() {
    // Pins the shape the user actually reads, which the per-branch tests
    // above only assert pieces of: a status/endpoint line, then the hint on
    // its own line, and nothing else. `main` prints this after an `error: `
    // prefix and then walks the source chain, so a stray third line or a
    // trailing newline would show up as a blank line in the terminal.
    let msg = with_token_env(Some("t"), || {
        map_update_error(self_update::Error::http_status_error(401, API_URL))
    })
    .to_string();
    let lines: Vec<&str> = msg.lines().collect();
    assert_eq!(
        lines,
        vec![
            "GitHub rejected this request: HTTP 401 from \
                 https://api.github.com/repos/jaemk/mind/releases/latest",
            "hint: GH_TOKEN/GITHUB_TOKEN is set and was rejected; check that it is valid and \
                 not expired (gh auth status)",
        ],
        "the rendered shape changed: {msg:?}"
    );
}
