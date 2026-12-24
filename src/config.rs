//! User configuration for `mind`, stored at `~/.mind/config.toml`.

use serde::de::{self, Deserializer, MapAccess, Visitor};
use serde::ser::{SerializeStruct, Serializer};
use serde::{Deserialize, Serialize};

use crate::error::{MindError, Result};
use crate::kind::ItemKind;

/// One agent home ("lobe") in the config, optionally carrying a `kinds` filter
/// (HARN-1). A lobe with no filter (`kinds == None`) admits all linkable kinds,
/// which is the historical behavior; a filtered lobe admits only the listed
/// kinds.
///
/// Serialization is shape-preserving for backward compatibility: a no-`kinds`
/// entry round-trips as a bare string (`"~/.claude"`), exactly as the original
/// `lobes = ["~/.claude"]` config did. A filtered entry serializes as an inline
/// table (`{ path = "~/.gemini", kinds = ["skill", "agent"] }`). On the way in,
/// both a bare string and the table form parse; an unknown table key or an
/// invalid kind string is rejected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LobeEntry {
    /// The lobe directory. `~` is expanded at resolution time; stored verbatim.
    pub path: String,
    /// The kinds this lobe admits, or `None` for "all linkable kinds".
    pub kinds: Option<Vec<ItemKind>>,
}

impl LobeEntry {
    /// A lobe path with no kinds filter (admits all kinds).
    pub fn bare(path: impl Into<String>) -> Self {
        LobeEntry {
            path: path.into(),
            kinds: None,
        }
    }

    /// The lobe directory path.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// The kinds filter, or `None` for "all linkable kinds".
    pub fn kinds(&self) -> Option<&[ItemKind]> {
        self.kinds.as_deref()
    }
}

impl Serialize for LobeEntry {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match &self.kinds {
            // Backward compat: a no-kinds lobe is a bare string, so an existing
            // `lobes = ["~/.claude"]` config round-trips unchanged.
            None => serializer.serialize_str(&self.path),
            Some(kinds) => {
                let mut st = serializer.serialize_struct("LobeEntry", 2)?;
                st.serialize_field("path", &self.path)?;
                let kind_strs: Vec<&str> = kinds.iter().map(|k| k.as_str()).collect();
                st.serialize_field("kinds", &kind_strs)?;
                st.end()
            }
        }
    }
}

impl<'de> Deserialize<'de> for LobeEntry {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct LobeEntryVisitor;

        impl<'de> Visitor<'de> for LobeEntryVisitor {
            type Value = LobeEntry;

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a lobe path string or a { path, kinds } table")
            }

            fn visit_str<E>(self, v: &str) -> std::result::Result<LobeEntry, E>
            where
                E: de::Error,
            {
                Ok(LobeEntry::bare(v.to_string()))
            }

            fn visit_string<E>(self, v: String) -> std::result::Result<LobeEntry, E>
            where
                E: de::Error,
            {
                Ok(LobeEntry::bare(v))
            }

            fn visit_map<A>(self, mut map: A) -> std::result::Result<LobeEntry, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut path: Option<String> = None;
                let mut kinds: Option<Vec<String>> = None;
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "path" => {
                            if path.is_some() {
                                return Err(de::Error::duplicate_field("path"));
                            }
                            path = Some(map.next_value()?);
                        }
                        "kinds" => {
                            if kinds.is_some() {
                                return Err(de::Error::duplicate_field("kinds"));
                            }
                            kinds = Some(map.next_value()?);
                        }
                        // deny_unknown_fields semantics on the table variant.
                        other => {
                            return Err(de::Error::unknown_field(other, &["path", "kinds"]));
                        }
                    }
                }
                let path = path.ok_or_else(|| de::Error::missing_field("path"))?;
                let kinds = match kinds {
                    Some(strs) => Some(ItemKind::parse_kinds(&strs).map_err(de::Error::custom)?),
                    None => None,
                };
                Ok(LobeEntry { path, kinds })
            }
        }

        deserializer.deserialize_any(LobeEntryVisitor)
    }
}

