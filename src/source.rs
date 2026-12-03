//! Melded sources: the GitHub (or arbitrary git) repos `mind` pulls items from.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{MindError, Result};
use crate::paths::Paths;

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
    pub fn pending(&self, current: Option<&str>) -> bool {
        self.ran_at.is_none() || self.ran_at.as_deref() != current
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
    /// item names). Set from `meld --as`, a curated entry's `as`/`namespace`, a
    /// marketplace entry name, an accepted `[source].prefix`, or a collision
    /// prompt. Overrides the repo's own `[source].prefix`. Persisted (never
    /// changed by `sync`). This is NOT the source's identity; see `as_alias`.
    #[serde(default)]
    pub alias: Option<String>,
    /// The identity alias (STO-58): the namespace declared BEFORE the clone -
    /// the consumer `--as`, a curated `[discover].sources` `as`/`namespace`, or a
    /// marketplace entry name. It is the part of the alias that discriminates one
    /// source instance of a repo from another, so it (not the display `alias`)
    /// feeds the `@<alias>` identity suffix (STO-58) and the per-instance clone
    /// path (STO-59). `None` for a bare meld, and for a source whose only prefix
    /// is an accepted `[source].prefix` or a collision-resolved prefix (those are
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

    /// Recompute `name` from the source's parts (`host/owner/repo`, item_path,
    /// identity alias). Idempotent.
    pub fn refresh_name(&mut self) {
        self.name = self.compute_name();
    }

    /// Set the identity alias (STO-58) - the pre-clone `--as`/curated-`as`/
    /// marketplace-entry namespace - and update the identity `name`. The same
    /// value seeds the effective display prefix (`alias`); a later post-clone
    /// override (an accepted `[source].prefix` or a collision prompt) may change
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
    pub fn ssh_url(&self) -> String {
        format!("git@{}:{}/{}", self.host, self.owner, self.repo)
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
    /// whose last-run commit is absent or differs from `current` AND that the
    /// source still stands behind.
    ///
    /// `current` is the source's current commit. `declared` is the set of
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
        current: Option<&str>,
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
            .filter(|h| h.pending(current))
            .collect()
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
    /// `as_alias`, and pin ref value (STO-68). `sources.json` can carry an
    /// entry written by an older binary that predates a tightened rule (e.g.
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
                     validation ({e})",
                    src.name
                ));
                None
            }
        })
        .collect()
}

/// Parse a user-supplied repo spec into a [`Source`] (without touching disk).
///
/// Accepts:
/// - `owner/repo`                       -> github.com
/// - `github:owner/repo`                -> github.com
/// - `https://github.com/owner/repo`    -> as given
/// - `git@github.com:owner/repo.git`    -> ssh form
///
/// Prints the CLI-215 shadowing-directory note when the bare `owner/repo` form
/// also names a directory here. A caller that has ALREADY decided which reading
/// it is taking (and says so itself) must use [`parse_spec_quiet`] instead, so
/// the user is not told to use `./x` immediately before being told that `./x`
/// is exactly what was used (CLI-216).
pub fn parse_spec(spec: &str) -> Result<Source> {
    parse_spec_inner(spec, true)
}

/// [`parse_spec`] without the CLI-215 note: the same parse, no output.
///
/// For callers that parse a spec to ANSWER a question rather than to act on it
/// (`review`'s CLI-214 shadow note, which reports the reading it already took;
/// the DSC-93 nested-entry check, which only classifies an entry). The note is
/// about which reading a *clone* is about to take, so emitting it from these
/// sites is at best noise and at worst a contradiction (CLI-216).
/// spec: CLI-216
pub(crate) fn parse_spec_quiet(spec: &str) -> Result<Source> {
    parse_spec_inner(spec, false)
}

