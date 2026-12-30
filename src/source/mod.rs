//! Melded sources: the GitHub (or arbitrary git) repos `mind` pulls items from.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{MindError, Result};
use crate::paths::Paths;

mod parse;
mod registry;

pub(super) use parse::*;
pub(super) use registry::*;

/// The version-pin recorded on a melded source (STO-18).
///
/// Persisted at meld time and never changed by `sync`. The implicit default
/// (when absent from sources.json) is `DefaultBranch`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "kebab-case")]
pub enum Pin {
    /// Track the remote default branch (no explicit pin; the implicit default).
    #[default]
    DefaultBranch,
    /// Track a named branch: reset to that branch tip on sync.
    FollowBranch(String),
    /// Fixed to a tag: re-fetches tags on sync; resets to that tag (moves if
    /// the upstream tag was re-pointed, stays if it was not).
    Tag(String),
    /// Fixed to a specific commit sha: effectively immutable across syncs.
    Ref(String),
    /// Follow the source's semver release tags within a range (VER-30).
    Version(VersionPin),
}

impl Pin {
    /// Whether the pin floats, for the POL-20 pinned check: a branch, or a
    /// version range. An exact version (`=X.Y.Z`) is pinned (VER-100).
    pub fn is_floating(&self) -> bool {
        match self {
            Pin::DefaultBranch | Pin::FollowBranch(_) => true,
            Pin::Tag(_) | Pin::Ref(_) => false,
            Pin::Version(v) => !matches!(v.parsed_range(), Some(crate::version::Range::Exact(_))),
        }
    }
}

/// A version pin's record (VER-30): the range, the release it resolved to,
/// and the highest release seen at the last resolution, in range or not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionPin {
    /// The range as written (`^1.2`, `=1.2.3`), parsed by
    /// [`crate::version::Range::parse`].
    pub range: String,
    /// The selected release's version, unset until resolved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved: Option<String>,
    /// The tag the selected release came from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    /// The highest release seen at the last resolution (VER-61 reads it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub highest: Option<String>,
    /// The tag `highest` came from, for the breaking prompt's notes (VER-64).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub highest_tag: Option<String>,
    /// `resolved` is on the yanked list read at the last sync (VER-46), so
    /// `recall` can mark it without a fetch (VER-90).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub yanked: bool,
    /// The range the default branch's `pin-version` recommends, read at the
    /// last resolution (VER-140). A hint only: it never changes `range`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommended: Option<String>,
    /// The default branch's `[source].auto-update` at the last resolution
    /// (AUP-5): what the maintainer declares, not what the consumer granted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_update: Option<crate::auto_update::Level>,
}

impl VersionPin {
    /// A pin for `range` that has not been resolved yet.
    pub fn unresolved(range: &crate::version::Range) -> VersionPin {
        VersionPin {
            range: range.to_string(),
            resolved: None,
            tag: None,
            highest: None,
            highest_tag: None,
            yanked: false,
            recommended: None,
            auto_update: None,
        }
    }

    /// The stored range, or `None` when it does not parse. `revalidate` drops
    /// such a record at registry load, so callers past that point see `Some`.
    pub fn parsed_range(&self) -> Option<crate::version::Range> {
        crate::version::Range::parse(&self.range)
    }
}

/// A recorded install hook for an ITEM (HOOK-110), kept in
/// [`crate::manifest::InstalledItem::install_hooks`].
///
/// Tracks the command and the commit at which it last ran. When `ran_at` is
/// `None` the hook was recorded but skipped, so `upgrade` should re-offer it.
/// The source-level record is [`RecordedSourceHook`], which additionally
/// carries the event and the provenance a source hook needs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordedHook {
    /// The install hook command that was offered.
    pub command: String,
    /// The source commit this hook last RAN at; `None` if it was recorded but
    /// skipped (so `upgrade` can re-offer it). Mirrors the old
    /// `install_hook_commit == None` "recorded but never run" state.
    #[serde(default)]
    pub ran_at: Option<String>,
}

/// The lifecycle event a source-level hook run is recorded under (HOOK-124).
///
/// Only the install and update events are recorded: an uninstall hook fires at
/// `unmeld` (or on demand) and is never pending (HOOK-55), so it has no run
/// state to key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RecordedEvent {
    Install,
    Update,
}

impl RecordedEvent {
    /// The event's spelling, matching `HookEvent::as_str`.
    pub fn as_str(self) -> &'static str {
        match self {
            RecordedEvent::Install => "install",
            RecordedEvent::Update => "update",
        }
    }

    /// The recorded counterpart of a lifecycle event, or `None` for an event
    /// that carries no run state (uninstall, HOOK-55).
    pub fn of(event: crate::discovery::mindfile::HookEvent) -> Option<RecordedEvent> {
        match event {
            crate::discovery::mindfile::HookEvent::Install => Some(RecordedEvent::Install),
            crate::discovery::mindfile::HookEvent::Update => Some(RecordedEvent::Update),
            // The items event's run state is the applied set (HOOK-195),
            // recorded apart from the commit-keyed records.
            crate::discovery::mindfile::HookEvent::Uninstall
            | crate::discovery::mindfile::HookEvent::Items => None,
        }
    }
}

