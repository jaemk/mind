//! `mind evolve` -- update the `mind` binary itself in place.
//!
//! The download, verification, extraction, and in-place swap are the
//! `self_update` crate's, driven through its github backend so the artifact
//! selection matches what `resources/install.sh` and the Homebrew formula
//! resolve (`mind-<version>-<target>.tar.gz`). What lives here is everything
//! around that: the platform triple, the up-to-date/downgrade decision, the
//! managed-policy check, the confirmation prompt, the `--json` result, and the
//! verifying keys the crate checks the archive's signature against.
//!
//! The decision logic (target triple, version comparison, report text) is pure,
//! so it is unit-testable with no network access. Only `run`'s tail, and the
//! updater it builds, touch the network.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use self_update::backends::github;

use crate::discovery::mindfile::version_at_least;
use crate::error::{MindError, Result};

const REPO_OWNER: &str = "jaemk";
const REPO_NAME: &str = "mind";
const REPO: &str = "jaemk/mind";

/// The release asset carrying the published digests (STO-47).
const SHA256SUMS_ASSET: &str = "SHA256SUMS";

/// The zipsign verifying keys a release archive must be signed by (STO-88).
/// The release workflow signs with the pair of `release.pub`; during a key
/// rotation this lists the old key and the new one.
const KEYS: [self_update::VerifyingKey; 1] = [*include_bytes!("../../release.pub")];

/// The most bytes one `evolve` download may stream (STO-96). A release archive
/// is about 6 MB. The cap has to outlast this binary: an old `mind` must still
/// be able to download any later release.
const MAX_DOWNLOAD_BYTES: u64 = 256 * 1024 * 1024;

/// Whether the running binary needs replacing.
#[derive(Debug, PartialEq, Eq)]
pub enum Decision {
    /// The running version already satisfies the target; nothing to do.
    UpToDate,
    /// The target is newer than the running version; replace the binary.
    Update,
    /// An explicit `--version` was pinned strictly BELOW the running version.
    /// We refuse to downgrade but report why rather than silently saying "up to date".
    // spec: CLI-147
    PinnedBelowCurrent,
}

/// Map an OS/arch pair to its release target triple, rejecting platforms with no
/// published artifact. Mirrors install.sh, which maps the same pairs and rejects
/// any other OS/arch combination.
pub fn target_triple(os: &str, arch: &str) -> Result<&'static str> {
    match (os, arch) {
        // Linux resolves to the statically linked musl artifact, matching
        // resources/install.sh: the gnu build carries the glibc floor of the
        // runner that produced it, so it fails to start on older
        // distributions after the download has already reported success.
        ("linux", "x86_64") => Ok("x86_64-unknown-linux-musl"),
        ("linux", "aarch64") => Ok("aarch64-unknown-linux-musl"),
        ("macos", "aarch64") => Ok("aarch64-apple-darwin"),
        // spec: STO-83
        ("macos", "x86_64") => Ok("x86_64-apple-darwin"),
        _ => Err(MindError::UnsupportedPlatform {
            os: os.to_string(),
            arch: arch.to_string(),
        }),
    }
}

/// Decide whether the running binary needs replacing.
///
/// - `explicit` is true when the caller supplied an explicit `--version` flag
///   (rather than resolving the latest release from the network).
///
/// When `explicit` is true and the pinned `target` is STRICTLY below `current`,
/// returns `PinnedBelowCurrent` instead of `UpToDate` so the caller can emit a
/// clear "not downgrading" message (CLI-147) rather than a misleading "up to date".
/// When the target equals the running version, `UpToDate` is always returned,
/// regardless of `explicit`. When the target is above `current`, `Update` is
/// returned regardless of `explicit`. When `current` and `target` share the
/// same NUMERIC base version (a "tie") but differ in their prerelease suffix
/// (or exactly one of them carries one), the tie is broken by prerelease
/// precedence -- see [`tie_break`] -- rather than assumed `UpToDate` (STO-77).
// spec: CLI-140 STO-77
pub fn decision(current: &str, target: &str, explicit: bool) -> Decision {
    if version_at_least(current, target) {
        if version_at_least(target, current) {
            // Both directions hold: current and target share the same
            // numeric base version. A byte-identical match aside, this is
            // NOT necessarily "up to date" -- a prerelease predates its base
            // release, and two prereleases of the same base order against
            // each other by semver precedence, so hand off to `tie_break`
            // rather than assuming `UpToDate` outright.
            return tie_break(current, target, explicit);
        }
        // current is STRICTLY above target numerically.
        if explicit {
            // target < current: explicit downgrade request we refuse.
            Decision::PinnedBelowCurrent
        } else {
            Decision::UpToDate
        }
    } else {
        Decision::Update
    }
}