/// The shared parser. `note` enables the CLI-215 advisory on the bare
/// `owner/repo` branch; nothing else differs between the two entry points.
fn parse_spec_inner(spec: &str, note: bool) -> Result<Source> {
    let spec = spec.trim();
    let invalid = || MindError::InvalidRepoSpec {
        spec: spec.to_string(),
    };

    // Local path or file:// URL — meld a repo straight off disk (handy for
    // developing a source locally, and what the test harness uses). The owner is
    // the path's parent directory, so local repos sharing a basename stay
    // distinct (e.g. `/a/agents` -> `a/agents`, `/b/agents` -> `b/agents`).
    let local = spec.strip_prefix("file://");
    if local.is_some() || spec.starts_with('/') || spec.starts_with("./") || spec.starts_with("../")
    {
        let path = local.unwrap_or(spec);
        // Item link on a local repo (LNK-1): only the explicit `file://` form
        // is checked for a tree/blob marker, so a bare path that happens to
        // contain such a directory name stays a plain repo spec.
        if local.is_some()
            && let Some((repo_part, marker, rest)) = split_link_marker(path)
        {
            let (pin, item_path) = parse_link_tail(spec, marker, rest)?;
            // spec: STO-72 -- absolutize BEFORE identity derivation, so a
            // relative local repo path resolves against the real cwd instead of
            // `.`/`..` landing in the owner segment (which produced the wrong
            // `local/local/<repo>` identity for a spec like `./foo`) and so the
            // recorded `url` still resolves after a later `cd`.
            let abs_repo_part = absolutize(repo_part);
            let mut comps = abs_repo_part.trim_end_matches('/').rsplit('/');
            let repo_raw = comps.next().filter(|s| !s.is_empty()).ok_or_else(invalid)?;
            let repo = repo_raw.strip_suffix(".git").unwrap_or(repo_raw);
            let owner = comps
                .next()
                .filter(|s| !s.is_empty() && *s != "." && *s != "..")
                .unwrap_or("local");
            let mut source = make_source(spec, "local", owner, repo, abs_repo_part.clone())?;
            // spec: LNK-4 -- extended identity; the pin makes this a cloned
            // snapshot (never a linked working tree), so lifecycle matches a
            // remote link instance.
            source.name = format!("{}#{item_path}", source.name);
            source.item_path = Some(item_path);
            source.pin = pin;
            return Ok(source);
        }
        // spec: STO-72 -- same absolutization for the bare local-path branch.
        let abs_path = absolutize(path);
        let mut comps = abs_path.trim_end_matches('/').rsplit('/');
        let repo_raw = comps.next().filter(|s| !s.is_empty()).ok_or_else(invalid)?;
        let repo = repo_raw.strip_suffix(".git").unwrap_or(repo_raw);
        let owner = comps
            .next()
            .filter(|s| !s.is_empty() && *s != "." && *s != "..")
            .unwrap_or("local");
        return make_source(spec, "local", owner, repo, abs_path.clone());
    }

    // SSH form: git@host:owner/repo(.git)
    if let Some(rest) = spec.strip_prefix("git@") {
        let (host, path) = rest.split_once(':').ok_or_else(invalid)?;
        let (owner, repo) = split_owner_repo(path).ok_or_else(invalid)?;
        return make_source(spec, host, &owner, &repo, spec.to_string());
    }

    // URL form: scheme://authority/owner/repo(.git)
    if let Some((scheme, rest)) = spec.split_once("://") {
        // spec: CLI-265 -- only git's built-in network transports. Anything
        // else before `://` (`ext::sh -c ...`, `<helper>::...`) would make
        // `git clone` run a remote helper with a spec-controlled address.
        const SCHEMES: [&str; 6] = ["https", "http", "ssh", "git", "git+ssh", "ssh+git"];
        if !SCHEMES.iter().any(|s| s.eq_ignore_ascii_case(scheme)) {
            return Err(MindError::UnsupportedRepoScheme {
                spec: spec.to_string(),
                scheme: scheme.to_string(),
            });
        }
        let (authority, path) = rest.split_once('/').ok_or_else(invalid)?;
        // spec: STO-67 -- an `ssh://` authority may carry a userinfo prefix
        // (`user@host`, e.g. `ssh://git@github.com/...`). Split on the LAST
        // `@` so the identity `host` is separated from the userinfo, while
        // `url` keeps the FULL authority (userinfo included) so `git clone`
        // still authenticates. Any other scheme refuses an embedded
        // credential outright: it would otherwise be persisted verbatim into
        // sources.json and echoed back by `dump`.
        let (userinfo, host) = match authority.rsplit_once('@') {
            Some((info, h)) => (Some(info), h),
            None => (None, authority),
        };
        if let Some(info) = userinfo {
            if scheme != "ssh" {
                return Err(MindError::UnsafeRepoSpec {
                    spec: spec.to_string(),
                    part: "host",
                    value: authority.to_string(),
                    reason: "embeds a credential (userinfo before '@'); a credential must not \
                             be persisted into sources.json or echoed back by dump",
                });
            }
            if info.is_empty() || info.contains(|c: char| c.is_control()) {
                return Err(MindError::UnsafeRepoSpec {
                    spec: spec.to_string(),
                    part: "host",
                    value: authority.to_string(),
                    reason: "the ssh userinfo is empty or contains a control character",
                });
            }
        }
        // Item link (LNK-1): a deep URL with a tree/blob segment naming one
        // skill inside the repo. Checked before the plain owner/repo shape,
        // which rejects any extra path segments.
        if let Some(source) = parse_item_link(spec, scheme, host, authority, path)? {
            return Ok(source);
        }
        let (owner, repo) = split_owner_repo(path).ok_or_else(invalid)?;
        let url = format!("{scheme}://{authority}/{owner}/{}", url_repo(&repo));
        return make_source(spec, host, &owner, &repo, url);
    }

    // github: prefix shorthand
    let bare = spec.strip_prefix("github:").unwrap_or(spec);
    let (owner, repo) = split_owner_repo(bare).ok_or_else(invalid)?;
    // spec: CLI-215 -- warn BEFORE any clone when this owner/repo-shaped spec
    // also names an existing directory relative to the cwd. A two-segment
    // relative path like `skills/greet` is easy to type meaning "the directory
    // right here"; without this note the first sign of the misreading is a
    // surprise network clone. This does not change which reading `parse_spec`
    // takes here (still the remote spec, always) -- it only names the
    // ambiguity and the `./` form that means the directory instead.
    if note
        && let Ok(cwd) = std::env::current_dir()
        && local_dir_shadow(&cwd, bare)
    {
        eprintln!(
            "note: '{bare}' is also a directory here; to meld/review it as a local path instead \
             of a remote repo, use './{bare}'"
        );
    }
    let url = format!("https://github.com/{owner}/{}", url_repo(&repo));
    make_source(spec, "github.com", &owner, &repo, url)
}