/// Where a recorded source hook's command came from, when it is NOT one the
/// source's own manifest declares.
///
/// A record with no origin is an ordinary declared hook: the clone's
/// `mind.toml` is its source of truth, and `upgrade` only re-offers it while
/// the clone still declares it (HOOK-55). The two variants below have no such
/// backing declaration, so they are carried on the record itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HookOrigin {
    /// A consumer `meld --install-hook` command (HOOK-56). It replaces the
    /// source's declared install AND update hooks, so it outlives any single
    /// declaration and must be re-applied at every `upgrade`.
    Override,
    /// A curator `[[discover.sources.hooks]]` entry (DSC-61, HOOK-127). It
    /// lives in the PARENT super-source's manifest, not in this source's
    /// clone, so the clone can never be asked what it declares.
    Curated,
}

/// A recorded source-level hook (HOOK-55, HOOK-124, HOOK-127).
///
/// The record is keyed by `(command, event)`: the same command declared for
/// both the install and the update event is two independent records, so
/// running one never marks the other as already run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordedSourceHook {
    /// The effective hook command that was offered.
    pub command: String,
    /// The source commit this hook last RAN at; `None` if it was recorded but
    /// skipped (so `upgrade` can re-offer it). Mirrors the old
    /// `install_hook_commit == None` "recorded but never run" state.
    #[serde(default)]
    pub ran_at: Option<String>,
    /// The event this record belongs to (HOOK-124). Absent in a `sources.json`
    /// written before the record carried one, where every entry was an install
    /// hook, so `None` reads as `Install`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event: Option<RecordedEvent>,
    /// The hook's declared `name`, kept only for a record with an `origin`: a
    /// curated or overriding hook has no manifest entry in the clone to read a
    /// label back from. `None` for a declared hook (its label comes from the
    /// clone's `mind.toml`, HOOK-51).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The hook's declared `optional` flag, kept for the same reason as `name`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub optional: bool,
    /// Where the command came from, when it is not declared by the source's own
    /// manifest (HOOK-56, HOOK-127). `None` = declared by the source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<HookOrigin>,
    /// True when `ran_at` is a BASELINE rather than a run: the commit the hook
    /// was recorded at without ever running (HOOK-121: a declared update hook
    /// recorded at `meld`, so it is not pending until the source moves).
    /// Cleared the moment the hook actually runs.
    #[serde(default, skip_serializing_if = "is_false")]
    pub baseline: bool,
}

/// `skip_serializing_if` helper: omit a `false` flag from `sources.json`.
fn is_false(b: &bool) -> bool {
    !*b
}

/// A source's record for one items hook (HOOK-195), keyed by its command.
///
/// `applied` is the installed set the hook last ran with successfully, or
/// `None` when it has never succeeded. A skip, decline, or failure leaves it
/// unchanged, so the hook stays pending until a run applies the current set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordedItemsHook {
    /// The items hook command.
    pub command: String,
    /// The installed set this hook last applied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applied: Option<Vec<crate::hook::items::AppliedItem>>,
    /// A curated hook's declared `name` (HOOK-127): there is no manifest in
    /// the clone to read it back from. `None` for a declared hook.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// A curated hook's declared `optional` flag.
    #[serde(default, skip_serializing_if = "is_false")]
    pub optional: bool,
    /// `Some(Curated)` for a curator's `[[discover.sources.hooks]]` entry
    /// (HOOK-190), `None` for a hook the clone's `mind.toml` declares.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<HookOrigin>,
}

impl RecordedSourceHook {
    /// A declared install-event record, the shape every entry had before the
    /// record carried an event.
    pub fn install(command: impl Into<String>, ran_at: Option<String>) -> RecordedSourceHook {
        RecordedSourceHook {
            command: command.into(),
            ran_at,
            event: Some(RecordedEvent::Install),
            name: None,
            optional: false,
            origin: None,
            baseline: false,
        }
    }

    /// The event this record belongs to; a record with none is an install
    /// record (HOOK-124, back-compat).
    pub fn event(&self) -> RecordedEvent {
        self.event.unwrap_or(RecordedEvent::Install)
    }

    /// Whether this record is the one for `(command, event)`.
    pub fn is(&self, command: &str, event: RecordedEvent) -> bool {
        self.command == command && self.event() == event
    }

    /// Whether the hook is pending at `current` (HOOK-55): never run (or
    /// skipped), or last run at a different commit than the source is on now.
    pub fn pending(&self, current: &str) -> bool {
        self.ran_at.as_deref() != Some(current)
    }

    /// The label a disclosure shows: the recorded `name` when it carries one,
    /// else the command (HOOK-51).
    pub fn label(&self) -> &str {
        match self.name.as_deref() {
            Some(n) if !n.trim().is_empty() => n,
            _ => &self.command,
        }
    }
}