/// Resolve a NUMERIC TIE between `current` and `target` (the same dotted base
/// version, as already established by the caller via `version_at_least` in
/// both directions) into a `Decision`, breaking the tie by prerelease
/// precedence instead of assuming `UpToDate` outright (STO-77).
///
/// Before this existed, `decision` only ever moved off a numeric tie in ONE
/// direction: a prerelease `current` onto its own (non-prerelease) base
/// `target`. Two other same-base pairings silently fell through to
/// `UpToDate`/no-op even under an explicit `--to`: two prereleases of the
/// same base ordered against each other (e.g. running `0.24.0-rc1`, pinning
/// `--to 0.24.0-rc2` -- the main reason to pin an rc at all), and a release
/// `current` explicitly pinned onto a same-base prerelease `target` (e.g.
/// running the released `0.24.0`, `--to 0.24.0-rc1`). Both are handled here.
///
/// - Byte-identical `current`/`target` strings are always `UpToDate`.
/// - A prerelease `current` vs. a plain-release `target` of the same base:
///   the prerelease predates the release, so `Update` (unconditional on
///   `explicit`, matching the pre-existing behavior this generalizes).
/// - A plain-release `current` vs. a same-base prerelease `target`: the
///   prerelease predates `current`, so an EXPLICIT pin here is a downgrade
///   request (`PinnedBelowCurrent`); a non-explicit target never reaches this
///   arm in practice (`releases/latest` never returns a prerelease), so it
///   degrades to `UpToDate` rather than a spurious refusal if it ever did.
/// - Two prereleases of the same base: compared via [`prerelease_cmp`]
///   (semver precedence). `target` ordering ABOVE `current` is `Update`;
///   BELOW is an explicit downgrade (`PinnedBelowCurrent`) or a non-explicit
///   `UpToDate`; equal precedence (but non-identical strings, e.g. differing
///   only in build metadata) is `UpToDate`.
fn tie_break(current: &str, target: &str, explicit: bool) -> Decision {
    if current == target {
        return Decision::UpToDate;
    }
    match (is_prerelease(current), is_prerelease(target)) {
        (false, false) => Decision::UpToDate,
        (true, false) => Decision::Update,
        (false, true) => {
            if explicit {
                Decision::PinnedBelowCurrent
            } else {
                Decision::UpToDate
            }
        }
        (true, true) => {
            let cp = prerelease_suffix(current).unwrap_or_default();
            let tp = prerelease_suffix(target).unwrap_or_default();
            match prerelease_cmp(cp, tp) {
                std::cmp::Ordering::Less => Decision::Update,
                std::cmp::Ordering::Equal => Decision::UpToDate,
                std::cmp::Ordering::Greater => {
                    if explicit {
                        Decision::PinnedBelowCurrent
                    } else {
                        Decision::UpToDate
                    }
                }
            }
        }
    }
}

/// Whether `v` carries a prerelease suffix (a `-` segment, e.g. `-dev` or
/// `-rc.2`, such as a fork or packager might append). Build metadata (`+...`)
/// is not a prerelease. Used by [`tie_break`] to classify a numeric-tie pair
/// before ordering it.
fn is_prerelease(v: &str) -> bool {
    v.split_once('+').map_or(v, |(base, _)| base).contains('-')
}

/// The prerelease suffix of `v` (the text after its first `-`, before any
/// `+build` segment), if any. `None` when `v` carries no prerelease.
///
/// Whole-string build-metadata stripping happens first (mirroring
/// `version_at_least`'s rationale): a `+` inside a dotted build-metadata
/// segment must never be mistaken for part of the prerelease suffix.
fn prerelease_suffix(v: &str) -> Option<&str> {
    let base_and_pre = v.split_once('+').map_or(v, |(base, _)| base);
    base_and_pre.split_once('-').map(|(_, pre)| pre)
}

/// Compare two semver-shaped dot-identifiers by semver precedence (informally
/// mirroring semver.org's precedence rule #11): a purely-numeric identifier
/// (all ASCII digits) compares numerically; anything else compares as ASCII
/// bytes; a numeric identifier ALWAYS has lower precedence than a
/// non-numeric one when the two are compared against each other (so `"9"` <
/// `"rc"`, not just `"9"` < `"9a"`).
fn semver_identifier_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let a_numeric = !a.is_empty() && a.bytes().all(|c| c.is_ascii_digit());
    let b_numeric = !b.is_empty() && b.bytes().all(|c| c.is_ascii_digit());
    match (a_numeric, b_numeric) {
        (true, true) => {
            // Values reaching here are already validated by
            // `is_plausible_release_tag`, but parse defensively (u128, with a
            // MAX fallback) rather than panicking on an implausibly long
            // numeric identifier.
            let an: u128 = a.parse().unwrap_or(u128::MAX);
            let bn: u128 = b.parse().unwrap_or(u128::MAX);
            an.cmp(&bn)
        }
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        (false, false) => a.cmp(b),
    }
}

/// Compare two prerelease suffixes (the text after `-`, before any `+build`)
/// by semver precedence: dot-separated identifiers compared pairwise via
/// [`semver_identifier_cmp`]; when one is a strict prefix of the other in
/// dot-identifiers (fewer fields), the SHORTER one has lower precedence
/// (`rc.1` < `rc.1.2`), matching semver.org's precedence rule #11.
fn prerelease_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let mut ai = a.split('.');
    let mut bi = b.split('.');
    loop {
        match (ai.next(), bi.next()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, Some(_)) => return std::cmp::Ordering::Less,
            (Some(_), None) => return std::cmp::Ordering::Greater,
            (Some(x), Some(y)) => {
                let c = semver_identifier_cmp(x, y);
                if c != std::cmp::Ordering::Equal {
                    return c;
                }
            }
        }
    }
}

