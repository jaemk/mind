//! Glob discovery and nested sources.

use super::*;

/// Glob-based discovery: per-kind include/exclude, plus nested sources.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Discover {
    #[serde(default)]
    pub skills: KindGlobs,
    #[serde(default)]
    pub agents: KindGlobs,
    #[serde(default)]
    pub rules: KindGlobs,
    /// Command globs match the command FILE (`commands/<name>.md`), as the agent
    /// and rule globs do (commands.md CMD-4).
    #[serde(default)]
    pub commands: KindGlobs,
    /// Workflow globs match the workflow FILE (`workflows/<name>.js`), as the
    /// agent, rule, and command globs do (workflows.md WF-6).
    #[serde(default)]
    pub workflows: KindGlobs,
    /// Tool globs match the tool DIRECTORY (e.g. `packages/*/tool`), not an
    /// anchor file: the matched directory is the tool.
    #[serde(default)]
    pub tools: KindGlobs,
    /// Resource globs match the resource entry itself, a file or a directory
    /// (resources.md RES-4).
    #[serde(default)]
    pub resources: KindGlobs,
    /// Other sources this repo curates. Melding this repo recursively melds each
    /// (see commands::meld), so a `mind.toml` can act as a registry / super-source.
    #[serde(default)]
    pub sources: Vec<NestedSource>,
}

/// Include/exclude glob patterns for one kind, relative to the repo root. An
/// item matched by `include` is kept unless it is also matched by `exclude`.
#[derive(Debug, Default)]
pub struct KindGlobs {
    pub include: Vec<String>,
    pub exclude: Vec<String>,
}

// spec: DSC-33 -- by hand, so a plain glob list is refused with the form to
// write: the derive reads a list as the fields in order.
impl<'de> Deserialize<'de> for KindGlobs {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Table {
            #[serde(default)]
            include: Vec<String>,
            #[serde(default)]
            exclude: Vec<String>,
        }

        struct KindGlobsVisitor;

        impl<'de> serde::de::Visitor<'de> for KindGlobsVisitor {
            type Value = KindGlobs;

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a table such as { include = [\"skills/*/SKILL.md\"] }")
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                map: A,
            ) -> std::result::Result<KindGlobs, A::Error> {
                let t = Table::deserialize(serde::de::value::MapAccessDeserializer::new(map))?;
                Ok(KindGlobs {
                    include: t.include,
                    exclude: t.exclude,
                })
            }

            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> std::result::Result<KindGlobs, A::Error> {
                match seq.next_element::<serde::de::IgnoredAny>()? {
                    None => Ok(KindGlobs::default()),
                    Some(_) => Err(serde::de::Error::invalid_type(
                        serde::de::Unexpected::Seq,
                        &self,
                    )),
                }
            }
        }

        d.deserialize_any(KindGlobsVisitor)
    }
}

/// The action taken when a nested source's clone fails with an auth error (DSC-68).
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum AuthFailureAction {
    Skip,
    Error,
}

/// Auth-failure policy for a nested source (DSC-68). When the nested source's
/// clone fails with a credential-denial error, `action` (`"error"` or `"skip"`)
/// governs whether `meld` exits non-zero or warns and continues, and `message`
/// is an optional line shown to the user alongside the standard auth-failure line.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OnAuthFailure {
    pub action: AuthFailureAction,
    #[serde(default)]
    pub message: Option<String>,
}