/// Resolve a local-path repo spec to an absolute path before it is persisted
/// (STO-72): join the current working directory when `path` is relative, then
/// resolve `.`/`..` components LEXICALLY -- no `canonicalize`, no disk access
/// beyond reading the cwd, so `parse_spec` stays stat-free and still works for
/// a path that does not exist yet. Without this, a relative spec like `./foo`
/// derived its owner from the literal string (`.` filtered out, falling back
/// to the `local` placeholder), producing the wrong `local/local/foo`
/// identity; and after a later `cd`, the same relative string recorded in
/// `Source::url` no longer resolves to the melded directory at all (U40).
fn absolutize(path: &str) -> String {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    absolutize_against(&cwd, path)
}

/// Whether `spec` is the RELATIVE local-path form of a repo spec (`./rel/path`
/// or `../rel/path`), as opposed to an already-absolute local path or a remote
/// spec. Used by `mindfile::MindToml::load` (DSC-92) to find a curated
/// `[discover].sources` entry's `source` that needs rewriting against the
/// mind.toml's own directory rather than the consumer's cwd.
pub(crate) fn is_relative_local_spec(spec: &str) -> bool {
    spec.starts_with("./") || spec.starts_with("../")
}

/// Pure half of [`absolutize`]: join `path` onto `base` unless it is already
/// absolute, then resolve `.`/`..` components lexically. Independently
/// testable against an explicit directory, with no cwd dependency. `pub(crate)`
/// so `mindfile::MindToml::load` can resolve a nested `[discover].sources`
/// entry's relative local path against the mind.toml's own directory (DSC-92),
/// not the consumer's cwd.
pub(crate) fn absolutize_against(base: &Path, path: &str) -> String {
    let p = Path::new(path);
    let joined = if p.is_absolute() {
        p.to_path_buf()
    } else {
        base.join(p)
    };
    lexically_normalize(&joined)
}

/// Resolve `.`/`..` path components without touching the filesystem (no
/// `canonicalize`, no symlink resolution, no existence check): a `..` with
/// nothing to cancel (past the root, or at the very start of a relative path)
/// is kept as-is since there is nothing lexically available to pop.
fn lexically_normalize(path: &Path) -> String {
    use std::path::Component;
    let mut out: Vec<Component> = Vec::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => match out.last() {
                Some(Component::Normal(_)) => {
                    out.pop();
                }
                _ => out.push(comp),
            },
            other => out.push(other),
        }
    }
    let mut result = PathBuf::new();
    for c in &out {
        result.push(c);
    }
    if result.as_os_str().is_empty() {
        result.push(".");
    }
    result.to_string_lossy().into_owned()
}