/// The one-line status `--check` (and the run path) reports: the running version,
/// the target, and whether an update is pending. Pure so it is unit-testable
/// without touching the network.
///
/// `triple` is the resolved release target triple (`target_triple`) -- the exact
/// artifact `evolve` would fetch. It is appended as a trailing `-- target
/// <triple>` clause so the wording of each existing branch stays byte-for-byte
/// intact as a prefix (STO-65): the release artifacts recently changed from gnu
/// to musl on Linux, so surfacing which artifact is about to be downloaded,
/// before anything is fetched, lets a stale-glibc concern be caught at `--check`
/// time instead of after the swap.
// spec: CLI-141 STO-65
fn check_report(current: &str, target: &str, decision: &Decision, triple: &str) -> String {
    match decision {
        Decision::UpToDate => {
            format!("mind {current} is up to date (latest is {target}) -- target {triple}")
        }
        Decision::Update => {
            format!(
                "mind {current} -> {target} available; run `mind evolve` to update -- target {triple}"
            )
        }
        // spec: CLI-147
        Decision::PinnedBelowCurrent => {
            format!(
                "pinned {target} is below the running {current}; not downgrading -- target {triple}"
            )
        }
    }
}

/// Consult the managed policy for the self-update control (POL-51..POL-54).
///
/// Returns:
/// - `Ok(None)` when the policy allows `evolve` to any version (no pin).
/// - `Ok(Some(pin))` when the policy pins to a specific version (use as `--to`).
/// - `Err(SelfUpdatePolicy)` when `evolve` is disabled (POL-52) or when
///   `user_version` conflicts with the pin (POL-53).
///
/// Pure: no network call. `user_version` is the raw `--to` argument (`--version`
/// is a hidden deprecated alias for the same value; may have a leading `v`,
/// which is stripped before comparison).
pub(crate) fn check_policy_for_evolve(
    policy: Option<&crate::policy::Policy>,
    user_version: Option<&str>,
) -> Result<Option<String>> {
    use crate::policy::SelfUpdateControl;
    let Some(pol) = policy else {
        return Ok(None);
    };
    match pol.self_update_control() {
        SelfUpdateControl::Allowed => Ok(None),
        SelfUpdateControl::Disabled => Err(MindError::SelfUpdatePolicy {
            detail: "self-update is disabled by the managed policy".to_string(),
        }),
        SelfUpdateControl::Pinned(pin) => {
            if let Some(uv) = user_version {
                let uv_clean = uv.strip_prefix('v').unwrap_or(uv);
                if uv_clean != pin {
                    return Err(MindError::SelfUpdatePolicy {
                        detail: format!(
                            "managed policy pins self-update to {pin}; \
                             --to {uv_clean} conflicts with the pin"
                        ),
                    });
                }
            }
            Ok(Some(pin.clone()))
        }
    }
}

/// Whether `exe`, the canonicalized path of the running binary, lives in a
/// Homebrew Cellar (CLI-243). Homebrew installs every formula under
/// `<prefix>/Cellar/<formula>/<version>/` and links it into `<prefix>/bin`, so a
/// `Cellar` component in the resolved path means brew owns the binary.
pub(crate) fn is_homebrew_install(exe: &Path) -> bool {
    exe.components().any(|c| c.as_os_str() == "Cellar")
}

/// The running binary's path when Homebrew manages it, else `None`. The path is
/// canonicalized first so the `<prefix>/bin/mind` symlink resolves to its Cellar
/// target.
fn homebrew_exe() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let exe = std::fs::canonicalize(&exe).unwrap_or(exe);
    is_homebrew_install(&exe).then_some(exe)
}

