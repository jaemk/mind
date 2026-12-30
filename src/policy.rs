//! Enterprise managed policy (POL-1..50).
//!
//! An organization distributes a policy file to a fixed per-OS system path. When
//! present, it is authoritative over user configuration: it restricts melding to
//! a trusted allowlist, can require pinned sources, declares an auto-meld base
//! set, can accept or forbid hooks (`[hooks]`, POL-77..79), and can lock the
//! agent homes ("lobes"). This module is the parsing and
//! validation barrier the enforcing verbs build on; it is pure (no enforcement
//! side effects) and fail-closed (a malformed or invalid policy is a hard error).
//!
//! The locate seam ([`locate_with`]) is factored out so the system-path/env
//! precedence (POL-1, POL-2) is unit-testable without touching `/etc`.
//!
//! Enforcement (`meld`/`sync`/`upgrade`/`config lobes`/`review`) consumes the
//! public API here.

use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::error::{MindError, Result};
use crate::hook::Ruling;
use crate::source::Pin;

/// The fixed per-OS system path the managed policy is read from (POL-1). Not
/// relocatable by `MIND_HOME` or other user environment (POL-2).
#[cfg(target_os = "macos")]
const SYSTEM_PATH: &str = "/Library/Application Support/mind/policy.toml";
#[cfg(not(target_os = "macos"))]
const SYSTEM_PATH: &str = "/etc/mind/policy.toml";

/// The fixed per-OS system policy path (POL-1).
pub(crate) fn system_path() -> PathBuf {
    PathBuf::from(SYSTEM_PATH)
}

/// One `[[sources.auto-meld]]` entry: an org-provisioned source plus its pin
/// (POL-30). The pin is normalized to the shared [`Pin`] enum so enforcement
/// reuses the same provisioning path as a user `meld`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutoMeld {
    /// The source identity or repo spec to provision.
    pub repo: String,
    /// The declared pin (tag, ref, follow-branch, or the default branch).
    pub pin: Pin,
    /// Install every item the source offers after successful provisioning (POL-58).
    /// When false (the default), `sync` registers the source only.
    pub install: bool,
    /// Run build hooks during the headless install pass (POL-59). Only meaningful
    /// when `install = true`; ignored otherwise.
    pub run_build_hooks: bool,
}

/// A parsed and validated managed policy (POL-3 authoritative when in effect).
#[derive(Debug, Clone)]
pub struct Policy {
    /// Trusted-source allowlist patterns (POL-10), raw as written.
    allow: Vec<String>,
    /// `[sources].lock`: the enforcement switch for `allow` (POL-11/13).
    lock: bool,
    /// `[sources].pinned`: require every meld to resolve to a tag/ref (POL-20).
    pinned: bool,
    /// `[sources].allow-local`: whether local-path and `file://` melds are
    /// permitted under a lock (POL-56/57). Defaults to `true` (preserves
    /// existing behavior).
    allow_local: bool,
    /// `[sources].allow-insecure-transport`: whether `http://` and `git://`
    /// sources are permitted (POL-70/71). Defaults to `true`.
    allow_insecure_transport: bool,
    /// `[sources].allow-version-ranges`: whether a version range counts as
    /// pinned under `pinned` (VER-100). An exact version always does.
    allow_version_ranges: bool,
    /// `[sources].auto-update`: the auto-update cap (AUP-30).
    auto_update: Option<crate::auto_update::Level>,
    /// `[[sources.auto-meld]]` base set (POL-30).
    auto_meld: Vec<AutoMeld>,
    /// `[lobes].lock`: pin the effective agent homes to `lobes_targets` (POL-40).
    lobes_lock: bool,
    /// `[lobes].targets`: policy-provided agent homes (POL-40/41).
    lobes_targets: Vec<String>,
    /// `[binary].self-update`: control over `mind evolve` (POL-51..54).
    self_update: SelfUpdateControl,
    /// `[hooks].accept`: the sources whose hooks run without the prompt
    /// (POL-77), raw as written.
    hooks_accept: Vec<String>,
    /// `[hooks].lock`: no other source's hooks run (POL-78).
    hooks_lock: bool,
    /// `[hooks].allow-accept-hooks`: whether `--accept-hooks` may be used
    /// (POL-79). Defaults to `true`.
    allow_accept_hooks: bool,
}