/// How a source's items were discovered, when they came from a Claude plugin
/// manifest rather than convention or `mind.toml` (MKT-10). Recorded at meld
/// time and shown by `recall --sources` / the probe source view so a
/// native-plugin source is distinguishable from a convention or `mind.toml`
/// source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ManifestOrigin {
    /// Items came from a single `.claude-plugin/plugin.json`.
    ClaudePlugin,
    /// Items came from a `.claude-plugin/marketplace.json` catalog.
    ClaudeMarketplace,
}

impl ManifestOrigin {
    /// The name `recall --sources` and the TUI's source dialog show.
    pub fn label(self) -> &'static str {
        match self {
            ManifestOrigin::ClaudePlugin => "claude-plugin",
            ManifestOrigin::ClaudeMarketplace => "claude-marketplace",
        }
    }
}

/// One melded source repo.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Source {
    /// Source identity `host/owner/repo`, e.g. `github.com/james/agents`. Unique
    /// per registry; equals the clone path under `sources/`.
    pub name: String,
    /// Clone URL, e.g. `https://github.com/james/agents`.
    pub url: String,
    /// Host segment used for the on-disk path, e.g. `github.com`.
    pub host: String,
    /// Owner segment, e.g. `james`.
    pub owner: String,
    /// Repo segment, e.g. `agents`.
    pub repo: String,
    /// Commit last seen by `mind sync` (40-char sha), or `None` if never synced.
    #[serde(default)]
    pub commit: Option<String>,
    /// Repo description from its `mind.toml [source]`, if any.
    #[serde(default)]
    pub description: Option<String>,
    /// The effective consumer namespace prefix (the display prefix applied to
    /// item names). Set from `meld --namespace`, a curated entry's `as`/`namespace`, a
    /// marketplace entry name, an accepted `[source].namespace`, or a collision
    /// prompt. Overrides the repo's own `[source].namespace`. Persisted (never
    /// changed by `sync`). This is NOT the source's identity; see `as_alias`.
    #[serde(default)]
    pub alias: Option<String>,
    /// The identity alias (STO-58): the namespace declared BEFORE the clone -
    /// the consumer `--namespace`, a curated `[discover].sources` `as`/`namespace`, or a
    /// marketplace entry name. It is the part of the alias that discriminates one
    /// source instance of a repo from another, so it (not the display `alias`)
    /// feeds the `@<alias>` identity suffix (STO-58) and the per-instance clone
    /// path (STO-59). `None` for a bare meld, and for a source whose only prefix
    /// is an accepted `[source].namespace` or a collision-resolved prefix (those are
    /// decided after the clone and are display-only). Absent in older
    /// sources.json deserializes as `None`, so a legacy source keeps its bare
    /// identity and existing clone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub as_alias: Option<String>,
    /// The version pin (STO-18). Persisted at meld and not changed by sync.
    /// Absent in older sources.json files deserializes as `DefaultBranch`.
    #[serde(default)]
    pub pin: Pin,
    /// Consumer-supplied scan roots from `meld --root` (STO-17). When set,
    /// convention discovery scans under each of these repo-root-relative dirs
    /// instead of the repo root. Persisted at meld and not changed by sync.
    /// None => use `[source].roots` from mind.toml, or the repo root.
    #[serde(default)]
    pub roots: Option<Vec<String>>,
    /// Consumer `--flat-skills` override (STO-44, DSC-75): when true, convention
    /// discovery finds skills as bare-name directories at each scan root (no
    /// `skills/` container). Persisted at meld and not changed by sync. False (or
    /// absent in older sources.json) means fall back to the source's own
    /// `[source].flat-skills` or the `skills/` container (DSC-74).
    #[serde(default)]
    pub flat_skills: bool,
    /// Consumer `meld --full-history` (DSC-121): keep the clone's complete git
    /// history whatever the source's `[source] history` says. Persisted at meld
    /// and honored by every later sync. False (or absent in older sources.json)
    /// leaves the clone depth to the source (DSC-118, DSC-120).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub full_history: bool,
    /// Consumer-supplied additive scan roots from `meld --add-root` (STO-55,
    /// DSC-84): convention-scanned in addition to whatever discovery layer is
    /// authoritative for the source (a plugin manifest, an authoritative
    /// mind.toml, or the ordinary convention scan). Persisted at meld and not
    /// changed by sync. None means no additional roots.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub add_roots: Option<Vec<String>>,
    /// The item path of an item-link source instance (LNK-4): the linked item's
    /// repo-root-relative path parsed from a deep tree/blob URL (a skill
    /// directory, or the `.md` file itself for a file link, LNK-20).
    /// When set, the source's identity (`name`) carries a `#<path>` suffix and
    /// its catalog is exactly that one item (LNK-7). None for an ordinary
    /// source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_path: Option<String>,
    /// The directory of the plugin this source is, when a marketplace entry
    /// lists a plugin in a subdirectory of its repo (STO-102, MKT-19). The
    /// source's items are that plugin's components and nothing else of the
    /// repo. Follows the entry when `sync`, `upgrade`, or a re-pin reads it
    /// again (MKT-22).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin_path: Option<String>,
    /// The component paths a marketplace entry declares for the plugin this
    /// source is (STO-103, MKT-27). As written there: the scan checks each
    /// before it reads anything. Follows the entry as `plugin_path` does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin_components: Option<crate::discovery::plugin_manifest::ComponentPaths>,
    /// The curator this source was registered from (STO-82): the identity of the
    /// `[discover].sources` super-source (or marketplace catalog) whose list
    /// named it. Set at registration and not changed by `sync`; absent for a
    /// directly-melded source, and absent for every source a binary older than
    /// STO-82 registered. `curate` reads it to tell "no longer listed" from
    /// "never curated" (curate.md CUR-7).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub curated_by: Option<String>,
    /// The consumer's explicit kind for a file link (STO-81, LNK-21/LNK-22):
    /// `meld/learn --kind <kind>` or a `[discover].sources` entry's `kind =`.
    /// Persisted at meld and not changed by `sync`. None means the kind is
    /// resolved from the clone on every scan (containing directory, else
    /// frontmatter), which is also how a source registered before this field
    /// reads back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_kind: Option<crate::kind::ItemKind>,
    /// The manifest origin of this source's items (MKT-10), when they came from
    /// a Claude plugin manifest (`.claude-plugin/plugin.json` or
    /// `marketplace.json`). `None` for a convention- or `mind.toml`-discovered
    /// source. Persisted at meld; shown by `recall --sources` / probe.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<ManifestOrigin>,
    /// The plugin `version` declared in a `.claude-plugin` manifest (MKT-6),
    /// recorded for display only. Informational: drift/upgrade still compare
    /// source content hash and commit, never this value. `None` when the source
    /// did not come from a plugin manifest or declared no version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin_version: Option<String>,
    /// The hooks recorded for this source (HOOK-55, HOOK-124). Supersedes the
    /// legacy single `install_hook`/`install_hook_commit` pair, which is
    /// migrated into this on load. Each entry records the command, the event it
    /// belongs to, and the commit it last ran at. Install and update hooks share
    /// the vec but not a key: the record is keyed by `(command, event)`.
    #[serde(default)]
    pub install_hooks: Vec<RecordedSourceHook>,
    /// The items hooks' records (HOOK-195): per items hook, the installed set
    /// it last applied, plus each curated items hook's declaration (HOOK-190).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items_hooks: Vec<RecordedItemsHook>,
    /// Legacy: the install hook command in effect for this source (HOOK-31).
    /// Load-only; migrated into `install_hooks` by `migrate_legacy_hook` and
    /// not re-emitted once migrated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_hook: Option<String>,
    /// Legacy: the commit the install hook last ran at (HOOK-31). Load-only;
    /// migrated into `install_hooks` by `migrate_legacy_hook` and not
    /// re-emitted once migrated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_hook_commit: Option<String>,
    /// The enabled install profiles (PROF-19), `default` recorded by name.
    /// `Some` marks the source profile-tracked. Absent for a source registered
    /// before profiles, or installed by the CLI-23 install-all offer; needs no
    /// schema bump (STO-50).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profiles: Option<Vec<String>>,
    /// The bare `kind:name` keys the enabled profiles expanded to when last
    /// applied (PROF-19). `upgrade` offers a member missing from it (PROF-21)
    /// and reports a key that left the expansion (PROF-22).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_snapshot: Option<Vec<String>>,
    /// The bare `kind:name` keys of a source installed whole, as last seen
    /// (LIFE-53). `Some` marks it whole-tracked: `upgrade` installs a catalog
    /// item missing from it (LIFE-54). Ignored while profile-tracked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub whole_snapshot: Option<Vec<String>>,
    /// The consumer's auto-update grant (AUP-8). `None` is never granted;
    /// `Some(Off)` is revoked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_update: Option<crate::auto_update::Level>,
    /// The consumer's lobe for this source's items (LOBE-7), from `meld
    /// --lobe` / `learn <url> --lobe`, as given (a relative path is resolved
    /// against the source's home on use). Outranks the source's own `[source]
    /// lobe`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lobe: Option<String>,
    /// The consumer chose this source's home (`meld --home`, `learn <url>
    /// --home`, a curator entry's `mind-home`), so its own `[source]
    /// mind-home` does not move it on `upgrade` (HOME-15).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub chosen_home: bool,
}