/// `mind evolve [--check] [--yes] [--to <v>]` -- update the running binary.
///
/// `--to` (or its hidden deprecated alias `--version`) resolves the target
/// WITHOUT any network call, so `evolve --check --to <v>` is fully offline. With no `--version`, the
/// latest release is fetched from the GitHub API. `--check` reports the decision
/// and returns without downloading. Otherwise, unless `--yes`, it prompts before
/// replacing the binary.
pub fn run(
    paths: &crate::paths::Paths,
    check: bool,
    yes: bool,
    mut version: Option<String>,
) -> Result<()> {
    let current = env!("CARGO_PKG_VERSION");
    let os = std::env::consts::OS;
    let arch = std::env::consts::ARCH;
    // Resolve (and validate) the platform target up front, so an unsupported
    // platform fails before any network call.
    let target = target_triple(os, arch)?;

    // Load the managed policy and check the self-update control before any network
    // call (POL-51..POL-54). A machine with no policy file behaves exactly as today.
    let policy = paths.settings().policy()?;
    let policy_pin_active =
        if let Some(pin) = check_policy_for_evolve(policy.as_ref(), version.as_deref())? {
            // Policy pins to a specific version; behave as if --version <pin> was passed.
            version = Some(pin);
            true
        } else {
            false
        };

    // spec: CLI-243 -- a Homebrew-managed binary is brew's to replace. Refuse the
    // swap before any network call; `--check` still reports, with a pointer at
    // `brew upgrade`.
    let brew_exe = homebrew_exe();
    if let (Some(exe), false) = (&brew_exe, check) {
        return Err(MindError::HomebrewManaged {
            path: exe.display().to_string(),
        });
    }

    // Resolve the target version: an explicit --to (or a policy pin) bypasses the
    // network entirely; otherwise the latest published release is read through an
    // updater built for the lookup alone. Either way the resolved value is
    // validated before anything uses it (STO-76, STO-77).
    let explicit = version.is_some();
    let target_version = match version.as_deref() {
        Some(v) => validated_target(v)?,
        None => {
            // spec: PRG-4
            let _step = crate::progress::step(LOOKUP_STEP);
            validated_target(&latest_version(&updater(target, None, lookup_timeout())?)?)?
        }
    };

    let d = decision(current, &target_version, explicit);
    let out = crate::render::ctx();

    if check {
        // CLI-141: report and change nothing, without downloading.
        if out.json {
            let outcome = match d {
                Decision::UpToDate => "up-to-date",
                Decision::Update => "available",
                Decision::PinnedBelowCurrent => "not-downgrading",
            };
            return print_evolve_json(&target_version, outcome, target);
        }
        let marker = match d {
            Decision::UpToDate | Decision::PinnedBelowCurrent => out.ok(),
            Decision::Update => out.warn(),
        };
        println!(
            "{marker} {}",
            check_report(current, &target_version, &d, target)
        );
        if brew_exe.is_some() && matches!(d, Decision::Update) {
            println!("note: this mind is managed by Homebrew; update it with `brew upgrade mind`");
        }
        // spec: POL-66 -- when running is above the policy pin, warn that the pin is
        // an upper bound and does not downgrade. Human mode only; --json already
        // returned above.
        if matches!(d, Decision::PinnedBelowCurrent) && policy_pin_active {
            println!(
                "warning: running {current} differs from the managed policy pin \
                 {target_version}; the policy pin is an upper bound and does not downgrade"
            );
        }
        return Ok(());
    }

    match d {
        Decision::UpToDate => {
            if out.json {
                return print_evolve_json(&target_version, "up-to-date", target);
            }
            println!("{} mind {current} is already up to date", out.ok());
            return Ok(());
        }
        // spec: CLI-147 -- explicit pin below running version: report and exit 0,
        // do NOT download or replace the binary.
        Decision::PinnedBelowCurrent => {
            if out.json {
                return print_evolve_json(&target_version, "not-downgrading", target);
            }
            println!(
                "{} {}",
                out.ok(),
                check_report(current, &target_version, &d, target)
            );
            // spec: POL-66 -- when running is above the policy pin, warn that the pin
            // is an upper bound and does not downgrade. Human mode only; --json already
            // returned above.
            if policy_pin_active {
                println!(
                    "warning: running {current} differs from the managed policy pin \
                     {target_version}; the policy pin is an upper bound and does not downgrade"
                );
            }
            return Ok(());
        }
        Decision::Update => {}
    }

    if !yes {
        // spec: LIFE-45 -- B1: `--json` is non-interactive, mirroring DEP-60: a
        // non-TTY run or a `--json` run without `--yes` refuses rather than
        // swapping the binary unprompted.
        if !crate::hook::is_tty() || out.json {
            return Err(MindError::ConfirmationRequired {
                action: format!("updating mind to {target_version}"),
            });
        }
        if !crate::commands::confirm(&format!("update mind to {target_version}?"))? {
            println!("aborted; nothing changed");
            return Ok(());
        }
    }

    // Pin the updater to the version that was decided on and confirmed, so the
    // release that gets installed is that one even if a newer one is published in
    // between.
    let upd = updater(target, Some(&target_version), download_timeout())?;
    download_and_swap(paths, upd, current, &target_version, target)
}

/// Emit the structured `evolve` result (CLI-153) under `--json`.
///
/// `target_triple` adds the `target_triple` key (STO-65) alongside the existing
/// `action`/`target`/`outcome` keys, which are never renamed: `--json` consumers
/// already depend on those names.
fn print_evolve_json(version: &str, outcome: &str, target_triple: &str) -> Result<()> {
    crate::render::print_json(&serde_json::json!({
        "schema": 1,
        "action": "evolve",
        "target": version,
        "target_triple": target_triple,
        "outcome": outcome,
    }))
}