/// Persistent settings in `config.toml`: the agent homes ("lobes"), SSH
/// preference, absorb destination, metadata cap, hook history and logging, and
/// the extra mind homes.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Agent homes ("lobes") `mind` links installed items into. Empty means "use
    /// the default" (see [`crate::paths::Paths::agent_homes`]). Each entry is
    /// either a bare path string or a `{ path, kinds }` table (HARN-1). `~` is
    /// expanded at resolution time; entries are stored verbatim.
    #[serde(default)]
    pub lobes: Vec<LobeEntry>,

    /// Prefer SSH for melded remotes. When true, `meld` rewrites an https remote
    /// (e.g. a `owner/repo` shorthand) to its `git@host:owner/repo` SSH form, so
    /// cloning uses the user's SSH key/agent instead of prompting for an https
    /// username/password (CLI-19). Local paths and explicit `git@`/`ssh://` specs
    /// are unaffected. Default false (https).
    #[serde(default)]
    pub ssh: bool,

    /// Default destination source for `absorb` (ABS-2). When set, `absorb` uses
    /// this path as the destination unless `--to` or `MIND_ABSORB_TO` is given.
    /// Saved interactively when the user chooses a destination via the ABS-3 prompt
    /// and confirms saving (ABS-4). `~` is expanded at use.
    ///
    /// The canonical config key is `absorb-to` (kebab-case); `absorb_to` (snake_case)
    /// is accepted as a legacy alias. New writes always emit `absorb-to`.
    // spec: CLI-171
    #[serde(
        rename = "absorb-to",
        alias = "absorb_to",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub absorb_to: Option<String>,

    /// Ceiling for every source-controlled metadata read (DSC-103). Stored as
    /// written (`"32MiB"`, `"16777216"`, `"unlimited"`) and parsed at startup by
    /// [`resolve_metadata_limit_detail`]; absent means the [`METADATA_SIZE_LIMIT`]
    /// default. The lowest-precedence of the three ways to set it: the
    /// `--max-metadata-size` flag and `MIND_MAX_METADATA_SIZE` both outrank it
    /// (DSC-104).
    // spec: DSC-103
    #[serde(
        rename = "max-metadata-size",
        alias = "max_metadata_size",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub max_metadata_size: Option<String>,

    /// How many hook results `~/.mind/hooks/history.jsonl` keeps (HOOK-163);
    /// `0` turns the history off. Absent means
    /// [`crate::hook::log::DEFAULT_HISTORY`].
    // spec: HOOK-164
    #[serde(
        rename = "hook-history",
        alias = "hook_history",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub hook_history: Option<usize>,

    /// Save each hook's output to a log file (HOOK-165): `true` for
    /// `~/.mind/hooks/logs`, a path (relative to `~/.mind`) for a directory of
    /// your own, `false` (or absent) for no logs. The `--hook-log` flag outranks it.
    // spec: HOOK-165
    #[serde(
        rename = "hook-log",
        alias = "hook_log",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub hook_log: Option<HookLogSetting>,

    /// Which hook logs to keep (HOOK-170): `all` (the default) or `failed`.
    /// Applies only when logging is on; the `--hook-log-keep` flag outranks it.
    // spec: HOOK-170
    #[serde(
        rename = "hook-log-keep",
        alias = "hook_log_keep",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub hook_log_keep: Option<crate::hook::log::LogKeep>,

    /// Additional mind homes a source may be melded into (HOME-2), on top of
    /// the default `~/.mind` and `$MIND_HOMES`. `~` is expanded at use, and a
    /// relative entry is relative to the default mind home.
    // spec: HOME-2
    #[serde(
        rename = "mind-homes",
        alias = "mind_homes",
        default,
        skip_serializing_if = "Vec::is_empty"
    )]
    pub mind_homes: Vec<String>,

    /// Mind homes mind recorded for sources melded into a home of their own
    /// while no extra homes were set (HOME-17), as absolute paths. Read only
    /// while `MIND_HOMES` and `mind-homes` are both unset.
    // spec: HOME-17
    #[serde(
        rename = "source-homes",
        alias = "source_homes",
        default,
        skip_serializing_if = "Vec::is_empty"
    )]
    pub source_homes: Vec<String>,

    /// Source lobes in extra homes that mind linked items into (LIFE-61), as
    /// absolute paths. Interrupted-transaction recovery trusts these lobes.
    /// It does not trust a lobe that only an extra home's own files name.
    // spec: LIFE-61
    #[serde(
        rename = "known-lobes",
        alias = "known_lobes",
        default,
        skip_serializing_if = "Vec::is_empty"
    )]
    pub known_lobes: Vec<String>,
}

/// The `hook-log` config value (HOOK-165): on/off, or a directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum HookLogSetting {
    Enabled(bool),
    Dir(String),
}

// By hand rather than `untagged`, so a wrong type names what the key takes
// instead of serde's "did not match any variant".
impl<'de> Deserialize<'de> for HookLogSetting {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct V;
        impl Visitor<'_> for V {
            type Value = HookLogSetting;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("true, false, or a directory path")
            }
            fn visit_bool<E: de::Error>(self, b: bool) -> std::result::Result<Self::Value, E> {
                Ok(HookLogSetting::Enabled(b))
            }
            fn visit_str<E: de::Error>(self, s: &str) -> std::result::Result<Self::Value, E> {
                Ok(HookLogSetting::Dir(s.to_string()))
            }
        }
        d.deserialize_any(V)
    }
}

use crate::settings::MIND_MAX_METADATA_SIZE;

/// Resolve the metadata size cap from its three origins, highest precedence
/// first: the `--max-metadata-size` flag, `MIND_MAX_METADATA_SIZE`, then the
/// `max-metadata-size` config key. `None` everywhere yields the
/// [`METADATA_SIZE_LIMIT`] default (DSC-104).
///
/// Pure in its three inputs so the precedence is testable without a process
/// environment shared by every other test in the binary; `main::run` gathers
/// them. A value that is present but unparseable is a hard error naming its
/// origin, never a silent fallback to the next one down: an operator who typed
/// a cap and got the default instead would have no way to tell (DSC-105).
///
/// Startup uses [`resolve_metadata_limit_detail`], which also names the
/// origin; this value-only form remains for the precedence tests.
#[cfg(test)]
pub fn resolve_metadata_limit(
    flag: Option<&str>,
    env: Option<&str>,
    configured: Option<&str>,
) -> Result<u64> {
    resolve_metadata_limit_detail(flag, env, configured).map(|(limit, _)| limit)
}