/// Whether `spec` resolves to an existing directory when joined onto `base`
/// (unless `spec` is already absolute). The shared local-directory detection
/// behind `review`'s CLI-214 local-path preference and `parse_spec`'s CLI-215
/// shadow note. Pure: no cwd read, no network, so callers' logic is
/// independently testable against an explicit temp directory.
pub(crate) fn resolve_local_dir(base: &Path, spec: &str) -> Option<PathBuf> {
    let p = Path::new(spec);
    let joined = if p.is_absolute() {
        p.to_path_buf()
    } else {
        base.join(p)
    };
    joined.is_dir().then_some(joined)
}

/// Whether `spec` shadows an existing directory relative to `base` (CLI-215).
pub(crate) fn local_dir_shadow(base: &Path, spec: &str) -> bool {
    resolve_local_dir(base, spec).is_some()
}

/// Migrate a local source's relative `url` to an absolute form (STO-73), once
/// the process cwd is known: a source melded before STO-72 (or a hand-edited
/// registry) may still carry a literal relative path. Only rewritten when the
/// absolutized path resolves to an EXISTING directory right now: if it does
/// not, the path is left exactly as recorded, so the "linked source is gone"
/// finding (CLI-212/CLI-213) names what the user actually typed rather than a
/// confusing absolutized guess. Only `url` is rewritten, never `name`:
/// identity is the manifest's back-reference key, and renaming it would orphan
/// every installed item. Returns whether a rewrite happened.
fn migrate_relative_local_url(base: &Path, src: &mut Source) -> bool {
    if !src.is_local() || Path::new(&src.url).is_absolute() {
        return false;
    }
    let abs = absolutize_against(base, &src.url);
    if Path::new(&abs).is_dir() {
        src.url = abs;
        true
    } else {
        false
    }
}

/// Split a spec's path at the first tree/blob marker (LNK-1). Returns
/// `(before, "tree"|"blob", after)`; the GitLab `/-/tree/` and `/-/blob/`
/// forms match at a smaller index than their embedded short forms, so the
/// earliest match is always the right one.
fn split_link_marker(s: &str) -> Option<(&str, &'static str, &str)> {
    const MARKERS: [(&str, &str); 4] = [
        ("/-/tree/", "tree"),
        ("/-/blob/", "blob"),
        ("/tree/", "tree"),
        ("/blob/", "blob"),
    ];
    MARKERS
        .iter()
        .filter_map(|(pat, kind)| s.find(pat).map(|idx| (idx, pat.len(), *kind)))
        .min_by_key(|&(idx, _, _)| idx)
        .map(|(idx, len, kind)| (&s[..idx], kind, &s[idx + len..]))
}

/// Parse the `<ref>/<path>` tail after a tree/blob marker (LNK-1, LNK-3,
/// LNK-10): the pin from the single ref segment and the validated skill
/// directory path.
///
/// A marker (`tree`/`blob`) was already found in `spec` by the caller, so any
/// failure here is an attempted item link that did not parse, not a plain
/// repo spec: every error is [`MindError::BadItemLink`] (LNK-14), never
/// [`MindError::InvalidRepoSpec`].
fn parse_link_tail(spec: &str, marker: &str, rest: &str) -> Result<(Pin, String)> {
    let bad = |reason: &str| MindError::BadItemLink {
        url: spec.to_string(),
        reason: reason.to_string(),
    };
    // spec: LNK-3 -- the ref is the single segment after tree/blob.
    let mut segs = rest.trim_matches('/').split('/');
    let r = segs
        .next()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| bad("missing a ref (branch, tag, or commit) after tree/blob"))?;
    // spec: LNK-1 LNK-20 -- a path ending in /SKILL.md names the skill directory
    // that is its parent; any other `.md` path names that single file (an
    // agent, rule, or command); any other path names a skill directory. A blob
    // link must end in `.md`: a forge blob URL names a file.
    // spec: LNK-17 -- drop `.` segments before the path becomes identity, so a
    // `./`-variant URL dedups to the plain form's instance instead of
    // registering a second one for the same on-disk item.
    let mut parts: Vec<&str> = segs.filter(|p| *p != ".").collect();
    let last_is_md = parts.last().is_some_and(|p| p.ends_with(".md"));
    if parts.last() == Some(&"SKILL.md") {
        parts.pop();
    } else if marker == "blob" && !last_is_md {
        return Err(bad(
            "a blob link must name a `.md` file (an item file, or a skill's SKILL.md)",
        ));
    }
    if parts.is_empty() || parts.iter().any(|p| p.is_empty()) {
        return Err(bad("missing the item path after the ref"));
    }
    let item_path = parts.join("/");
    // spec: LNK-10 -- safe relative path and a valid git ref value, rejected
    // before any clone.
    if !crate::discovery::plugin_manifest::is_safe_manifest_path(&item_path) {
        return Err(bad("the item path is not a safe repo-relative path"));
    }
    // spec: LNK-16 -- the same collision STO-64 closes for `repo`, one segment
    // over. A link instance's identity is `host/owner/repo#<item_path>`, and an
    // identity alias appends `@<alias>` to the whole thing, so an unaliased link
    // to `skills/foo@bar` and an `@bar`-aliased link to `skills/foo` would
    // compute the same identity. `#` would likewise produce a second marker.
    if item_path.contains(['@', '#']) {
        return Err(bad(
            "the item path may not contain '@' or '#'; they are identity markers",
        ));
    }
    if crate::git::validate_ref_value(r).is_err() {
        return Err(bad("the ref is not a valid git ref"));
    }
    // spec: LNK-3 -- a 40-hex ref pins the commit; anything else follows that
    // branch. Lifted into the standard pin resolution by meld.
    let pin = if r.len() == 40 && r.bytes().all(|b| b.is_ascii_hexdigit()) {
        Pin::Ref(r.to_string())
    } else {
        Pin::FollowBranch(r.to_string())
    };
    Ok((pin, item_path))
}