/// The github updater for the `mind` release repo.
///
/// Everything the crate would drive itself is turned off: `evolve` prints its own
/// progress lines and runs its own `[y/N]` prompt (CLI-141) after its own
/// decision (CLI-140, STO-77), so the crate's release-status block and
/// confirmation are suppressed. What it *is* used for is the transport, the
/// asset selection, the verification gates, and the swap.
///
/// `tag` pins a release (`--to`, or a managed-policy pin); `None` leaves the
/// updater on the latest release, which is what `latest_version` reads.
///
/// - `target` is the resolved triple (STO-65), so the musl artifact is selected
///   on linux exactly as `resources/install.sh` does.
/// - `checksum_from_asset("SHA256SUMS")` is STO-47: the digests published beside
///   the release are fetched and the entry for the selected artifact is verified
///   before anything is extracted.
/// - `verifying_keys(KEYS)` is STO-88: the archive must carry a zipsign
///   signature by a key built into this binary, checked before extraction.
/// - `check_install_path_writable(true)` moves the "cannot replace this binary"
///   failure (STO-45) ahead of the download instead of after it.
/// - `timeout` bounds each request the updater makes. It is a WHOLE-request
///   budget, body included, not a connect timeout, so the two callers pass
///   different values: see `lookup_timeout` and `download_timeout` (STO-52).
fn updater(
    target: &str,
    tag: Option<&str>,
    timeout: std::time::Duration,
) -> Result<github::Update> {
    let mut builder = github::Update::configure();
    builder
        .repo_owner(REPO_OWNER)
        .repo_name(REPO_NAME)
        .bin_name("mind")
        .target(target)
        .current_version(env!("CARGO_PKG_VERSION"))
        // GH_TOKEN / GITHUB_TOKEN when set, which lifts GitHub's 60/hour
        // per-IP anonymous limit; absent, the request goes out unauthenticated.
        .auth_token_from_env()
        // spec: STO-52
        .timeout(timeout)
        // spec: STO-96
        .max_download_size(MAX_DOWNLOAD_BYTES)
        .no_confirm(true)
        .show_output(false)
        // spec: PRG-4 -- the download is a progress step like every other
        // network step, so the crate's own download bar stays off.
        .show_download_progress(false)
        .check_install_path_writable(true)
        // spec: STO-47
        .checksum_from_asset(SHA256SUMS_ASSET)
        // spec: STO-88
        .verifying_keys(KEYS);
    if let Some(tag) = tag {
        builder.release_tag(format!("v{tag}"));
    }
    builder.build().map_err(map_update_error)
}

/// Validate a resolved target version and normalize it (one leading `v` off).
///
/// The value reaches here either from an explicit `--to` (or a managed-policy
/// pin) or from the release API's `tag_name`, and is validated the same way in
/// both cases, immediately on resolution and before anything downstream uses it:
/// the release-tag lookup it drives, the confirmation prompt it is echoed into,
/// and the `--json` result.
///
/// spec: STO-76 -- a value carrying path segments (a repo/release takeover, a
/// TLS-intercepting proxy, or a `--to` copied from a malicious "run these steps"
/// doc) would otherwise be interpolated into a request path and shown to the
/// user as the version they are approving.
///
/// This uses `is_plausible_release_tag`, NOT `is_plausible_version`: the two
/// answer different questions (see `is_plausible_release_tag`'s doc). A release
/// tag legitimately carries a semver prerelease/build suffix (`evolve --to
/// 1.2.3-rc1` is the only way to reach a prerelease, since `releases/latest`
/// never surfaces one), so the validator accepts that shape while still
/// rejecting anything that could escape or split a URL path segment.
///
/// spec: STO-77 -- a rejected value is `SelfUpdateInvalidTarget`, NOT
/// `SelfUpdatePolicy`: the latter's JSON `kind` (`self-update-policy`) reads as
/// a managed-policy refusal, which this is not.
///
/// Only ONE leading `v` is stripped, so `--to v1.2.3` behaves identically to
/// `--to 1.2.3` while `--to vv1.2.3` still fails validation.
// spec: STO-76 STO-77
fn validated_target(raw: &str) -> Result<String> {
    let value = raw.strip_prefix('v').unwrap_or(raw).to_string();
    if !crate::discovery::mindfile::is_plausible_release_tag(&value) {
        return Err(MindError::SelfUpdateInvalidTarget { value });
    }
    Ok(value)
}

/// The version of the latest published release (the `releases/latest` endpoint,
/// which never surfaces a prerelease), with the leading `v` already stripped.
fn latest_version(upd: &github::Update) -> Result<String> {
    let releases = upd.get_latest_release().map_err(map_update_error)?;
    let release = releases.latest().ok_or_else(|| MindError::DownloadFailed {
        url: format!("https://api.github.com/repos/{REPO}/releases/latest"),
        reason: "the release listing is empty".to_string(),
    })?;
    Ok(release.version().to_string())
}