/// Which of the three origins supplied the metadata cap in force, carrying the
/// raw value as written (DSC-104). `Default` means none of them did.
///
/// Recorded once at startup (`main::run`, beside
/// [`crate::limits::set_metadata_size_limit`]) so `config show` can say where
/// its effective value came from without re-reading the environment and
/// guessing (CLI-241).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MetadataLimitOrigin {
    /// This run's `--max-metadata-size`.
    Flag(String),
    /// `MIND_MAX_METADATA_SIZE`.
    Env(String),
    /// The `max-metadata-size` config key.
    Config(String),
    /// Nothing was set: the built-in default.
    Default,
}

impl MetadataLimitOrigin {
    /// The name an operator knows this origin by, for messages.
    pub fn label(&self) -> &'static str {
        match self {
            MetadataLimitOrigin::Flag(_) => "--max-metadata-size",
            MetadataLimitOrigin::Env(_) => MIND_MAX_METADATA_SIZE,
            MetadataLimitOrigin::Config(_) => "the 'max-metadata-size' config key",
            MetadataLimitOrigin::Default => "the built-in default",
        }
    }

    /// The raw value as written, `None` for the default.
    pub fn raw(&self) -> Option<&str> {
        match self {
            MetadataLimitOrigin::Flag(raw)
            | MetadataLimitOrigin::Env(raw)
            | MetadataLimitOrigin::Config(raw) => Some(raw),
            MetadataLimitOrigin::Default => None,
        }
    }
}

/// Resolve the metadata size cap from its three origins (flag, then
/// `MIND_MAX_METADATA_SIZE`, then the config key; the default when none is
/// set, DSC-104) and report which origin supplied it. A present but
/// unparseable value is a hard error naming its origin, never a fallback to
/// the next one down (DSC-105).
pub fn resolve_metadata_limit_detail(
    flag: Option<&str>,
    env: Option<&str>,
    configured: Option<&str>,
) -> Result<(u64, MetadataLimitOrigin)> {
    let origin = match (flag, env, configured) {
        (Some(raw), _, _) => MetadataLimitOrigin::Flag(raw.to_string()),
        (None, Some(raw), _) => MetadataLimitOrigin::Env(raw.to_string()),
        (None, None, Some(raw)) => MetadataLimitOrigin::Config(raw.to_string()),
        (None, None, None) => {
            return Ok((
                crate::limits::METADATA_SIZE_LIMIT,
                MetadataLimitOrigin::Default,
            ));
        }
    };
    let raw = origin.raw().unwrap_or_default();
    let limit =
        crate::limits::parse_metadata_size(raw).map_err(|msg| MindError::BadMetadataSize {
            origin: origin.label().to_string(),
            msg,
        })?;
    Ok((limit, origin))
}

static METADATA_LIMIT_ORIGIN: std::sync::OnceLock<MetadataLimitOrigin> = std::sync::OnceLock::new();

/// Record where this run's metadata cap came from. First call wins; `main::run`
/// makes the only one.
pub fn set_metadata_limit_origin(origin: MetadataLimitOrigin) {
    let _ = METADATA_LIMIT_ORIGIN.set(origin);
}

/// Where this run's metadata cap came from, or `None` when startup never
/// recorded it (unit tests, and the verbs that skip the cap, DSC-113).
pub fn metadata_limit_origin() -> Option<&'static MetadataLimitOrigin> {
    METADATA_LIMIT_ORIGIN.get()
}

/// Whether `raw` is a zero-valued size (`0`, `0MiB`, ...) that turns the
/// metadata cap off (DSC-110), as opposed to the words `unlimited`/`none`,
/// which say so on purpose. A zero is the likelier typo for "a small cap", so
/// startup warns about it; the words stay silent.
pub fn zero_turns_cap_off(raw: &str) -> bool {
    if crate::limits::parse_metadata_size(raw) != Ok(u64::MAX) {
        return false;
    }
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_ascii_lowercase();
    if matches!(cleaned.as_str(), "unlimited" | "none") {
        return false;
    }
    // Only a zero count reaches u64::MAX through a number: a literal byte count
    // of u64::MAX is a real (if absurd) ceiling, not the zero spelling.
    let digits: &str = cleaned
        .split(|c: char| !c.is_ascii_digit())
        .next()
        .unwrap_or_default();
    !digits.is_empty() && digits.chars().all(|c| c == '0')
}

pub(crate) mod edit;

#[cfg(test)]
impl Config {
    /// [`crate::settings::Settings::save_config`], chained onto a fixture's
    /// struct literal.
    pub fn save(&self, paths: &crate::paths::Paths) -> Result<()> {
        paths.settings().save_config(self)
    }
}

#[cfg(test)]
mod tests;
