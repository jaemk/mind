//! Repo-level `[source]` metadata.

use super::*;

/// Repo-level metadata.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceMeta {
    pub description: Option<String>,
    /// An install hook (HOOK-1): a shell command the maintainer declares to build
    /// or install the tooling this source's items rely on. Run on `meld` after
    /// checkout, gated by a safety prompt (see spec/install-hooks.md). `None` when
    /// the source declares no hook.
    pub install: Option<String>,
    /// Namespace prefix applied to every item from this source (see
    /// [`crate::namespace`]). A consumer `meld --namespace` overrides it.
    /// `namespace` is the canonical key; the legacy `prefix` spelling still
    /// parses as a deprecated alias (DSC-82).
    #[serde(rename = "namespace", alias = "prefix")]
    pub prefix: Option<String>,
    /// The minimum `mind` version this repo expects. Enforced at scan/meld time:
    /// a source requiring a newer `mind` than the one running is rejected (see
    /// [`version_at_least`] and `catalog::scan`).
    #[serde(rename = "min-mind-version")]
    pub min_mind_version: Option<String>,
    /// Pin directive: track a named branch (DSC-41).
    #[serde(rename = "follow-branch")]
    pub follow_branch: Option<String>,
    /// Pin directive: fix to a tag (DSC-41).
    #[serde(rename = "pin-tag")]
    pub pin_tag: Option<String>,
    /// Pin directive: fix to a specific commit (DSC-41).
    #[serde(rename = "pin-ref")]
    pub pin_ref: Option<String>,
    /// Pin directive: follow release tags within a version range (VER-51).
    #[serde(rename = "pin-version")]
    pub pin_version: Option<String>,
    /// Convention scan roots (DSC-50). When set, convention discovery scans
    /// under each listed repo-root-relative directory instead of the repo root.
    #[serde(default)]
    pub roots: Option<Vec<String>>,
    /// Ignore patterns applied to every item of this source (IGN-1), matched
    /// against paths relative to each ITEM's own path, not the repo root. An
    /// item's own `[[items]].ignore` replaces this list for that item.
    #[serde(default)]
    pub ignore: Option<Vec<String>>,
    /// Flat skill layout (DSC-74). When true, convention discovery finds skills
    /// as bare-name directories with a direct `SKILL.md` under each scan root,
    /// with no `skills/` container. Default false (the DSC-10 container behavior).
    #[serde(rename = "flat-skills", default)]
    pub flat_skills: bool,
    /// Release tag template (VER-1): `true` for the default template, or a
    /// string with exactly one `{version}`. Metadata only: it does not make
    /// the file authoritative.
    #[serde(rename = "release-tags")]
    pub release_tags: Option<ReleaseTags>,
    /// Versions that version-pin resolution never selects (VER-46).
    pub yanked: Option<Vec<String>>,
    /// The highest auto-update level the maintainer wants (AUP-5): `true`,
    /// `"compatible"`, or `"breaking"`.
    #[serde(rename = "auto-update")]
    pub auto_update: Option<RawAutoUpdate>,
    /// How much git history the source's clone keeps (DSC-120): absent or
    /// `"shallow"` keeps the depth-1 clone (DSC-118); `"full"` deepens it.
    pub history: Option<History>,
    /// Remove the installed items a new commit no longer offers during an
    /// upgrade pass (LIFE-57). Read from the commit the source is on.
    #[serde(default)]
    pub prune: bool,
    /// The mind home this source is melded into (HOME-5), e.g. `"~/.mind"`.
    /// It must be one of the consumer's allowed homes, else the meld is
    /// refused; `meld --home` outranks it.
    // spec: HOME-5
    #[serde(rename = "mind-home")]
    pub mind_home: Option<String>,
    /// The lobe this source's items link into in place of the default lobe
    /// (LOBE-1), e.g. `"claude"` for `<home>/claude`. Relative to the
    /// source's mind home; it must lie under an allowed home (LOBE-2). Read
    /// from the commit the source is on.
    // spec: LOBE-1
    pub lobe: Option<String>,
}

/// `[source].history` (DSC-120). Any other value is a `MindToml` error.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum History {
    Shallow,
    Full,
}

/// The raw `[source].auto-update` value, before
/// [`SourceMeta::auto_update_level`] validates it.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum RawAutoUpdate {
    Flag(bool),
    Level(String),
}

/// The raw `[source].release-tags` value, before [`SourceMeta::release_template`]
/// validates it.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum ReleaseTags {
    Flag(bool),
    Template(String),
}

/// `[source].pin-version` as the range it means (VER-53): a source recommends
/// a range, so an exact version reads as its caret (`=1.2.3` is `^1.2.3`).
/// Holding one release is the consumer's call (`--pin version==X.Y.Z`).
// spec: VER-53
pub(super) fn source_range(range: crate::version::Range) -> crate::version::Range {
    match range {
        crate::version::Range::Exact(v) => crate::version::Range::Caret {
            major: v.major,
            minor: Some(v.minor),
            patch: Some(v.patch),
            pre: v.pre,
        },
        caret => caret,
    }
}