/// Download the release archive, verify it, and replace the running executable.
///
/// Holds the global exclusive lock (STO-46) for the entire download-and-swap
/// step so two concurrent `mind evolve` invocations cannot race. The lock is
/// taken here, after the network-free decision and the prompt, so `evolve
/// --check` and a declined prompt never contend for it (STO-48).
fn download_and_swap(
    paths: &crate::paths::Paths,
    upd: github::Update,
    current: &str,
    target_version: &str,
    target_triple: &str,
) -> Result<()> {
    // spec: STO-46 -- hold the exclusive lock for the entire download-and-swap.
    let mut lock = crate::lock::open(paths)?;
    let _guard = lock.write()?;

    let out = crate::render::ctx();
    if let Some(line) = download_banner(out.json, target_version, target_triple) {
        println!("{line}");
    }

    {
        // spec: PRG-4 -- the checksum fetch, download, signature check, and
        // swap; the crate prints nothing itself (`show_output(false)`).
        let _step = crate::progress::step(download_step(target_version));
        upd.update().map_err(map_update_error)?;
    }

    if out.json {
        return print_evolve_json(target_version, "updated", target_triple);
    }
    println!("{} updated mind {current} -> {target_version}", out.ok());
    Ok(())
}

/// The progress step over the latest-release lookup (PRG-4).
const LOOKUP_STEP: &str = "checking for the latest mind release";

/// The progress step over the download and swap (PRG-4).
fn download_step(target_version: &str) -> String {
    format!("downloading mind {target_version}")
}

/// The "downloading mind <version>" line, or `None` under `--json`.
///
/// `evolve` writes its own document straight to stdout rather than through
/// `commands/`, so it gets none of CLI-217's structural protection: this guard
/// is the only thing keeping a progress line out of `--json` stdout, which has to
/// stay a single machine-readable document. Returning an `Option` rather than
/// printing inline keeps that decision unit-testable without a download.
// spec: CLI-217
fn download_banner(json: bool, target_version: &str, target_triple: &str) -> Option<String> {
    if json {
        return None;
    }
    let out = crate::render::ctx();
    Some(format!(
        "{} downloading mind {target_version} ({})",
        out.bullet(),
        out.dim(&format!("{target_triple} from {REPO}"))
    ))
}

/// Map an updater failure onto mind's structured errors (no stringly-typed
/// errors leak out of this module).
///
/// The mappings that matter are the ones a caller acts on: a missing or bad
/// signature (STO-88) and a digest mismatch (STO-47) keep their own variants
/// and exit codes rather than collapsing into a generic download failure, and
/// an unwritable target keeps the actionable "reinstall with privileges"
/// wording (STO-45). Anything else is a download failure carrying the crate's
/// message, sanitized: a hostile endpoint controls parts of it (STO-54).
fn map_update_error(e: self_update::Error) -> MindError {
    let release_url = format!("https://github.com/{REPO}/releases");
    match e {
        // spec: STO-88
        ref bad @ (self_update::Error::Signature(_)
        | self_update::Error::NoSignatures(_)
        | self_update::Error::SignatureNonUTF8) => MindError::SignatureVerificationFailed {
            reason: crate::sanitize::strip_ansi(&bad.to_string()),
        },
        // spec: STO-47
        self_update::Error::ChecksumMismatch {
            expected, computed, ..
        } => MindError::DigestMismatch {
            url: release_url,
            expected,
            actual: computed,
        },
        // spec: STO-47 -- a release with no usable SHA256SUMS entry is a
        // refusal, not a silently unverified install.
        self_update::Error::ChecksumSourceInvalid { asset, reason, .. } => {
            MindError::DigestMismatch {
                url: release_url,
                expected: format!(
                    "(from {SHA256SUMS_ASSET}: {})",
                    crate::sanitize::strip_ansi(&reason)
                ),
                actual: crate::sanitize::strip_ansi(&asset),
            }
        }
        // spec: STO-45
        self_update::Error::InstallPathNotWritable { path, .. } => MindError::TargetNotWritable {
            path: path.display().to_string(),
        },
        // spec: STO-96
        self_update::Error::DownloadTooLarge { url, max_bytes, .. } => MindError::DownloadFailed {
            url: crate::sanitize::strip_ansi(&url),
            reason: format!("the file is larger than the {max_bytes} byte limit"),
        },
        // No asset for this platform's triple in the release.
        self_update::Error::NoReleaseFound { .. } => MindError::ReleaseAssetEmpty,
        // spec: STO-80 -- a spent quota and a rejected credential are the two
        // failures whose fix is a token, so they get the token hint instead of
        // `maybe_proxy_hint`'s transport advice.
        ref rate_limited @ self_update::Error::RateLimited { .. } => {
            auth_refusal(rate_limited, true)
        }
        ref unauthorized @ self_update::Error::Unauthorized { .. } => {
            auth_refusal(unauthorized, false)
        }
        other => MindError::DownloadFailed {
            url: release_url,
            reason: maybe_proxy_hint(&other.to_string()),
        },
    }
}

/// Phrases that identify a TLS trust failure rather than a transport failure
/// (STO-79). Matched case-insensitively against the sanitized reason.
///
/// The first is rustls's own wording, which is what mind's client produces --
/// verified against a local server presenting a cert from an untrusted CA. The
/// rest cover the other spellings a reader is likely to paste into a bug
/// report (OpenSSL's, and the self-signed variant of the same root cause).
const CERT_MARKERS: &[&str] = &[
    "invalid peer certificate",
    "certificate verify",
    "unknownissuer",
    "self-signed certificate",
];