/// Parse the path part of a forge URL as an item link (LNK-1..4):
/// `owner/repo/tree/<ref>/<path>`, `owner/repo/blob/<ref>/<path>/SKILL.md`,
/// and the GitLab `owner/repo/-/tree|blob/...` variants. Returns `Ok(None)`
/// when the path carries no tree/blob marker (a plain repo URL); a marker that
/// does not complete to a valid link is `BadItemLink` (LNK-2, LNK-14). The
/// owner/repo split before the marker is a malformed repo spec regardless of
/// the marker, so it stays `InvalidRepoSpec`.
///
/// `host` is the identity host (userinfo already stripped, STO-67); `authority`
/// is the full authority (userinfo included, e.g. `git@host`) used to build
/// `url` so an ssh link clone still authenticates.
fn parse_item_link(
    spec: &str,
    scheme: &str,
    host: &str,
    authority: &str,
    path: &str,
) -> Result<Option<Source>> {
    // spec: LNK-1 -- strip a query string / fragment pasted from a browser.
    let path = path.split(['?', '#']).next().unwrap_or(path);
    let Some((repo_part, marker, rest)) = split_link_marker(path) else {
        return Ok(None);
    };
    let invalid = || MindError::InvalidRepoSpec {
        spec: spec.to_string(),
    };
    let (owner, repo) = split_owner_repo(repo_part).ok_or_else(invalid)?;
    let (pin, item_path) = parse_link_tail(spec, marker, rest)?;
    let url = format!("{scheme}://{authority}/{owner}/{}", url_repo(&repo));
    let mut source = make_source(spec, host, &owner, &repo, url)?;
    // spec: LNK-4 -- the extended identity keeps instances from the same repo
    // (and a plain meld of it) distinct; the clone path follows the name.
    source.name = format!("{}#{item_path}", source.name);
    source.item_path = Some(item_path);
    source.pin = pin;
    Ok(Some(source))
}

/// The last url segment for `repo`. Every spec form strips one trailing
/// `.git`, so a repo whose own name ends in `.git` keeps an extra one, and
/// the url parses back to the same repo.
fn url_repo(repo: &str) -> String {
    if repo.ends_with(".git") {
        format!("{repo}.git")
    } else {
        repo.to_string()
    }
}

fn split_owner_repo(path: &str) -> Option<(String, String)> {
    let path = path.trim_matches('/');
    let (owner, repo) = path.split_once('/')?;
    let repo = repo.strip_suffix(".git").unwrap_or(repo);
    if owner.is_empty() || repo.is_empty() || repo.contains('/') {
        return None;
    }
    Some((owner.to_string(), repo.to_string()))
}