impl Source {
    /// Whether this source is profile-tracked (PROF-19): either profile field
    /// is recorded. An untracked source is outside PROF-21..24.
    pub fn is_profile_tracked(&self) -> bool {
        self.profiles.is_some() || self.profile_snapshot.is_some()
    }

    /// Whether the source is its whole repo, rather than one item (LNK-7) or
    /// one plugin (MKT-19) of it. Only then does what the repo's root says of
    /// the repo apply to it: the inventory, profiles, and plugin manifests
    /// there, and the sources they curate.
    pub fn is_whole_repo(&self) -> bool {
        self.item_path.is_none() && self.plugin_path.is_none()
    }

    /// Whether this is a local-path source (`host == "local"`).
    pub fn is_local(&self) -> bool {
        self.host == "local"
    }

    /// The URL's scheme when it is a cleartext transport (`http`, `git`), as
    /// written. `None` for https, ssh (either form), and local paths (POL-70).
    pub fn insecure_scheme(&self) -> Option<&str> {
        if self.is_local() {
            return None;
        }
        let (scheme, _) = self.url.split_once("://")?;
        ["http", "git"]
            .iter()
            .any(|s| s.eq_ignore_ascii_case(scheme))
            .then_some(scheme)
    }

    /// The base repo identity `host/owner/repo`, without an item-link `#path`
    /// or consumer-alias `@alias` suffix. Equal to `name` for an ordinary,
    /// unaliased source. This is what managed policy allowlists match against
    /// (LNK-11) and what the compare/browse URLs derive from (CLI-176).
    pub fn base_identity(&self) -> String {
        format!("{}/{}/{}", self.host, self.owner, self.repo)
    }