// --- TOML wire shape --------------------------------------------------------
//
// The parse is two-phase (POL-61):
//   1. A permissive probe (`RawPolicyProbe`) reads only `min-mind-version`
//      while silently ignoring all other keys. The version gate runs here.
//   2. The strict parse (`RawPolicy`, `deny_unknown_fields`) validates every
//      known key and rejects unknowns (POL-5).
// This ordering ensures a future-schema policy with `min-mind-version` set
// gives a clear "run `mind evolve`" error (POL-62) instead of an opaque
// "unknown field" error on whatever new key triggered the old binary.

/// Phase-1 probe: reads only `min-mind-version`; ignores all other keys
/// (NO `deny_unknown_fields`). Used to check the schema-version gate before
/// the strict parse fires (POL-61).
#[derive(Debug, Default, Deserialize)]
struct RawPolicyProbe {
    #[serde(default, rename = "min-mind-version")]
    min_mind_version: Option<String>,
}

/// The policy decision for `mind evolve` / `self-update` (POL-51..54).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SelfUpdateControl {
    /// `evolve` is allowed to any version (default when the key is absent or true).
    Allowed,
    /// `evolve` is disabled entirely; `--check` is also gated (POL-52).
    Disabled,
    /// `evolve` may only target this pinned version (behaves as `--to <pin>`).
    Pinned(String),
}