/// Reject a `host`, `owner`, or `repo` part that is not a single safe path
/// component (spec: CLI-204, STO-64).
///
/// These three parts are load-bearing twice over: they are joined with `/` to
/// form the source identity (STO-13), which managed policy matches segment by
/// segment (POL-10, POL-67), and they are joined as directory components to
/// form the clone path (STO-11), which is deleted and re-cloned by `meld`. A
/// part containing `/` would silently add identity segments and path
/// components; `.`/`..` would escape the sources tree; a control character
/// would corrupt any output that echoes the identity. None of these can occur
/// in a real forge identity, and the ssh branch of [`parse_spec`] splits only
/// on the first `:`, so without this check `git@evil/host@x:o/r` parses with a
/// `host` of `evil/host@x`.
///
/// `@`/`#` legality is per-part, not a blanket rule (STO-64):
/// - `host`: both rejected. Neither can legitimately occur in a real forge
///   host, and `@` is what makes the ssh form ambiguous.
/// - `owner`: `#` rejected, `@` allowed. A local path may legitimately carry
///   `@` (`/src/proj@v2/agents`), and it collides with nothing: the `@<alias>`
///   identity suffix (STO-58) only ever appends to `repo`. `#` would land
///   before the repo segment and confuse `#`-splitting in item refs
///   (`resolve.rs::parse_item_ref`) and hook targets (`CLI-194`).
/// - `repo`: both rejected. `@<alias>` (STO-58/STO-59) and the item-link
///   `#<path>` marker both append directly to `repo` in both the identity and
///   the clone-dir leaf, so a `repo` containing either character can collide
///   with a distinct, unrelated source's identity and clone path (STO-64).
fn validate_identity_part(
    spec: &str,
    part: &'static str,
    value: &str,
    reject_at: bool,
    reject_hash: bool,
) -> Result<()> {
    let bad = |reason: &'static str| MindError::UnsafeRepoSpec {
        spec: spec.to_string(),
        part,
        value: value.to_string(),
        reason,
    };
    if value.is_empty() {
        return Err(bad("is empty"));
    }
    if value == "." || value == ".." {
        return Err(bad("is a relative path component"));
    }
    if value.contains('/') || value.contains('\\') {
        return Err(bad("contains a path separator"));
    }
    if value.contains(|c: char| c.is_control()) {
        return Err(bad("contains a control character"));
    }
    if reject_at && reject_hash && value.contains(['@', '#']) {
        return Err(bad("contains '@' or '#'"));
    }
    if reject_at && value.contains('@') {
        return Err(bad("contains '@'"));
    }
    if reject_hash && value.contains('#') {
        return Err(bad("contains '#'"));
    }
    Ok(())
}

/// True when `host` is a hostname with an optional `:<port>`, or a bracketed
/// IPv6 address with an optional `:<port>` (CLI-267).
fn is_network_host(host: &str) -> bool {
    let port_ok =
        |p: Option<&str>| p.is_none_or(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    if let Some(rest) = host.strip_prefix('[') {
        let Some((ip, after)) = rest.split_once(']') else {
            return false;
        };
        let port = match after {
            "" => None,
            a => match a.strip_prefix(':') {
                Some(p) => Some(p),
                None => return false,
            },
        };
        return !ip.is_empty()
            && ip
                .bytes()
                .all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.')
            && port_ok(port);
    }
    let (name, port) = match host.split_once(':') {
        Some((n, p)) => (n, Some(p)),
        None => (host, None),
    };
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
        && port_ok(port)
}

fn make_source(spec: &str, host: &str, owner: &str, repo: &str, url: String) -> Result<Source> {
    // spec: CLI-204 STO-64 -- validate before constructing, so no Source with
    // an unsafe identity part is ever built, persisted, or used as a clone
    // path.
    validate_identity_part(spec, "host", host, true, true)?;
    validate_identity_part(spec, "owner", owner, false, true)?;
    validate_identity_part(spec, "repo", repo, true, true)?;
    // spec: CLI-267 -- a network spec's identity must read the way git reads
    // the URL: no query smuggled into the host, owner, or repo.
    if host != "local" {
        if !is_network_host(host) {
            return Err(MindError::UnsafeRepoSpec {
                spec: spec.to_string(),
                part: "host",
                value: host.to_string(),
                reason: "is not a hostname (letters, digits, '.', '-', '_', an optional \
                         ':<port>', or a bracketed IPv6 address)",
            });
        }
        for (part, value) in [("owner", owner), ("repo", repo)] {
            if value.contains('?') {
                return Err(MindError::UnsafeRepoSpec {
                    spec: spec.to_string(),
                    part,
                    value: value.to_string(),
                    reason: "contains '?' (git would read the rest of the URL as a query)",
                });
            }
        }
    }
    Ok(Source {
        // Identity is `host/owner/repo` (matching the clone path), so repos that
        // share a basename or even an owner/repo across hosts stay distinct.
        name: format!("{host}/{owner}/{repo}"),
        url,
        host: host.to_string(),
        owner: owner.to_string(),
        repo: repo.to_string(),
        commit: None,
        description: None,
        alias: None,
        as_alias: None,
        pin: Pin::default(),
        roots: None,
        flat_skills: false,
        full_history: false,
        add_roots: None,
        item_path: None,
        item_kind: None,
        curated_by: None,
        origin: None,
        plugin_version: None,
        install_hooks: Vec::new(),
        items_hooks: Vec::new(),
        install_hook: None,
        install_hook_commit: None,
        profiles: None,
        profile_snapshot: None,
        whole_snapshot: None,
        auto_update: None,
        lobe: None,
        chosen_home: false,
    })
}

/// The persisted registry of melded sources.
///
/// Schema version is checked during `load` via a private wrapper type (STO-50):
/// the public struct is unchanged so `commands/` struct literals continue to
/// compile. `save` always writes `"version": 1`.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Registry {
    #[serde(default)]
    pub sources: Vec<Source>,
}