    /// The canonical identity `name` derived from this source's parts (STO-13,
    /// STO-58, LNK-4): `host/owner/repo`, plus a `#<item_path>` suffix for an
    /// item-link instance, plus a trailing `@<alias>` segment for a consumer
    /// prefix. `@<alias>` is always last, so it composes with `#<path>` as
    /// `host/owner/repo#<path>@<alias>`.
    pub fn compute_name(&self) -> String {
        let mut n = self.base_identity();
        if let Some(p) = &self.item_path {
            n.push('#');
            n.push_str(p);
        }
        if let Some(a) = &self.as_alias
            && !a.is_empty()
        {
            n.push('@');
            n.push_str(a);
        }
        n
    }

    /// What the repo of this source is compared by: its `host/owner/repo` in
    /// lowercase. Forges read those parts without regard to case, and so do some
    /// file systems, where two spellings would share a clone. A local path is
    /// compared as written.
    // spec: STO-105
    pub fn repo_key(&self) -> String {
        let base = self.base_identity();
        if self.is_local() {
            base
        } else {
            base.to_ascii_lowercase()
        }
    }

    /// What this source is compared by: its `name` with the [`Self::repo_key`]
    /// in it. Two spellings of one source have the same key. `name` is what it
    /// is registered, shown, and selected by.
    // spec: STO-105
    pub fn identity_key(&self) -> String {
        let repo = self.repo_key();
        match self.name.get(repo.len()..) {
            Some(tail) => format!("{repo}{tail}"),
            None => self.name.clone(),
        }
    }

    /// Whether `other` names this source, in the same letter case or another.
    // spec: STO-105
    pub fn is_same_source(&self, other: &Source) -> bool {
        self.name == other.name || self.identity_key() == other.identity_key()
    }

    /// Whether `name`, an identity some record keeps, is this source's, in the
    /// same letter case or another.
    // spec: STO-105
    pub fn is_named(&self, name: &str) -> bool {
        let key = self.identity_key();
        let repo = self.base_identity().len();
        name == self.name
            || (!self.is_local()
                && name.split_at_checked(repo).is_some_and(|(named, tail)| {
                    format!("{}{tail}", named.to_ascii_lowercase()) == key
                }))
    }

    /// Take the letter case of `host/owner/repo` from `name`, which is this
    /// source's ([`Self::is_named`]).
    // spec: STO-105
    pub fn respell(&mut self, name: &str) {
        let owner = self.host.len() + 1;
        let repo = owner + self.owner.len() + 1;
        let (Some(host), Some(owner), Some(repo)) = (
            name.get(..owner - 1),
            name.get(owner..repo - 1),
            name.get(repo..repo + self.repo.len()),
        ) else {
            return;
        };
        (self.host, self.owner, self.repo) = (host.into(), owner.into(), repo.into());
        self.refresh_name();
    }

    /// Recompute `name` from the source's parts (`host/owner/repo`, item_path,
    /// identity alias). Idempotent.
    pub fn refresh_name(&mut self) {
        self.name = self.compute_name();
    }

    /// Set the identity alias (STO-58) - the pre-clone `--namespace`/curated-`as`/
    /// marketplace-entry namespace - and update the identity `name`. The same
    /// value seeds the effective display prefix (`alias`); a later post-clone
    /// override (an accepted `[source].namespace` or a collision prompt) may change
    /// `alias` without touching identity. `Some("")` is the explicit no-prefix
    /// override: it adds no `@` suffix, so the identity is the bare
    /// `host/owner/repo` (equal to an unaliased meld).
    pub fn apply_alias(&mut self, alias: Option<String>) {
        self.as_alias = alias.clone();
        self.alias = alias;
        self.refresh_name();
    }

