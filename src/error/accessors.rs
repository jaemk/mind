//! Constructors and classification of `MindError`.

use super::*;

impl MindError {
    /// Build an [`MindError::Io`] tagged with the path it happened at.
    pub fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        MindError::Io {
            path: path.into(),
            source,
        }
    }

    /// Build an [`MindError::Json`] tagged with what was being processed.
    pub fn json(what: impl Into<String>, source: serde_json::Error) -> Self {
        MindError::Json {
            what: what.into(),
            source,
        }
    }

    /// Build an [`MindError::ItemDropped`] for an installed item with no entry
    /// in its source's catalog.
    pub fn item_dropped(item: &crate::manifest::InstalledItem) -> Self {
        // spec: DSC-95
        MindError::ItemDropped {
            key: item.display_key(),
            source_name: crate::sanitize::strip_ansi(&item.source),
        }
    }

    /// `meld` of a new source with nobody to ask.
    // spec: CLI-306
    pub fn meld_unconfirmed(source: &str) -> Self {
        // spec: DSC-95
        MindError::MeldUnconfirmed {
            source_name: crate::sanitize::strip_ansi(source),
            pending: None,
        }
    }

    /// A melded source with `pending` items to install and nobody to ask.
    // spec: CLI-306
    pub fn install_unconfirmed(source: &str, pending: usize) -> Self {
        // spec: DSC-95
        MindError::MeldUnconfirmed {
            source_name: crate::sanitize::strip_ansi(source),
            pending: Some(pending),
        }
    }

    /// `upgrade <target>` that matches nothing, with the `--source` filter it
    /// was combined with.
    // spec: CLI-305
    pub fn upgrade_target_not_found(target: &str, source: Option<&str>) -> Self {
        // spec: DSC-95
        MindError::UpgradeTargetNotFound {
            target: crate::sanitize::strip_ansi(target),
            source_filter: source.map(crate::sanitize::strip_ansi),
        }
    }

    /// For a command with no `--force`: an occupied link's error does not
    /// suggest it.
    // spec: LIFE-41
    pub fn without_force(self) -> Self {
        match self {
            MindError::LinkOccupied { path, .. } => MindError::LinkOccupied {
                path,
                forceable: false,
            },
            other => other,
        }
    }

    /// The process exit code for this error (CLI-175): 3 for a hook that
    /// failed, 130 for a hook interrupted by Ctrl-C (the shell convention for
    /// SIGINT), 4 for a `review` that found hard problems, and 1 for everything
    /// else.
    // spec: CLI-175 CLI-255 CLI-308
    pub fn exit_code(&self) -> u8 {
        match self {
            MindError::HookFailed { .. } => 3,
            MindError::HookInterrupted { .. } => 130,
            MindError::ReviewFailed { .. } => 4,
            _ => 1,
        }
    }

    /// Whether this is an I/O failure because the path cannot be written
    /// (permission denied, a read-only filesystem): a sandbox denying writes
    /// to a lobe (LOBE-6).
    pub fn is_unwritable(&self) -> bool {
        match self {
            MindError::Io { source, .. } => matches!(
                source.kind(),
                std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::ReadOnlyFilesystem
            ),
            _ => false,
        }
    }

    /// Whether this error is a hook stopping the run (HOOK-30, HOOK-21,
    /// HOOK-171): a failure, an abort, or a Ctrl-C. A loop that skips a
    /// failing entry and carries on must pass these through instead, so the
    /// run stops with the hook's error and exit code (CLI-255).
    // spec: HOOK-172
    pub fn is_hook_stop(&self) -> bool {
        matches!(
            self,
            MindError::HookFailed { .. }
                | MindError::HookAborted { .. }
                | MindError::HookInterrupted { .. }
        )
    }

    /// Whether this error is a meld with nobody to ask whether to install
    /// (CLI-306).
    pub fn is_meld_unconfirmed(&self) -> bool {
        matches!(self, MindError::MeldUnconfirmed { .. })
    }

    /// A stable kebab-case slug that identifies this error variant. Used as the
    /// `kind` field in the JSON error envelope emitted under `--json` (CLI-181).
    /// These slugs are API: they must not change once assigned.
    // spec: CLI-182
    pub fn kind(&self) -> &'static str {
        match self {
            MindError::HomeDirNotFound => "home-dir-not-found",
            MindError::Io { .. } => "io",
            MindError::Json { .. } => "json",
            MindError::Toml { .. } => "toml",
            MindError::ConfigToml { .. } => "config-toml",
            MindError::TomlWrite { .. } => "toml-write",
            MindError::UnknownLobe { .. } => "unknown-lobe",
            MindError::LobeAlreadyLinked { .. } => "lobe-already-linked",
            MindError::UnknownKind { .. } => "unknown-kind",
            MindError::UnknownPreset { .. } => "unknown-preset",
            MindError::HomeNotAllowed { .. } => "home-not-allowed",
            MindError::LobeNotAllowed { .. } => "lobe-not-allowed",
            MindError::SourceInOtherHome { .. } => "source-in-other-home",
            MindError::MoveNeedsBuild { .. } => "move-needs-build",
            MindError::LobeTargetRequired => "lobe-target-required",
            MindError::BrokenSymlinkPath { .. } => "broken-symlink-path",
            MindError::MindToml { .. } => "mind-toml",
            MindError::Manifest { .. } => "manifest",
            MindError::MetadataTooLarge { .. } => "metadata-too-large",
            MindError::BadMetadataSize { .. } => "bad-metadata-size",
            MindError::InvalidRepoSpec { .. } => "invalid-repo-spec",
            MindError::UnsafeRepoSpec { .. } => "unsafe-repo-spec",
            MindError::UnsupportedRepoScheme { .. } => "unsupported-repo-scheme",
            MindError::BadItemLink { .. } => "bad-item-link",
            MindError::InvalidItemRef { .. } => "invalid-item-ref",
            MindError::ReservedPrefix { .. } => "reserved-prefix",
            MindError::MeldedSourceReservedPrefix { .. } => "melded-source-reserved-prefix",
            MindError::UnsafePrefix { .. } => "unsafe-prefix",
            MindError::NamespaceLocked { .. } => "namespace-locked",
            MindError::SourceExists { .. } => "source-exists",
            MindError::SourceNotFound { .. } => "source-not-found",
            MindError::NotAnAdoptCandidate { .. } => "not-an-adopt-candidate",
            MindError::InvalidPattern { .. } => "invalid-pattern",
            MindError::AmbiguousSource { .. } => "ambiguous-source",
            MindError::ItemNotFound { .. } => "item-not-found",
            MindError::AmbiguousItem { .. } => "ambiguous-item",
            MindError::UpgradeRenameCollision { .. } => "upgrade-rename-collision",
            MindError::NotInstalled { .. } => "not-installed",
            MindError::UpgradeTargetNotFound { .. } => "upgrade-target-not-found",
            MindError::ItemDropped { .. } => "item-dropped",
            MindError::RebuildNeedsUpgrade { .. } => "rebuild-needs-upgrade",
            MindError::SyncFailed { .. } => "sync-failed",
            MindError::IncompatibleVersion { .. } => "incompatible-version",
            MindError::MindTomlTooNew { .. } => "mind-toml-too-new",
            MindError::RemovedKey { .. } => "mind-toml-removed-key",
            MindError::LinkOccupied { .. } => "link-occupied",
            MindError::ItemSymlink { .. } => "item-symlink",
            MindError::BadReference { .. } => "bad-reference",
            MindError::Git { .. } => "git",
            MindError::CuratorAllNestedFailed { .. } => "curator-all-nested-failed",
            MindError::CuratedInstallFailed { .. } => "curated-install-failed",
            MindError::GitNotFound => "git-not-found",
            MindError::BadPinSpec { .. } => "bad-pin-spec",
            MindError::BadAutoUpdate { .. } => "bad-auto-update",
            MindError::AutoUpdateForbidden => "auto-update-forbidden",
            MindError::BadDuration { .. } => "bad-duration",
            MindError::SettingsJson { .. } => "settings-json",
            MindError::NoMatchingRelease { .. } => "no-matching-release",
            MindError::InvalidRoot { .. } => "invalid-root",
            MindError::PluginDirectoryMissing { .. } => "plugin-directory-missing",
            MindError::LinkNotASkill { .. } => "link-not-a-skill",
            MindError::BadKindFlag { .. } => "bad-kind-flag",
            MindError::LinkNotAFile { .. } => "link-not-a-file",
            MindError::LinkKindNotSupported { .. } => "link-kind-not-supported",
            MindError::LinkNotLinkableFile { .. } => "link-not-linkable-file",
            MindError::LinkKindUnresolved { .. } => "link-kind-unresolved",
            MindError::LinkKindMismatch { .. } => "link-kind-mismatch",
            MindError::LinkRefUnsatisfiable { .. } => "link-ref-unsatisfiable",
            MindError::BadIgnorePattern { .. } => "bad-ignore-pattern",
            MindError::IgnoresOwnAnchor { .. } => "ignores-own-anchor",
            MindError::ExpandsIgnoredFile { .. } => "expands-ignored-file",
            MindError::InvalidLearnPattern { .. } => "invalid-learn-pattern",
            MindError::LearnPatternNoMatch { .. } => "learn-pattern-no-match",
            MindError::InvalidProfileName { .. } => "invalid-profile-name",
            MindError::ProfileNotFound { .. } => "profile-not-found",
            MindError::ProfileFlagOnItemLink { .. } => "profile-flag-on-item-link",
            MindError::DuplicateItem { .. } => "duplicate-item",
            MindError::ReviewFailed { .. } => "review-failed",
            MindError::SourceNotAllowed { .. } | MindError::AutoMeldSpelling { .. } => {
                "source-not-allowed"
            }
            MindError::LocalMeldForbidden { .. } => "local-meld-forbidden",
            MindError::InsecureTransportForbidden { .. } => "insecure-transport-forbidden",
            MindError::UnpinnedSourceForbidden { .. } => "unpinned-source-forbidden",
            MindError::InvalidPolicy { .. } => "invalid-policy",
            MindError::HooksForbidden { .. } => "hooks-forbidden",
            MindError::AcceptHooksForbidden => "accept-hooks-forbidden",
            MindError::LobesLocked { .. } => "lobes-locked",
            MindError::HookFailed { .. } => "hook-failed",
            MindError::UnsupportedPlatform { .. } => "unsupported-platform",
            MindError::DownloadFailed { .. } => "download-failed",
            MindError::SelfUpdateRefused { .. } => "self-update-refused",
            MindError::ReleaseAssetEmpty => "release-asset-empty",
            MindError::TargetNotWritable { .. } => "target-not-writable",
            MindError::NotADirectory { .. } => "not-a-directory",
            MindError::NoCommits { .. } => "no-commits",
            MindError::BareRepository { .. } => "bare-repository",
            MindError::NoClone { .. } => "no-clone",
            MindError::NotARepoRoot { .. } => "not-a-repo-root",
            MindError::ConfirmationRequired { .. } | MindError::MeldUnconfirmed { .. } => {
                "confirmation-required"
            }
            MindError::NoAbsorbDestination => "no-absorb-destination",
            MindError::DestinationNotRepo { .. } => "destination-not-repo",
            MindError::NestedInHook => "nested-in-hook",
            MindError::LockBusy { .. } => "lock-busy",
            MindError::InvalidRef { .. } => "invalid-ref",
            MindError::AbsorbManaged { .. } => "absorb-managed",
            MindError::AbsorbNameTaken { .. } => "absorb-name-taken",
            MindError::AbsorbCollision { .. } => "absorb-collision",
            MindError::AgentCollision(_) => "agent-collision",
            MindError::LinkCollision(_) => "link-collision",
            MindError::SkillCollision { .. } => "skill-collision",
            MindError::UnsafeName { .. } => "unsafe-name",
            MindError::DigestMismatch { .. } => "digest-mismatch",
            MindError::SignatureVerificationFailed { .. } => "signature-verification-failed",
            MindError::SelfUpdatePolicy { .. } => "self-update-policy",
            MindError::HomebrewManaged { .. } => "homebrew-managed",
            MindError::SelfUpdateInvalidTarget { .. } => "self-update-invalid-target",
            MindError::StateTooNew { .. } => "state-too-new",
            MindError::ManifestJournal { .. } => "manifest-journal",
            MindError::RecoveryPending { .. } => "recovery-pending",
            MindError::TransactionJournal { .. } => "transaction-journal",
            MindError::BuildEventRequiresItemTarget => "build-event-requires-item-target",
            MindError::ItemsEventRequiresSourceTarget => "items-event-requires-source-target",
            MindError::HookAborted { .. } => "hook-aborted",
            MindError::HookInterrupted { .. } => "hook-interrupted",
            MindError::BadHistorySince { .. } => "bad-history-since",
            MindError::LobeBaseMissing { .. } => "lobe-base-missing",
            MindError::UnsafeClonePath { .. } => "unsafe-clone-path",
            MindError::AmbiguousHookTarget { .. } => "ambiguous-hook-target",
            MindError::LinkedSourceGone { .. } => "linked-source-gone",
            MindError::HooksNotRun { .. } => "hooks-not-run",
        }
    }
}