/// The `(name, entry)` pairs of a `sources.json` body, verbatim. An absent or
/// unreadable body has none.
fn raw_entries(bytes: Option<&[u8]>) -> Vec<(String, serde_json::Value)> {
    let Some(serde_json::Value::Object(mut root)) =
        bytes.and_then(|b| serde_json::from_slice(b).ok())
    else {
        return Vec::new();
    };
    let Some(serde_json::Value::Array(sources)) = root.remove("sources") else {
        return Vec::new();
    };
    sources
        .into_iter()
        .filter_map(|s| Some((s.get("name")?.as_str()?.to_string(), s)))
        .collect()
}

/// Private serde wrapper for schema-version detection (STO-50).
#[derive(Deserialize)]
struct RegistryWithVersion {
    #[serde(default = "default_version")]
    version: u32,
    #[serde(default)]
    sources: Vec<Source>,
}

/// The maximum schema version this binary can read.
const REGISTRY_VERSION: u32 = 1;

fn default_version() -> u32 {
    1
}

impl Registry {
    /// Load the registry, returning an empty one if the file does not exist.
    ///
    /// Checks the schema version (STO-50), migrates any legacy
    /// `install_hook`/`install_hook_commit` pairs into `install_hooks`
    /// transparently on load (HOOK-55), and revalidates every entry's
    /// identity/prefix/pin fields, dropping (and warning about) any that fail
    /// under the current, possibly-tightened rules (STO-68).
    pub fn load(paths: &Paths) -> Result<Self> {
        // spec: HOME-3 HOME-6 -- the registry is the union of every allowed
        // home's `sources.json`, the default home first. Each source remembers
        // the home it was read from, so a save writes it back there.
        let mut reg = Self::load_file(&paths.sources_file())?;
        for src in &reg.sources {
            paths.set_source_home(&src.name, None);
        }
        for home in paths.extra_homes() {
            let extra = Self::load_file(&home.join("sources.json"))?;
            for src in extra.sources {
                if let Some(first) = reg.find(&src.name) {
                    let first_home = paths.home_of(&first.name);
                    crate::render::scan_warn(format!(
                        "warning: source '{}' is melded in both {} and {}; using the one in {}",
                        crate::sanitize::strip_ansi(&src.name),
                        first_home.display(),
                        home.display(),
                        first_home.display()
                    ));
                    continue;
                }
                paths.set_source_home(&src.name, Some(&home));
                reg.sources.push(src);
            }
        }
        // spec: LOBE-1 -- where each source's `lobe` is read from when no scan
        // in this run has recorded it.
        // spec: LOBE-7 -- the consumer lobes are exactly the registry's (a
        // `--lobe` in progress lives in its own scope until recorded).
        paths.clear_consumer_lobes();
        for src in &reg.sources {
            paths.set_source_clone(&src.name, &src.clone_dir(paths));
            paths.set_consumer_lobe(&src.name, src.lobe.as_deref());
        }
        Ok(reg)
    }