    /// Whether this source is read live from its working tree rather than a clone
    /// (CLI-27): a local source with no pin in effect. A pinned local source is
    /// cloned (a snapshot at the pin), so pinning still works. `mind` never deletes
    /// a linked source's directory (it is the user's working tree).
    pub fn is_linked(&self) -> bool {
        self.is_local() && self.pin == Pin::DefaultBranch
    }

    /// Where `mind` reads this source's content. A linked source is its working
    /// tree (`url` is the path); any other source (remote, or a pinned local) lives
    /// in the cloned sources tree.
    pub fn clone_dir(&self, paths: &Paths) -> PathBuf {
        if self.is_linked() {
            return PathBuf::from(&self.url);
        }
        // spec: STO-59 STO-70 -- see `clone_dir_leaf` for the full leaf
        // formula (repo, item_path, and identity alias each contribute).
        let leaf = clone_dir_leaf(
            &self.repo,
            self.item_path.as_deref(),
            self.as_alias.as_deref(),
        );
        // spec: HOME-6 -- under the source's own mind home.
        paths
            .home_of(&self.name)
            .join("sources")
            .join(&self.host)
            .join(&self.owner)
            .join(leaf)
    }

    /// A browser URL to compare two commits, for `mind upgrade` output.
    ///
    /// Emitted for https remotes that use the GitHub `/compare/<old>...<new>`
    /// URL shape (spec: CLI-176, CLI-188). This covers GitHub.com, GitHub
    /// Enterprise Server, and Gitea/Forgejo instances. SSH remotes and local
    /// paths return `None` because there is no web host to link to.
    ///
    /// Hosts whose hostname contains "gitlab" or "bitbucket" (case-insensitive)
    /// use a different compare URL shape and therefore also return `None`; those
    /// hosts previously received a GitHub-shaped link that would 404 (CLI-188).
    pub fn compare_url(&self, from: &str, to: &str) -> Option<String> {
        if !self.url.starts_with("https://") {
            return None;
        }
        // spec: CLI-188 - suppress for known non-GitHub URL shapes
        let host_lower = self.host.to_ascii_lowercase();
        if host_lower.contains("gitlab") || host_lower.contains("bitbucket") {
            return None;
        }
        Some(format!(
            "https://{}/{}/{}/compare/{from}...{to}",
            self.host, self.owner, self.repo
        ))
    }

    /// A browser URL to view the tree at a specific commit, for the hook
    /// consent disclosure (HOOK-24).
    ///
    /// Uses the same host guard as `compare_url` (spec: CLI-176, CLI-188):
    /// https remotes on GitHub-shaped hosts (not gitlab/bitbucket) return
    /// `https://<host>/<owner>/<repo>/tree/<commit>`. SSH remotes and local
    /// paths return `None` because there is no web host to link to.
    ///
    /// Hosts whose name contains "gitlab" or "bitbucket" (case-insensitive)
    /// also return `None` (CLI-188); those use a different URL shape.
    pub fn browse_url(&self, commit: &str) -> Option<String> {
        // spec: HOOK-24 - same host guard as compare_url (CLI-176, CLI-188)
        if !self.url.starts_with("https://") {
            return None;
        }
        let host_lower = self.host.to_ascii_lowercase();
        if host_lower.contains("gitlab") || host_lower.contains("bitbucket") {
            return None;
        }
        Some(format!(
            "https://{}/{}/{}/tree/{commit}",
            self.host, self.owner, self.repo
        ))
    }

    /// The SSH clone URL (`git@host:owner/repo`) for this source's identity.
    ///
    /// An https port is dropped: it is not the ssh one, and after `git@host:`
    /// a port would read as the start of the path.
    // spec: CLI-19
    pub fn ssh_url(&self) -> String {
        let host = match self.host.rsplit_once(':') {
            Some((h, port)) if !port.contains(']') => h,
            _ => &self.host,
        };
        format!("git@{host}:{}/{}", self.owner, self.repo)
    }

    /// Switch the clone URL to SSH when `prefer_ssh` is set and this is an http
    /// or https remote (not a local path). The new URL is persisted on the source,
    /// so later `sync`s reuse SSH too. A no-op for local paths and for URLs that
    /// are already SSH (an explicit `git@...` or `ssh://`).
    pub fn prefer_ssh(&mut self, prefer_ssh: bool) {
        // spec: DSC-66 (hardening) - rewrite both http:// and https:// remotes
        // to the SSH form; a plain http:// remote is just as likely to carry a
        // credential in the URL and deserves the same treatment.
        if prefer_ssh
            && self.host != "local"
            && (self.url.starts_with("https://") || self.url.starts_with("http://"))
        {
            self.url = self.ssh_url();
        }
    }