/// A source referenced by a curated super-source.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NestedSource {
    /// A repo spec, parsed exactly like a `meld` argument.
    pub source: String,
    /// The namespace to impose on the nested source, like `meld --namespace`
    /// (DSC-39).
    #[serde(default)]
    pub namespace: Option<String>,
    /// The kind of the item an item-link `source` names (DSC-100, LNK-21):
    /// `agent`, `rule`, or `command`. Read as a string here and parsed by
    /// [`NestedSource::item_kind`] so an unknown value is a `MindToml` error
    /// naming the entry, not an opaque deserialize failure.
    #[serde(default)]
    pub kind: Option<String>,
    /// When true, melding the super-source offers this nested source's items for
    /// install (the curator recommends installing it), instead of leaving them
    /// only registered and available. Default false (DSC-58).
    #[serde(default)]
    pub install: bool,
    /// A subset of the nested source's items to offer for install (DSC-62).
    /// Bare `kind:name` refs in source truth; a prefix in effect for the entry
    /// is applied at install time. `None` means this field is absent (fall back
    /// to the `install` boolean). `Some([])` is equivalent to `install = false`
    /// (offer nothing). Setting this alongside `install = true` is an error
    /// (DSC-64).
    #[serde(rename = "install-items", default)]
    pub install_items: Option<Vec<String>>,
    /// Profiles of the nested source to enable at install (PROF-26), as if
    /// given as `--profile`. Composes with `install-items` (the union is
    /// installed); setting it alongside `install = true` is an error.
    #[serde(default)]
    pub profiles: Option<Vec<String>>,
    /// `false` acts as `--no-default-profile` for the nested source (PROF-26).
    /// `None` and `Some(true)` keep `default` enabled.
    #[serde(rename = "default-profile", default)]
    pub default_profile: Option<bool>,
    /// Curator-supplied pin: track a named branch (DSC-59, DSC-41 one-of).
    #[serde(rename = "follow-branch", default)]
    pub follow_branch: Option<String>,
    /// Curator-supplied pin: fix to a named tag (DSC-59, DSC-41 one-of).
    #[serde(rename = "pin-tag", default)]
    pub pin_tag: Option<String>,
    /// Curator-supplied pin: fix to a specific commit sha (DSC-59, DSC-41
    /// one-of). Also emitted by `mind dump` (DUMP-1, DUMP-4, DSC-65).
    #[serde(rename = "pin-ref", default)]
    pub pin_ref: Option<String>,
    /// Curator-supplied pin: follow release versions in a range (VER-110,
    /// DSC-41 one-of).
    #[serde(rename = "pin-version", default)]
    pub pin_version: Option<String>,
    /// Curator-supplied convention scan roots (DSC-59 / DSC-50 shape): when
    /// set, convention discovery scans under each listed directory instead of
    /// the repo root.
    #[serde(default)]
    pub roots: Option<Vec<String>>,
    /// Curator-supplied `--add-root` convention roots (STO-55, DUMP-11): extra
    /// roots that compose with the nested source's discovery layer. Unlike
    /// `roots`, these are NOT gated by DSC-60 (add-root always composes, DSC-84);
    /// they are threaded to the nested meld as the consumer `--add-root` override.
    /// Emitted by `mind dump` (DUMP-11).
    #[serde(rename = "add-roots", default)]
    pub add_roots: Option<Vec<String>>,
    /// Curator-supplied flat skill layout (DSC-77): when true, the nested source
    /// uses the flat skill layout (DSC-74). Like `roots`, gated by DSC-60: applied
    /// only when the nested source ships no `mind.toml` of its own.
    #[serde(rename = "flat-skills", default)]
    pub flat_skills: bool,
    /// Curator-supplied lifecycle hooks (DSC-59). Addressed in mind.toml as
    /// `[[discover.sources.hooks]]` entries; validated the same way as a
    /// source-level `[[hooks]]` array.
    #[serde(default)]
    pub hooks: Vec<Hook>,
    /// Auth failure policy for this nested source (DSC-68). When set and the
    /// source's clone fails with credential-denial errors, `action` governs
    /// whether to skip or error, and `message` is shown to the user.
    #[serde(rename = "on-auth-failure", default)]
    pub on_auth_failure: Option<OnAuthFailure>,
    /// The mind home to meld this nested source into (HOME-10). Like `meld
    /// --home`, it must be an allowed home and outranks the nested source's
    /// own `[source] mind-home`.
    #[serde(rename = "mind-home", default)]
    pub mind_home: Option<String>,
}

impl NestedSource {
    /// The entry's `source` string for an error message. It is
    /// source-controlled and the message reaches the terminal unfiltered, so
    /// it is stripped (DSC-95).
    fn shown_source(&self) -> String {
        crate::sanitize::strip_ansi(&self.source)
    }

    /// The parsed `kind =` of this entry (DSC-100), or `None` when absent.
    ///
    /// An unknown kind word is a `MindToml` error naming the entry and the
    /// legal set. Whether the kind FITS the entry's link shape (LNK-21) is
    /// decided later, against the clone.
    pub fn item_kind(&self, toml_path: &Path) -> Result<Option<ItemKind>> {
        let Some(raw) = self
            .kind
            .as_deref()
            .map(str::trim)
            .filter(|k| !k.is_empty())
        else {
            return Ok(None);
        };
        ItemKind::parse(raw)
            .map(Some)
            .ok_or_else(|| MindError::MindToml {
                path: sanitized_path(toml_path),
                msg: format!(
                    "nested source '{}': unknown kind '{}'; expected agent, rule, or command",
                    self.shown_source(),
                    crate::sanitize::strip_ansi(raw)
                ),
            })
    }

    /// Validate this entry for mutual-exclusion constraints (DSC-64).
    ///
    /// `install = true` together with a non-empty `install_items` list is a
    /// `MindToml` error: offering all and offering a named subset are mutually
    /// exclusive.
    pub fn validate(&self, toml_path: &Path) -> Result<()> {
        if self.install
            && self
                .install_items
                .as_ref()
                .is_some_and(|items| !items.is_empty())
        {
            return Err(MindError::MindToml {
                path: sanitized_path(toml_path),
                msg: format!(
                    "nested source '{}': install = true and install-items are mutually exclusive; \
                     use install-items alone to offer a subset, or install = true to offer all",
                    self.shown_source()
                ),
            });
        }
        // spec: PROF-26 -- `profiles` is a subset directive like
        // `install-items`, so it conflicts with `install = true` the same way
        // (DSC-64), and each name must be well formed (PROF-2).
        if let Some(profiles) = &self.profiles {
            if self.install && !profiles.is_empty() {
                return Err(MindError::MindToml {
                    path: sanitized_path(toml_path),
                    msg: format!(
                        "nested source '{}': install = true and profiles are mutually exclusive; \
                         use profiles alone to offer those profiles, or install = true to offer \
                         the source's default",
                        self.shown_source()
                    ),
                });
            }
            for name in profiles {
                if let Some(reason) = crate::profile::name_problem(name) {
                    return Err(MindError::MindToml {
                        path: sanitized_path(toml_path),
                        msg: format!(
                            "nested source '{}': profile name '{}' {reason}",
                            self.shown_source(),
                            crate::sanitize::strip_ansi(name)
                        ),
                    });
                }
            }
        }
        Ok(())
    }