impl SourceMeta {
    /// The declared release tag template, or `None` when `release-tags` is
    /// absent. A malformed template, or `release-tags = false`, is a
    /// `MindToml` error (VER-2).
    // spec: VER-1 VER-2
    pub fn release_template(&self, toml_path: &Path) -> Result<Option<Template>> {
        let bad = |msg: String| MindError::MindToml {
            path: sanitized_path(toml_path),
            msg,
        };
        match &self.release_tags {
            None => Ok(None),
            Some(ReleaseTags::Flag(true)) => Ok(Some(Template::Default)),
            Some(ReleaseTags::Flag(false)) => Err(bad(
                "release-tags must be true or a template string such as \"v{version}\"".into(),
            )),
            Some(ReleaseTags::Template(s)) => Template::parse(s).map(Some).map_err(bad),
        }
    }

    /// The `[source].yanked` versions. An entry that is not a semver version
    /// is a `MindToml` error (VER-46).
    // spec: VER-46
    pub fn yanked_versions(&self, toml_path: &Path) -> Result<Vec<Version>> {
        self.yanked
            .iter()
            .flatten()
            .map(|s| {
                Version::parse(s).ok_or_else(|| MindError::MindToml {
                    path: sanitized_path(toml_path),
                    msg: format!("yanked entry {s:?} is not a semver version (MAJOR.MINOR.PATCH)"),
                })
            })
            .collect()
    }

    /// The declared auto-update level (AUP-5): `true` is `compatible`; `false`,
    /// `"off"`, or any other value is a `MindToml` error.
    // spec: AUP-5
    pub fn auto_update_level(&self, toml_path: &Path) -> Result<Option<crate::auto_update::Level>> {
        use crate::auto_update::Level;
        let bad = |shown: String| MindError::MindToml {
            path: sanitized_path(toml_path),
            msg: format!("auto-update {shown} must be true, \"compatible\", or \"breaking\""),
        };
        match &self.auto_update {
            None => Ok(None),
            Some(RawAutoUpdate::Flag(true)) => Ok(Some(Level::Compatible)),
            Some(RawAutoUpdate::Flag(false)) => Err(bad("false".into())),
            Some(RawAutoUpdate::Level(s)) => match Level::parse(s) {
                Some(Level::Off) | None => {
                    Err(bad(format!("{:?}", crate::sanitize::strip_ansi(s))))
                }
                Some(level) => Ok(Some(level)),
            },
        }
    }

    /// The range the author recommends (VER-140): `pin-version`, when it
    /// parses, with an exact version read as its caret (VER-53). Read
    /// leniently, so a typo there never fails a `sync`.
    pub fn recommended_range(&self) -> Option<crate::version::Range> {
        self.pin_version
            .as_deref()
            .and_then(crate::version::Range::parse)
            .map(source_range)
    }

    /// Whether `pin-version` is an exact version, which reads as its caret
    /// (VER-53); `review` says so.
    pub fn pin_version_is_exact(&self) -> bool {
        self.pin_version
            .as_deref()
            .and_then(crate::version::Range::parse)
            .is_some_and(|r| matches!(r, crate::version::Range::Exact(_)))
    }

    /// Return the single pin declared by this `[source]` section, or `None`
    /// if none is declared. More than one declared pin, or a `pin-version`
    /// range that does not parse, is a `MindToml` error (DSC-41, VER-51).
    // spec: VER-51
    pub fn pin_directive(&self, toml_path: &Path) -> Result<Option<Pin>> {
        // Collect which directives are set so we can detect conflicts and give
        // a useful error message naming both conflicting keys.
        let mut set: Vec<(&str, Pin)> = Vec::new();
        if let Some(b) = &self.follow_branch {
            validate_ref_value(b)?;
            set.push(("follow-branch", Pin::FollowBranch(b.clone())));
        }
        if let Some(t) = &self.pin_tag {
            validate_ref_value(t)?;
            set.push(("pin-tag", Pin::Tag(t.clone())));
        }
        if let Some(r) = &self.pin_ref {
            validate_ref_value(r)?;
            set.push(("pin-ref", Pin::Ref(r.clone())));
        }
        if let Some(v) = &self.pin_version {
            let range = crate::version::Range::parse(v).ok_or_else(|| MindError::MindToml {
                path: sanitized_path(toml_path),
                msg: format!("pin-version {v:?} is not a version range (such as \"^1.2\")"),
            })?;
            let range = source_range(range);
            set.push((
                "pin-version",
                Pin::Version(crate::source::VersionPin::unresolved(&range)),
            ));
        }
        match set.len() {
            0 => Ok(None),
            1 => Ok(Some(set.remove(0).1)),
            _ => {
                let names: Vec<&str> = set.iter().map(|(k, _)| *k).collect();
                Err(MindError::MindToml {
                    path: sanitized_path(toml_path),
                    msg: format!(
                        "conflicting pin directives: {}; declare at most one of follow-branch, pin-tag, pin-ref, pin-version",
                        names.join(", ")
                    ),
                })
            }
        }
    }
}