    /// The commit a hook of this source runs at, as its record keeps it: empty
    /// for a linked directory that has none. A null record means it never ran.
    // spec: HOOK-208
    pub fn run_commit(&self) -> &str {
        self.commit.as_deref().unwrap_or_default()
    }

    /// Read the empty commit a `sync` of an older `mind` recorded for a linked
    /// directory with none as the null it is.
    // spec: STO-107
    pub fn migrate_empty_commit(&mut self) {
        self.commit.take_if(|c| c.is_empty());
    }

    /// Fold a legacy `install_hook`/`install_hook_commit` pair (from an older
    /// sources.json) into `install_hooks`, then clear the legacy fields so they
    /// are not re-emitted. A no-op when there is no legacy hook or it is already
    /// represented. Idempotent.
    pub fn migrate_legacy_hook(&mut self) {
        if self.install_hooks.is_empty()
            && let Some(cmd) = self.install_hook.take()
            && !cmd.trim().is_empty()
        {
            let ran_at = self.install_hook_commit.take();
            // A legacy pair is always an install hook (the update event did not
            // exist when it was written), so it migrates as one (HOOK-124).
            self.install_hooks
                .push(RecordedSourceHook::install(cmd, ran_at));
        }
        // Clear legacy fields regardless so they stop being emitted.
        self.install_hook = None;
        self.install_hook_commit = None;
    }

    /// The recorded INSTALL hooks `upgrade` should re-offer (HOOK-55): those
    /// whose last-run commit is absent or differs from the source's current one
    /// AND that the source still stands behind.
    ///
    /// `declared` is the set of
    /// install-hook commands the clone CURRENTLY declares; a record outside it
    /// is not re-offered, so a command the source has stopped declaring (or one
    /// left behind by a manifest that no longer parses) is never replayed from
    /// local state alone under an `Event: install` disclosure. Two kinds of
    /// record have no declaration in the clone to match against and are kept
    /// regardless: a consumer `--install-hook` override (HOOK-56) and, while
    /// `keep_curated` holds, a curated `[[discover.sources.hooks]]` entry
    /// (DSC-61, HOOK-127). `keep_curated` is the DSC-60 gate: it is false once
    /// the source ships a `mind.toml` of its own, since curated values stop
    /// applying then.
    // spec: HOOK-55 HOOK-127
    pub fn pending_install_hooks(
        &self,
        declared: &[String],
        keep_curated: bool,
    ) -> Vec<&RecordedSourceHook> {
        self.install_hooks
            .iter()
            .filter(|h| h.event() == RecordedEvent::Install)
            .filter(|h| match h.origin {
                Some(HookOrigin::Override) => true,
                Some(HookOrigin::Curated) => keep_curated,
                None => declared.iter().any(|d| d == &h.command),
            })
            .filter(|h| h.pending(self.run_commit()))
            .collect()
    }

    /// Drop the records of the curated hooks (HOOK-127, HOOK-190) that `declared`
    /// does not hold for, and return their commands.
    // spec: CUR-16
    pub fn keep_curated_hooks(
        &mut self,
        declared: impl Fn(&str, crate::discovery::mindfile::HookEvent) -> bool,
    ) -> Vec<String> {
        use crate::discovery::mindfile::HookEvent;
        let mut dropped = Vec::new();
        let mut keep = |origin: Option<HookOrigin>, command: &str, event: HookEvent| {
            let keep = origin != Some(HookOrigin::Curated) || declared(command, event);
            if !keep && !dropped.iter().any(|d| d == command) {
                dropped.push(command.to_string());
            }
            keep
        };
        self.install_hooks.retain(|r| {
            let event = match r.event() {
                RecordedEvent::Install => HookEvent::Install,
                RecordedEvent::Update => HookEvent::Update,
            };
            keep(r.origin, &r.command, event)
        });
        self.items_hooks
            .retain(|r| keep(r.origin, &r.command, HookEvent::Items));
        dropped
    }

    /// The consumer `meld --install-hook` command recorded on this source
    /// (HOOK-56), if any. It overrides the source's declared install AND update
    /// hooks at every later `upgrade`, so it is read back from the record
    /// rather than from the clone.
    // spec: HOOK-56
    pub fn override_command(&self) -> Option<&str> {
        self.install_hooks
            .iter()
            .find(|h| h.origin == Some(HookOrigin::Override))
            .map(|h| h.command.as_str())
    }