/// Append a setup hint when the failure has a known, actionable cause.
///
/// Two causes, with different fixes, so they get different hints and never both
/// fire: a proxy error means the request could not REACH the endpoint, a
/// certificate error means it reached it and would not TRUST it. Proxy is
/// checked first because a 407 is answered by the proxy before any certificate
/// is presented.
///
/// The text comes from the HTTP client and, through it, from the endpoint,
/// which is untrusted (a MITM'd or hostile endpoint controls those bytes). It
/// is sanitized via `strip_ansi` before being embedded in the returned string
/// (STO-54).
// spec: STO-54, STO-79
fn maybe_proxy_hint(reason: &str) -> String {
    let reason = crate::sanitize::strip_ansi(reason);
    let lower = reason.to_ascii_lowercase();
    if reason.contains("407") || lower.contains("proxy") {
        format!(
            "{reason}\nhint: if you are behind a proxy, set HTTPS_PROXY or HTTP_PROXY \
             (e.g. export HTTPS_PROXY=http://proxy.example.com:8080)"
        )
    } else if CERT_MARKERS.iter().any(|m| lower.contains(m)) {
        // mind verifies against the machine's trust store (STO-78), so the fix
        // is to put the CA there -- not to relax verification, which `evolve`
        // offers no way to do.
        format!(
            "{reason}\nhint: mind verifies TLS against your machine's certificate store. \
             If your network intercepts HTTPS with a company CA, install that CA in the \
             system store, or point mind at a bundle containing it \
             (e.g. export SSL_CERT_FILE=/path/to/corporate-ca.pem)"
        )
    } else {
        reason
    }
}

/// Whether the environment supplied a token the updater would have sent.
///
/// Only decides WHICH hint to print; the lookup that authorizes the request is
/// the updater crate's `auth_token_from_env`, whose variable list
/// [`crate::settings::GITHUB_TOKEN_VARS`] mirrors.
///
/// Matches the crate's emptiness rule (a variable set to whitespace is no token),
/// so the hint does not claim the request was authenticated when it was not.
fn auth_token_in_env() -> bool {
    crate::settings::Env.github_token_set()
}

/// The remedy line for a refused request (STO-80), chosen by whether the
/// environment actually supplied a token.
///
/// GitHub's anonymous budget is 60 requests/hour counted per SOURCE IP, so on a
/// NAT'd or proxied corporate egress it is shared with everyone else on that IP
/// and is routinely exhausted by other people entirely. The remedy is a token,
/// and it is named ONLY when none is set: telling someone to set a variable they
/// already set sends them after the wrong thing.
///
/// `rate_limited` splits the two token-set cases, which have opposite fixes: a
/// spent quota on a valid token is a wait, a rejected credential is not.
// spec: STO-80
fn token_hint(rate_limited: bool) -> &'static str {
    match (auth_token_in_env(), rate_limited) {
        (false, _) => {
            "hint: the request went out unauthenticated, and GitHub's anonymous budget of 60 \
             requests/hour is counted per source IP, so a NAT'd or proxied network shares one \
             budget. Set GH_TOKEN or GITHUB_TOKEN for the authenticated 5000/hour budget, e.g. \
             GH_TOKEN=$(gh auth token) mind evolve"
        }
        (true, true) => {
            "hint: GH_TOKEN/GITHUB_TOKEN is set, so this is that token's own budget; retry once \
             it resets"
        }
        (true, false) => {
            "hint: GH_TOKEN/GITHUB_TOKEN is set and was rejected; check that it is valid and not \
             expired (gh auth status)"
        }
    }
}

/// Render a wait in the units a reader thinks in (STO-80).
///
/// A GitHub primary rate limit resets up to an hour out, so the raw value is
/// routinely four digits of seconds -- `2411s` is a number the reader has to do
/// arithmetic on before it means anything.
///
/// At most two units, largest first, so the value stays short and the precision
/// stays proportionate: seconds are dropped once there is an hour to report,
/// where they are noise. A zero component is omitted rather than padded (`1h`,
/// not `1h0m`), and a wait under a minute keeps its seconds.
// spec: STO-80
fn humanize_secs(secs: u64) -> String {
    let (hours, minutes, seconds) = (secs / 3600, (secs % 3600) / 60, secs % 60);
    match (hours, minutes, seconds) {
        (0, 0, s) => format!("{s}s"),
        (0, m, 0) => format!("{m}m"),
        (0, m, s) => format!("{m}m{s}s"),
        (h, 0, _) => format!("{h}h"),
        (h, m, _) => format!("{h}h{m}m"),
    }
}