    fn load_file(file: &Path) -> Result<Self> {
        let file = file.to_path_buf();
        match std::fs::read(&file) {
            Ok(bytes) => {
                let raw: RegistryWithVersion = serde_json::from_slice(&bytes)
                    .map_err(|e| MindError::json("sources.json", e))?;
                // spec: STO-50 STO-51
                if raw.version > REGISTRY_VERSION {
                    return Err(MindError::StateTooNew {
                        what: "sources.json",
                        found: raw.version,
                        supported: REGISTRY_VERSION,
                    });
                }
                let mut reg = Registry {
                    sources: raw.sources,
                };
                for src in &mut reg.sources {
                    src.migrate_legacy_hook();
                }
                // spec: STO-68 DSC-102 -- drop (not hard-error) any entry that
                // fails revalidation, warning on stderr. `Registry::load` runs
                // on the TUI's poll tick too, so the warning is muted while the
                // TUI owns the terminal.
                reg.sources =
                    revalidate_sources(reg.sources, |msg: &str| crate::render::scan_warn(msg));
                // spec: STO-73 -- migrate a relative local `url` to an absolute
                // form when it still resolves, so a later `cd` cannot make an
                // already-registered local source unreachable (U40). Rewrites
                // `url` only, and only in memory here; it persists the next
                // time `Registry::save` runs, same as any other mutation.
                let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
                for src in &mut reg.sources {
                    migrate_relative_local_url(&cwd, src);
                }
                Ok(reg)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Registry::default()),
            Err(e) => Err(MindError::io(&file, e)),
        }
    }

    /// Write each source back to its own home's `sources.json` (HOME-3). A
    /// home whose file would not change is not written at all, so a command
    /// that touches only sources in one home writes nothing in another.
    // spec: HOME-3
    pub fn save(&self, paths: &Paths) -> Result<()> {
        use crate::paths::normalize_home;
        let default = normalize_home(&paths.mind_home);
        let mut homes = vec![paths.mind_home.clone()];
        for h in paths.extra_homes() {
            homes.push(h);
        }
        for src in &self.sources {
            let h = paths.home_of(&src.name);
            if !homes
                .iter()
                .any(|x| normalize_home(x) == normalize_home(&h))
            {
                // spec: HOME-17 -- a home new to this run is recorded before
                // anything is written there, so the next run reads it.
                paths.record_source_home(&src.name, &h)?;
                homes.push(h);
            }
        }
        // spec: HOME-3 -- every home's file as it is before this save writes
        // any. An entry `load` skipped because an earlier home holds the same
        // name is written back unchanged, not dropped.
        let on_disk: Vec<Option<Vec<u8>>> = homes
            .iter()
            .map(|h| std::fs::read(h.join("sources.json")).ok())
            .collect();
        let entries: Vec<Vec<(String, serde_json::Value)>> =
            on_disk.iter().map(|b| raw_entries(b.as_deref())).collect();
        for (i, home) in homes.iter().enumerate() {
            let is_default = normalize_home(home) == default;
            let in_home = |name: &str| normalize_home(&paths.home_of(name)) == normalize_home(home);
            let mut subset: Vec<serde_json::Value> = Vec::new();
            for s in self.sources.iter().filter(|s| in_home(&s.name)) {
                subset
                    .push(serde_json::to_value(s).map_err(|e| MindError::json("sources.json", e))?);
            }
            for (name, raw) in &entries[i] {
                let shadowed = entries[..i]
                    .iter()
                    .any(|earlier| earlier.iter().any(|(n, _)| n == name));
                if shadowed && !self.find(name).is_some_and(|s| in_home(&s.name)) {
                    subset.push(raw.clone());
                }
            }
            let file = home.join("sources.json");
            // Always write the current version (STO-50).
            let versioned = serde_json::json!({
                "version": REGISTRY_VERSION,
                "sources": subset,
            });
            let json = serde_json::to_vec_pretty(&versioned)
                .map_err(|e| MindError::json("sources.json", e))?;
            match &on_disk[i] {
                Some(existing) if *existing == json => continue,
                None if subset.is_empty() => continue,
                _ => {}
            }
            if is_default {
                paths.ensure_layout()?;
            } else {
                crate::paths::mkdir_p(home)?;
            }
            Paths::atomic_write(&file, &json)?;
        }
        Ok(())
    }

    pub fn find(&self, name: &str) -> Option<&Source> {
        self.sources.iter().find(|s| s.name == name)
    }

    /// Whether `home`'s own `sources.json` lists `name`, whether or not `load`
    /// used that entry (HOME-3: a shadowed copy is kept in its file).
    pub fn home_lists(home: &Path, name: &str) -> bool {
        let bytes = std::fs::read(home.join("sources.json")).ok();
        raw_entries(bytes.as_deref()).iter().any(|(n, _)| n == name)
    }
}

#[cfg(test)]
mod tests;