    /// Return the curator-supplied pin directive, or `None` when not set.
    ///
    /// Accepts any of `follow-branch`, `pin-tag`, `pin-ref`, or `pin-version`
    /// (DSC-59, DSC-41 one-of rule, VER-110). Declaring more than one, or a
    /// `pin-version` that does not parse, is a `MindToml` error.
    pub fn pin_directive(&self, toml_path: &Path) -> Result<Option<Pin>> {
        // spec: DSC-59 DSC-65 DSC-66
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
                msg: format!(
                    "nested source '{}': pin-version {v:?} is not a version range (such as \"^1.2\" or \"=1.2.3\")",
                    self.shown_source()
                ),
            })?;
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
                        "nested source '{}': conflicting pin directives: {}; declare at most one of follow-branch, pin-tag, pin-ref, pin-version",
                        self.shown_source(),
                        names.join(", ")
                    ),
                })
            }
        }
    }

    /// Resolve this nested source's curator-supplied lifecycle hooks in
    /// declaration order.
    ///
    /// Validation rules mirror the source-level `[[hooks]]` (see
    /// `MindToml::resolved_hooks`): the default event is Install, explicit
    /// "uninstall" maps to Uninstall, any other event string is a `MindToml`
    /// error naming the bad value and the legal set. Empty/whitespace `run`
    /// entries are silently dropped (HOOK-3).
    pub fn resolved_hooks(&self, toml_path: &std::path::Path) -> Result<Vec<ResolvedHook>> {
        resolve_hook_array(
            &self.hooks,
            toml_path,
            &format!("nested source '{}'", self.shown_source()),
            HookSite::Source,
        )
    }
}

impl Discover {
    /// Every per-kind glob list this section can carry, in kind order.
    ///
    /// The single enumeration of the kinds: `has_item_globs` and
    /// `validate_discover_patterns` both read it, so a kind added to
    /// [`Discover`] cannot be silently honored by one and skipped by the other
    /// (which is exactly how `commands` first landed: discovered by the scan,
    /// but neither authoritative nor validated).
    pub fn kinds(&self) -> [(ItemKind, &KindGlobs); 7] {
        [
            (ItemKind::Skill, &self.skills),
            (ItemKind::Agent, &self.agents),
            (ItemKind::Rule, &self.rules),
            (ItemKind::Command, &self.commands),
            (ItemKind::Workflow, &self.workflows),
            (ItemKind::Tool, &self.tools),
            (ItemKind::Resource, &self.resources),
        ]
    }

    /// Whether this section declares item globs (as opposed to only nested
    /// sources). Item globs turn off convention discovery; a bare `sources` list
    /// does not.
    pub fn has_item_globs(&self) -> bool {
        self.kinds().iter().any(|(_, g)| !g.include.is_empty())
    }
}

/// Validate every glob pattern in a `[discover]` section (DSC-81): patterns
/// must be relative (no leading `/` or `~`) and must not contain `..` components.
/// Called at parse time in [`MindToml::load`].
pub(super) fn validate_discover_patterns(discover: &Discover, toml_path: &Path) -> Result<()> {
    let all_globs: Vec<&str> = discover
        .kinds()
        .into_iter()
        .flat_map(|(_, g)| g.include.iter().chain(g.exclude.iter()))
        .map(String::as_str)
        .collect();

    for pattern in all_globs {
        let pp = std::path::Path::new(pattern);
        // DSC-95: the pattern is source-controlled and this message reaches the
        // terminal, so echo it stripped. The rejection tests the RAW pattern;
        // only the rendering is sanitized.
        let shown = crate::sanitize::strip_ansi(pattern);
        if pp.is_absolute() || pattern.starts_with('~') {
            return Err(MindError::MindToml {
                path: sanitized_path(toml_path),
                msg: format!(
                    "discover glob '{shown}' is absolute; globs must be relative to the repo root"
                ),
            });
        }
        use std::path::Component;
        if pp.components().any(|c| c == Component::ParentDir) {
            return Err(MindError::MindToml {
                path: sanitized_path(toml_path),
                msg: format!(
                    "discover glob '{shown}' contains '..'; globs must not escape the repo root"
                ),
            });
        }
    }
    Ok(())
}