/// Raw deserialization shim for `[binary].self-update`, which accepts a bool OR
/// a version string (TOML's type-tagged values require an untagged enum).
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum RawSelfUpdate {
    Bool(bool),
    Pin(String),
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBinary {
    #[serde(default, rename = "self-update")]
    self_update: Option<RawSelfUpdate>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPolicy {
    /// Recognized by the strict parse so it is not rejected as an unknown key
    /// (POL-61). The actual version comparison runs in the phase-1 probe before
    /// this struct is ever populated.
    #[serde(default, rename = "min-mind-version")]
    #[expect(dead_code, reason = "accepted by the strict parse; the probe reads it")]
    min_mind_version: Option<String>,
    #[serde(default)]
    sources: RawSources,
    #[serde(default)]
    lobes: RawLobes,
    #[serde(default)]
    binary: RawBinary,
    #[serde(default)]
    hooks: RawHooks,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawHooks {
    #[serde(default)]
    accept: Vec<String>,
    #[serde(default)]
    lock: bool,
    #[serde(default = "default_true", rename = "allow-accept-hooks")]
    allow_accept_hooks: bool,
}

impl Default for RawHooks {
    fn default() -> Self {
        Self {
            accept: Vec::new(),
            lock: false,
            allow_accept_hooks: true,
        }
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSources {
    #[serde(default)]
    allow: Vec<String>,
    #[serde(default)]
    lock: bool,
    #[serde(default)]
    pinned: bool,
    /// `allow-local = false` forbids local-path and `file://` melds under lock
    /// regardless of `allow` patterns (POL-56). Defaults to `true` so that
    /// existing policies without this key continue to work unchanged.
    #[serde(default = "default_true", rename = "allow-local")]
    allow_local: bool,
    /// `allow-insecure-transport = false` forbids `http://` and `git://` for
    /// every source (POL-70). Defaults to `true` (POL-71).
    #[serde(default = "default_true", rename = "allow-insecure-transport")]
    allow_insecure_transport: bool,
    #[serde(default, rename = "allow-version-ranges")]
    allow_version_ranges: bool,
    #[serde(default, rename = "auto-update")]
    auto_update: Option<String>,
    // spec: POL-81
    #[serde(default, rename = "auto-meld", alias = "auto_meld")]
    auto_meld: Vec<RawAutoMeld>,
}

impl Default for RawSources {
    fn default() -> Self {
        Self {
            allow: Vec::new(),
            lock: false,
            pinned: false,
            allow_local: true,
            allow_insecure_transport: true,
            allow_version_ranges: false,
            auto_update: None,
            auto_meld: Vec::new(),
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawLobes {
    #[serde(default)]
    lock: bool,
    #[serde(default)]
    targets: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAutoMeld {
    repo: String,
    #[serde(default)]
    tag: Option<String>,
    // `ref` is a Rust keyword; rename the wire key onto a legal field name.
    #[serde(default, rename = "ref")]
    ref_: Option<String>,
    // spec: POL-81
    #[serde(default, rename = "follow-branch", alias = "follow_branch")]
    follow_branch: Option<String>,
    /// A release version range (VER-101).
    #[serde(default)]
    version: Option<String>,
    /// Install all items from the source after successful provisioning (POL-58).
    #[serde(default)]
    install: bool,
    /// Run build hooks during the headless install pass (POL-59).
    #[serde(default, rename = "run-build-hooks")]
    run_build_hooks: bool,
}

impl RawAutoMeld {
    /// Normalize the at-most-one-pin TOML shape into the shared [`Pin`] enum.
    /// More than one of `tag`/`ref`/`follow-branch` is invalid (POL-5). Each
    /// value is validated by [`crate::git::validate_ref_value`] (DSC-66 /
    /// POL-33) before constructing the [`Pin`], so hostile values such as
    /// `--upload-pack=...` are rejected as an invalid policy.
    fn into_auto_meld(self, path: &Path) -> Result<AutoMeld> {
        let pins = self.tag.is_some() as u8
            + self.ref_.is_some() as u8
            + self.follow_branch.is_some() as u8
            + self.version.is_some() as u8;
        if pins > 1 {
            return Err(MindError::InvalidPolicy {
                path: path.display().to_string(),
                reason: format!(
                    "auto-meld entry '{}' declares more than one of tag/ref/follow-branch/version; supply at most one",
                    self.repo
                ),
            });
        }

        /// Validate a pin value, mapping `MindError::InvalidRef` to
        /// `MindError::InvalidPolicy` so the error is attributed to the policy
        /// file rather than to a generic ref parsing context.
        fn validate_pin(value: &str, repo: &str, path: &Path) -> Result<()> {
            // spec: POL-33
            crate::git::validate_ref_value(value).map_err(|e| MindError::InvalidPolicy {
                path: path.display().to_string(),
                reason: format!(
                    "auto-meld entry '{}' has an invalid pin value {:?}: {}",
                    repo, value, e
                ),
            })
        }

        let pin = if let Some(tag) = self.tag {
            validate_pin(&tag, &self.repo, path)?;
            Pin::Tag(tag)
        } else if let Some(r) = self.ref_ {
            validate_pin(&r, &self.repo, path)?;
            Pin::Ref(r)
        } else if let Some(branch) = self.follow_branch {
            validate_pin(&branch, &self.repo, path)?;
            Pin::FollowBranch(branch)
        } else if let Some(v) = self.version {
            // spec: VER-101
            let range =
                crate::version::Range::parse(&v).ok_or_else(|| MindError::InvalidPolicy {
                    path: path.display().to_string(),
                    reason: format!(
                        "auto-meld entry '{}' has an invalid version range {:?}",
                        self.repo, v
                    ),
                })?;
            Pin::Version(crate::source::VersionPin::unresolved(&range))
        } else {
            Pin::DefaultBranch
        };
        Ok(AutoMeld {
            repo: self.repo,
            pin,
            install: self.install,
            run_build_hooks: self.run_build_hooks,
        })
    }
}

/// Load the policy at `path`, located by [`crate::settings::Settings::policy`].
///
/// A file loaded from the real system path emits warnings to stderr when it or
/// its parent directory is not securely owned/permissioned (POL-64); the check
/// is skipped for a `$MIND_POLICY_FILE` path (POL-65).
pub(crate) fn load_at(path: &Path, is_system: bool) -> Result<Policy> {
    let (policy, warnings) = load_and_check(path, is_system)?;
    for w in warnings_to_print(warnings, crate::render::scan_quiet()) {
        crate::progress::suspend(|| eprintln!("{w}"));
    }
    Ok(policy)
}

/// The warnings to print now. While the TUI owns the terminal (`quiet`,
/// DSC-102) none print and none are recorded, so a warning would otherwise be
/// written onto its screen; the TUI reads the policy once before taking the
/// terminal, so a warning prints there first.
// spec: POL-64
fn warnings_to_print(warnings: Vec<String>, quiet: bool) -> Vec<String> {
    if quiet {
        return Vec::new();
    }
    unseen_warnings(warnings)
}

/// The warnings in `warnings` not yet printed by this process, recording them
/// as printed. The policy is re-read on every `Settings::policy` call (each
/// `agent_homes`, each enforcement check, every TUI poll), so without this one
/// insecure file printed the same POL-64 warning many times per command.
// spec: POL-64
fn unseen_warnings(warnings: Vec<String>) -> Vec<String> {
    static SEEN: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    warnings
        .into_iter()
        .filter(|w| {
            if seen.contains(w) {
                false
            } else {
                seen.push(w.clone());
                true
            }
        })
        .collect()
}

impl Policy {
    /// Does `identity` match an `allow` pattern? `*` matches within a single
    /// path segment (POL-10).
    ///
    /// This is a verbatim matcher: it does not interpret, normalize, or
    /// truncate what it is given. Callers must pass the *base* identity
    /// `host/owner/repo` (`Source::base_identity`), never an extended instance
    /// identity carrying an item-link `#path` or consumer `@alias` suffix
    /// (POL-67).
    ///
    /// Deriving the base here by scanning for the first `#`/`@` would be a
    /// policy bypass (POL-68): those markers are suffixes only by convention,
    /// and nothing stops a `host`, `owner`, or `repo` from containing them, so
    /// a directory named `blessed@evil` would truncate to an allowed
    /// `blessed`. The base identity is instead always taken structurally from
    /// the `Source`'s own fields, which cannot carry a marker in a position
    /// that matters (CLI-204 rejects `@`/`#` in `host`, and `owner` and `repo`
    /// are single segments either way).
    pub fn allow_matches(&self, identity: &str) -> bool {
        self.allow.iter().any(|p| glob_match(p, identity))
    }

    /// Whether a verb may operate on the source with this base identity: always
    /// with `lock` off, else only when the allowlist matches it (POL-12).
    pub fn admits(&self, identity: &str) -> bool {
        !self.lock || self.allow_matches(identity)
    }

    /// What `[hooks]` says about the hooks supplied by the source with this
    /// base identity (POL-67). `None` is a source that is no longer registered,
    /// which no pattern matches.
    // spec: POL-77 POL-78
    pub fn hook_ruling(&self, identity: Option<&str>) -> Ruling {
        if identity.is_some_and(|id| self.hooks_accept.iter().any(|p| glob_match(p, id))) {
            Ruling::Accept
        } else if self.hooks_lock {
            Ruling::Forbid
        } else {
            Ruling::Unruled
        }
    }

    /// Enforce the internal invariants. Every `auto-meld` entry has a tag/ref when
    /// `pinned` (POL-21); every `auto-meld` entry satisfies `allow` when `lock`
    /// (POL-31); one that runs build hooks may run them (POL-78). Returns
    /// `Err(MindError::InvalidPolicy)` naming the problem.
    ///
    /// The production path is [`validate_at`](Policy::validate_at), called by
    /// `load_file` -> `parse_str` with the real file path so errors cite the
    /// actual file. This convenience wrapper attributes errors to the system
    /// policy path (`system_path()`) and is intended for tests only.
    #[cfg(test)]
    pub fn validate(&self) -> Result<()> {
        self.validate_at(&system_path())
    }

    /// Validate, attributing any error to `path` (so file-based callers report the
    /// real file rather than the system constant).
    fn validate_at(&self, path: &Path) -> Result<()> {
        if self.pinned {
            for am in &self.auto_meld {
                // spec: VER-101 -- a version entry is accepted on VER-100's terms.
                if self.forbids_unpinned(&am.pin) {
                    return Err(MindError::InvalidPolicy {
                        path: path.display().to_string(),
                        reason: format!(
                            "auto-meld entry '{}' must declare a tag, ref, or exact version because [sources].pinned is true",
                            am.repo
                        ),
                    });
                }
            }
        }
        // Match the parsed `host/owner/repo` identity, the same form runtime
        // enforcement uses (POL-11), so a shorthand spec (e.g. `acme/baseline`)
        // validates against a host-qualified pattern (e.g. `github.com/acme/*`).
        // A repo that does not parse is itself invalid.
        // spec: POL-67 -- the base identity, taken structurally from the parsed
        // source rather than by scanning `name` for a suffix.
        let identity_of = |am: &AutoMeld| {
            crate::source::parse_spec(&am.repo)
                .map(|s| s.base_identity())
                .map_err(|_| MindError::InvalidPolicy {
                    path: path.display().to_string(),
                    reason: format!("auto-meld entry '{}' is not a valid repo spec", am.repo),
                })
        };
        // spec: POL-78
        for am in self.auto_meld.iter().filter(|am| am.run_build_hooks) {
            let identity = identity_of(am)?;
            if self.hook_ruling(Some(&identity)) == Ruling::Forbid {
                return Err(MindError::InvalidPolicy {
                    path: path.display().to_string(),
                    reason: format!(
                        "auto-meld entry '{}' (identity '{identity}') sets run-build-hooks but is outside [hooks].accept and [hooks].lock is true",
                        am.repo
                    ),
                });
            }
        }
        if self.lock {
            for am in &self.auto_meld {
                let identity = identity_of(am)?;
                if !self.allow_matches(&identity) {
                    return Err(MindError::InvalidPolicy {
                        path: path.display().to_string(),
                        reason: format!(
                            "auto-meld entry '{}' (identity '{identity}') is outside [sources].allow but [sources].lock is true",
                            am.repo
                        ),
                    });
                }
            }
        }
        // POL-40: every [lobes].targets entry must be a non-empty, non-whitespace
        // path. An empty string silently resolves to the current working directory
        // in Paths::agent_homes, which would link managed homes into wherever `mind`
        // runs. Fail closed at load time so the problem is never silently acted on.
        for target in &self.lobes_targets {
            if target.trim().is_empty() {
                return Err(MindError::InvalidPolicy {
                    path: path.display().to_string(),
                    reason: "[lobes].targets contains an empty or whitespace-only entry; \
                             each target must be a non-empty path"
                        .to_string(),
                });
            }
        }
        Ok(())
    }

    /// `[sources].lock` (POL-11/13).
    pub fn lock(&self) -> bool {
        self.lock
    }

    /// `[sources].allow-local` (POL-56/57). Defaults to `true`.
    pub fn allow_local(&self) -> bool {
        self.allow_local
    }

    /// `[sources].allow-insecure-transport` (POL-70/71). Defaults to `true`.
    pub fn allow_insecure_transport(&self) -> bool {
        self.allow_insecure_transport
    }

    /// `[sources].pinned` (POL-20).
    pub fn pinned(&self) -> bool {
        self.pinned
    }

    /// `[sources].allow-version-ranges` (VER-100). Production reads it through
    /// [`Policy::forbids_unpinned`].
    #[cfg(test)]
    pub fn allow_version_ranges(&self) -> bool {
        self.allow_version_ranges
    }

    /// `[sources].auto-update`: the highest level any source auto-updates at
    /// (AUP-30), `None` when the policy sets no cap.
    pub fn auto_update_cap(&self) -> Option<crate::auto_update::Level> {
        self.auto_update
    }

    /// Does `[sources].pinned` refuse `pin` (POL-20)? A tag, a ref, and an
    /// exact version are pinned; a version range is pinned only under
    /// `allow-version-ranges` (VER-100); a branch never is.
    pub fn forbids_unpinned(&self, pin: &Pin) -> bool {
        self.pinned
            && pin.is_floating()
            && !(self.allow_version_ranges && matches!(pin, Pin::Version(_)))
    }

    /// The `[[sources.auto-meld]]` base set (POL-30).
    pub fn auto_meld(&self) -> &[AutoMeld] {
        &self.auto_meld
    }

    /// `[lobes].lock` (POL-40).
    pub fn lobes_lock(&self) -> bool {
        self.lobes_lock
    }

    /// `[lobes].targets` (POL-40/41).
    pub fn lobes_targets(&self) -> &[String] {
        &self.lobes_targets
    }

    /// The raw `allow` patterns, for review reporting.
    pub fn allow(&self) -> &[String] {
        &self.allow
    }

    /// `[hooks].allow-accept-hooks` (POL-79). Defaults to `true`.
    pub fn allow_accept_hooks(&self) -> bool {
        self.allow_accept_hooks
    }

    /// The raw `[hooks].accept` patterns, for review reporting.
    pub fn hooks_accept(&self) -> &[String] {
        &self.hooks_accept
    }

    /// `[binary].self-update` control for `mind evolve` (POL-51..54).
    pub fn self_update_control(&self) -> &SelfUpdateControl {
        &self.self_update
    }
}

// --- Permission check (POL-64/POL-65) ---------------------------------------
//
// Returns the reasons why a path's ownership/mode is insecure.
// Pure: accepts (mode, uid) so unit tests pass known values without touching
// the filesystem. The `is_parent` flag tweaks the message wording and the
// suggested chmod value.
fn policy_path_security_warnings(
    path_display: &str,
    mode: u32,
    uid: u32,
    is_parent: bool,
) -> Vec<String> {
    let mut out = Vec::new();
    let (kind, fix) = if is_parent {
        (
            "parent directory of managed policy",
            "chown root and chmod 755",
        )
    } else {
        ("managed policy", "chown root and chmod 644")
    };
    if mode & 0o022 != 0 {
        out.push(format!(
            "warning: {kind} {path_display} is group/world-writable; \
             a local user could alter enforced policy. {fix}."
        ));
    }
    if uid != 0 {
        out.push(format!(
            "warning: {kind} {path_display} is not root-owned (uid {uid}); \
             a local user could alter enforced policy. {fix}."
        ));
    }
    out
}

/// Check ownership and mode of `path` and its parent directory (POL-64).
/// Returns warning strings; empty when all checks pass.
/// Only called for the real system policy path (POL-65 skip for env path).
fn check_policy_file_permissions(path: &Path) -> Vec<String> {
    use std::os::unix::fs::MetadataExt;
    let mut out = Vec::new();
    if let Ok(meta) = std::fs::metadata(path) {
        out.extend(policy_path_security_warnings(
            &path.display().to_string(),
            meta.mode(),
            meta.uid(),
            false,
        ));
    }
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty())
        && let Ok(meta) = std::fs::metadata(parent)
    {
        out.extend(policy_path_security_warnings(
            &parent.display().to_string(),
            meta.mode(),
            meta.uid(),
            true,
        ));
    }
    out
}

/// Internal load used by [`load_at`], with the `is_system_path` flag that
/// gates the permission check (POL-64/POL-65). Factored out so tests can verify
/// the check is skipped for the `$MIND_POLICY_FILE` path without needing to
/// create a real `/etc/mind/policy.toml`.
fn load_and_check(path: &Path, is_system_path: bool) -> Result<(Policy, Vec<String>)> {
    let policy = load_file(path)?;
    let warnings = if is_system_path {
        check_policy_file_permissions(path)
    } else {
        Vec::new()
    };
    Ok((policy, warnings))
}

/// Resolve the policy file path from the system path and env var, applying the
/// POL-1/POL-2 precedence: the system file is authoritative when present and the
/// env var is honored only when no system file exists. Pure so the precedence is
/// unit-testable without touching the real system path.
fn locate_with(system: Option<&Path>, env: Option<&Path>) -> Option<PathBuf> {
    if let Some(s) = system {
        return Some(s.to_path_buf());
    }
    env.map(|e| e.to_path_buf())
}

/// Resolve the effective policy path, honoring only files that exist on disk: the
/// system path when present (POL-1), else `$MIND_POLICY_FILE` when present (POL-2).
/// A set-but-missing env path is treated as no policy (POL-4 inert), not a hard
/// error, mirroring the system-path existence check. Pure over its arguments.
pub(crate) fn locate_existing(system: &Path, env: Option<&Path>) -> Option<PathBuf> {
    let system = (!is_absent(system)).then(|| system.to_path_buf());
    let env = env.filter(|p| !is_absent(p));
    locate_with(system.as_deref(), env)
}

/// Whether there is no file at `path`. One that cannot be looked at (its
/// directory is not searchable) or a link that leads nowhere is there: loading
/// it then fails, where `Path::exists` would read as "no policy".
// spec: POL-75
fn is_absent(path: &Path) -> bool {
    use std::io::ErrorKind::{NotADirectory, NotFound};
    std::fs::symlink_metadata(path).is_err_and(|e| matches!(e.kind(), NotFound | NotADirectory))
}

/// Whether the managed policy, if there is one, lets a verb operate on
/// `source`, its hooks included (POL-12).
pub fn admits(policy: Option<&Policy>, source: &crate::source::Source) -> bool {
    policy.is_none_or(|p| p.admits(&source.base_identity()))
}

/// Parse + validate a policy file at an explicit path WITHOUT consulting the
/// system path or env (for `mind review --policy <path>`). Returns the parsed
/// [`Policy`] on success; parse/unknown-key errors and validation failures
/// surface as [`MindError`] so review can render them.
pub fn load_file(path: &Path) -> Result<Policy> {
    let text = std::fs::read_to_string(path).map_err(|e| MindError::io(path, e))?;
    parse_str(&text, path)
}

/// Parse policy TOML text and validate it, attributing errors to `path`. Factored
/// out so tests can feed strings without temp files.
fn parse_str(text: &str, path: &Path) -> Result<Policy> {
    // spec: POL-61 -- phase-1 probe: permissive parse to extract min-mind-version
    // before the strict deny_unknown_fields parse. This ensures that a policy
    // written for a newer schema gives a clear "run `mind evolve`" error (POL-62)
    // on an old binary instead of an opaque "unknown field" error.
    //
    // unwrap_or_default: if the TOML is syntactically malformed the probe yields
    // no version, and the strict parse below reports the real parse error.
    let probe: RawPolicyProbe = toml::from_str(text).unwrap_or_default();
    if let Some(v) = &probe.min_mind_version {
        // spec: POL-63 -- invalid version string fails closed at policy parse.
        if !crate::discovery::mindfile::is_plausible_version(v) {
            return Err(MindError::InvalidPolicy {
                path: path.display().to_string(),
                reason: format!(
                    "min-mind-version {v:?} is not a valid version string \
                     (expected dotted numeric, e.g. \"0.15.0\")"
                ),
            });
        }
        // spec: POL-62 -- version gate: give a clear error instead of an opaque
        // "unknown field" when the policy was written for a newer binary.
        let running = env!("CARGO_PKG_VERSION");
        if !crate::discovery::mindfile::version_at_least(running, v) {
            return Err(MindError::InvalidPolicy {
                path: path.display().to_string(),
                reason: format!(
                    "managed policy requires mind >= {v}, running {running}; run `mind evolve`"
                ),
            });
        }
    }

    let raw: RawPolicy = toml::from_str(text).map_err(|e| MindError::InvalidPolicy {
        path: path.display().to_string(),
        reason: e.to_string(),
    })?;
    let auto_meld = raw
        .sources
        .auto_meld
        .into_iter()
        .map(|am| am.into_auto_meld(path))
        .collect::<Result<Vec<_>>>()?;

    // Resolve [binary].self-update into the typed control enum.
    // A pinned version is stripped of a leading 'v' and validated (POL-53/POL-5).
    let self_update = match raw.binary.self_update {
        None | Some(RawSelfUpdate::Bool(true)) => SelfUpdateControl::Allowed,
        Some(RawSelfUpdate::Bool(false)) => SelfUpdateControl::Disabled,
        Some(RawSelfUpdate::Pin(v)) => {
            let v = v.strip_prefix('v').unwrap_or(&v).to_string();
            if !crate::discovery::mindfile::is_plausible_version(&v) {
                return Err(MindError::InvalidPolicy {
                    path: path.display().to_string(),
                    reason: format!(
                        "[binary].self-update pin {:?} is not a valid version string \
                         (expected dotted numeric, e.g. \"0.14.0\")",
                        v
                    ),
                });
            }
            SelfUpdateControl::Pinned(v)
        }
    };

    // spec: AUP-30
    let auto_update = match raw.sources.auto_update.as_deref() {
        None => None,
        Some(v) => Some(crate::auto_update::Level::parse(v).ok_or_else(|| {
            MindError::InvalidPolicy {
                path: path.display().to_string(),
                reason: format!(
                    "[sources].auto-update {v:?} must be \"off\", \"compatible\", or \"breaking\""
                ),
            }
        })?),
    };

    let policy = Policy {
        allow: raw.sources.allow,
        lock: raw.sources.lock,
        pinned: raw.sources.pinned,
        allow_local: raw.sources.allow_local,
        allow_insecure_transport: raw.sources.allow_insecure_transport,
        allow_version_ranges: raw.sources.allow_version_ranges,
        auto_update,
        auto_meld,
        lobes_lock: raw.lobes.lock,
        lobes_targets: raw.lobes.targets,
        self_update,
        hooks_accept: raw.hooks.accept,
        hooks_lock: raw.hooks.lock,
        allow_accept_hooks: raw.hooks.allow_accept_hooks,
    };
    policy.validate_at(path)?;
    Ok(policy)
}

/// Parse a policy file's text, for a test outside this module.
#[cfg(test)]
pub(crate) fn parse_for_test(text: &str) -> Policy {
    parse_str(text, Path::new("test-policy.toml")).unwrap()
}

/// Match `identity` against an `allow` or `[hooks].accept` pattern where `*`
/// matches within a single `/`-separated segment and does not cross a `/`
/// (POL-10). Segments must align one-to-one; each pattern segment is matched
/// against the corresponding identity segment with `*` as a per-segment
/// wildcard. The host has no letter case (STO-104).
fn glob_match(pattern: &str, identity: &str) -> bool {
    let pattern = with_lowercase_host(pattern);
    let identity = with_lowercase_host(identity);
    let pat: Vec<&str> = pattern.split('/').collect();
    let id: Vec<&str> = identity.split('/').collect();
    if pat.len() != id.len() {
        return false;
    }
    pat.iter().zip(id.iter()).all(|(p, s)| segment_match(p, s))
}

/// `identity`, or a pattern for one, with its first segment in lowercase.
fn with_lowercase_host(identity: &str) -> String {
    match identity.split_once('/') {
        Some((host, rest)) => format!("{}/{rest}", host.to_ascii_lowercase()),
        None => identity.to_ascii_lowercase(),
    }
}

/// Match one segment with `*` as a wildcard for any run of characters within the
/// segment (it cannot match a `/`, since segments are already split on `/`).
fn segment_match(pattern: &str, segment: &str) -> bool {
    // Standard two-pointer glob with backtracking, supporting only `*`.
    let pat: Vec<char> = pattern.chars().collect();
    let seg: Vec<char> = segment.chars().collect();
    let (mut pi, mut si) = (0usize, 0usize);
    let (mut star, mut mark) = (None::<usize>, 0usize);
    while si < seg.len() {
        if pi < pat.len() && pat[pi] == '*' {
            star = Some(pi);
            mark = si;
            pi += 1;
        } else if pi < pat.len() && pat[pi] == seg[si] {
            pi += 1;
            si += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            si = mark;
        } else {
            return false;
        }
    }
    while pi < pat.len() && pat[pi] == '*' {
        pi += 1;
    }
    pi == pat.len()
}

#[cfg(test)]
mod tests;