    /// Re-run the same validation `parse_spec` applies at construction time
    /// against this (already persisted) source's `host`/`owner`/`repo`,
    /// `as_alias`, `plugin_path`, and pin ref value (STO-68). `sources.json` can
    /// carry an entry written by an older binary that predates a tightened rule (e.g.
    /// 0.21.0's `parse_spec` accepted `repo: ".."`), so `Registry::load` calls
    /// this on every entry rather than trusting the file blindly. On failure,
    /// returns the offending part's label alongside the underlying error's
    /// message (not the error itself: `MindError` is large, and the caller
    /// only ever formats this into a warning string), so the caller can drop
    /// the entry and warn naming exactly which part was unsafe.
    fn revalidate(&self) -> std::result::Result<(), (&'static str, String)> {
        // spec: STO-68 -- same per-part rules `make_source` applies (CLI-204).
        validate_identity_part(&self.name, "host", &self.host, true, true)
            .map_err(|e| ("host", e.to_string()))?;
        validate_identity_part(&self.name, "owner", &self.owner, false, true)
            .map_err(|e| ("owner", e.to_string()))?;
        validate_identity_part(&self.name, "repo", &self.repo, true, true)
            .map_err(|e| ("repo", e.to_string()))?;
        if let Some(alias) = &self.as_alias {
            crate::namespace::validate_prefix(alias).map_err(|e| ("as_alias", e.to_string()))?;
        }
        if let Some(path) = &self.plugin_path
            && !crate::discovery::plugin_manifest::is_safe_manifest_path(path)
        {
            return Err((
                "plugin_path",
                format!("{path:?} is not a path inside the repo"),
            ));
        }
        let pin_value = match &self.pin {
            Pin::DefaultBranch => None,
            Pin::FollowBranch(v) | Pin::Tag(v) | Pin::Ref(v) => Some(v.as_str()),
            Pin::Version(v) => {
                // The range must still parse, and the recorded tag is checked
                // out by name, so it gets the ref rules.
                if v.parsed_range().is_none() {
                    return Err(("pin", format!("invalid version range {:?}", v.range)));
                }
                v.tag.as_deref()
            }
        };
        if let Some(v) = pin_value {
            crate::git::validate_ref_value(v).map_err(|e| ("pin", e.to_string()))?;
        }
        Ok(())
    }
}

/// The clone-dir leaf under `sources/<host>/<owner>/` (STO-11, STO-59, STO-70).
///
/// Mirrors the full instance identity, `repo#<item_path>@<alias>`, so that
/// every distinct identity gets its own leaf and therefore its own
/// independent checkout:
/// - `repo`                          -- no item_path, no alias (STO-11).
/// - `repo@<alias>`                  -- alias only (STO-59).
/// - `repo#<enc>`                    -- item_path only (STO-70).
/// - `repo#<enc>@<alias>`            -- both (STO-70).
///
/// `<enc>` is `item_path` with `%` percent-encoded to `%25` and then `/` to
/// `%2F` (`encode_item_path_segment`): injective, human-readable, and
/// filesystem-safe (an item path can never contain `@`, `#`, `..`, or NUL,
/// LNK-10/LNK-16, so those need no escaping). If the encoded leaf would
/// exceed 120 bytes, the encoded segment is replaced with the 16-hex FNV of
/// `item_path` (`crate::hash::hash_str`) instead, keeping the leaf short
/// while still being deterministic per `item_path`.
fn clone_dir_leaf(repo: &str, item_path: Option<&str>, alias: Option<&str>) -> String {
    let alias_suffix = match alias {
        Some(a) if !a.is_empty() => format!("@{a}"),
        _ => String::new(),
    };
    let Some(item_path) = item_path else {
        return format!("{repo}{alias_suffix}");
    };
    let encoded = encode_item_path_segment(item_path);
    let leaf = format!("{repo}#{encoded}{alias_suffix}");
    if leaf.len() > 120 {
        let hashed = crate::hash::hash_str(item_path);
        format!("{repo}#{hashed}{alias_suffix}")
    } else {
        leaf
    }
}

/// Percent-encode `%` (as `%25`) then `/` (as `%2F`) in an item path, for
/// embedding it as a single filesystem-safe path component (STO-70). `%`
/// must be encoded first so a literal `%2F` already present in the input
/// (impossible today since `/` itself is not escaped elsewhere, but kept for
/// robustness) does not get double-decoded.
fn encode_item_path_segment(item_path: &str) -> String {
    item_path.replace('%', "%25").replace('/', "%2F")
}

/// Revalidate every source (STO-68), dropping (never hard-erroring) any entry
/// that fails and reporting each drop through `warn` once, with a message
/// naming `sources.json`, the entry's name, and the offending part. Pure and
/// independently testable; [`Registry::load`] wires `warn` to a stderr
/// `eprintln!`. Dropping rather than failing the whole load matters: an entry
/// that was valid under an older, looser `parse_spec` must not brick every
/// `mind` verb for a user who happens to be carrying it -- the drop is
/// persisted the next time `Registry::save` runs.
fn revalidate_sources(sources: Vec<Source>, mut warn: impl FnMut(&str)) -> Vec<Source> {
    sources
        .into_iter()
        .filter_map(|src| match src.revalidate() {
            Ok(()) => Some(src),
            Err((part, e)) => {
                warn(&format!(
                    "warning: sources.json: dropping source '{}': its {part} part failed \
                     validation ({})",
                    crate::sanitize::strip_ansi(&src.name),
                    crate::sanitize::strip_ansi(&e)
                ));
                None
            }
        })
        .collect()
}

#[cfg(test)]
mod tests;