/// Compose the message for a request the endpoint refused (STO-80).
///
/// The message is built from the error's accessors rather than its `Display`,
/// which appends its own generic "set an auth token to raise the limit" advice:
/// that duplicates `token_hint`'s unauthenticated branch and flatly contradicts
/// its token-set branch, where a token IS set and the fix is to wait.
///
/// `rate_limited` is the caller's variant match, not a re-derivation: the crate
/// already decided (a 429, or a 403 whose headers report a spent quota or a
/// `Retry-After`), and that decision is the whole reason the two variants exist.
///
/// The URL is endpoint-derived, so it is sanitized before it is embedded
/// (STO-54), exactly as in `maybe_proxy_hint`.
// spec: STO-80 STO-54
fn auth_refusal(err: &self_update::Error, rate_limited: bool) -> MindError {
    let what = if rate_limited {
        "rate limited"
    } else {
        "rejected"
    };
    // Both accessors are `Some` for these two variants; the fallbacks keep the
    // message well-formed rather than asserting on the crate's internals.
    let status = err
        .http_status()
        .map(|s| format!("HTTP {s}"))
        .unwrap_or_else(|| "a refusal".to_string());
    let url = crate::sanitize::strip_ansi(err.url().unwrap_or("the GitHub API"));
    // `rate_limit_delay` folds `Retry-After` and the quota reset into one wait,
    // preferring the server's explicit `Retry-After`; it is `None` when neither
    // is known (a bare 429) and on every `Unauthorized`.
    let wait = err
        .rate_limit_delay()
        .map(|d| format!(" (retry in {})", humanize_secs(d.as_secs())))
        .unwrap_or_default();
    MindError::SelfUpdateRefused {
        reason: format!(
            "GitHub {what} this request: {status} from {url}{wait}\n{}",
            token_hint(rate_limited)
        ),
    }
}

/// Per-process counter that makes successive `mktemp_dir` calls within the same
/// process yield distinct paths even when the wall-clock resolution is coarser
/// than the interval between calls.
static MKTEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Create an unpredictably-named, exclusively-owned temp directory under a
/// caller-chosen name prefix. The name combines the prefix, the PID, a subsecond
/// wall-clock timestamp, and a per-process sequence number so that:
///
/// - two successive calls within the same process always yield distinct paths
///   (the sequence number), and
/// - the path is hard to predict from outside (the nanos component varies with
///   the exact call time).
///
/// `create_dir` (not `create_dir_all`) gives exclusive-creation semantics: if the
/// directory already exists the call fails rather than silently reusing it, which
/// prevents a local attacker from pre-creating the path.
///
/// The only caller left is `tui::action`'s stdout-capture file (TUI-61); the
/// `evolve` download staging that used to share this is the updater's own
/// `tempfile::TempDir` now.
// spec: TUI-61
pub(crate) fn mktemp_dir_prefixed(prefix: &str) -> Result<std::path::PathBuf> {
    let pid = std::process::id();
    let seq = MKTEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    let base = std::env::temp_dir().join(format!("{prefix}-{pid}-{nanos}-{seq}"));
    // Exclusive creation: fails if the path already exists.
    std::fs::create_dir(&base).map_err(|e| MindError::io(&base, e))?;
    // 0700: only the owning process can enter or read the directory.
    #[cfg(unix)]
    std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o700))
        .map_err(|e| MindError::io(&base, e))?;
    Ok(base)
}

/// Clamp the raw parsed value of `MIND_HTTP_TIMEOUT_SECS` to the usable range.
///
/// A value of 0 is treated the same as a missing value and falls back to 15:
/// both `--connect-timeout 0` (curl) and `--timeout=0` (wget) mean "no limit",
/// which silently defeats the intent of the knob (STO-52).
// spec: STO-52
pub(crate) fn clamp_http_timeout(raw: Option<u64>) -> u64 {
    match raw {
        None | Some(0) => 15,
        Some(n) => n,
    }
}

/// Read the connect-timeout from `MIND_HTTP_TIMEOUT_SECS` (STO-52).
/// Falls back to 15 on a missing, non-numeric, or zero value.
fn http_timeout_secs() -> u64 {
    clamp_http_timeout(crate::settings::Env.http_timeout_secs())
}

/// The ceiling on the artifact download (STO-52), matching the `--max-time 600`
/// `resources/install.sh` passes to curl.
const DOWNLOAD_TIMEOUT_CEILING_SECS: u64 = 600;

/// The budget for a metadata request (the release lookup, and the `SHA256SUMS`
/// fetch that rides along with the download updater): `MIND_HTTP_TIMEOUT_SECS`,
/// default 15 s.
fn lookup_timeout() -> std::time::Duration {
    std::time::Duration::from_secs(http_timeout_secs())
}

/// The budget for the download (STO-52).
///
/// The updater's timeout is a WHOLE-request budget, body included, not curl's
/// connect timeout, so the 15 s that bounds a metadata request would abort a
/// perfectly healthy multi-megabyte download on a slow link. The download gets
/// the 600 s ceiling instead, and a `MIND_HTTP_TIMEOUT_SECS` set ABOVE that wins
/// (someone raising the knob wants more room, not less).
fn download_timeout() -> std::time::Duration {
    std::time::Duration::from_secs(http_timeout_secs().max(DOWNLOAD_TIMEOUT_CEILING_SECS))
}

#[cfg(test)]
mod tests;
