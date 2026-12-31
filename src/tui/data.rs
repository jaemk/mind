//! Data load and poll layer for the TUI.
//!
//! The only module in the TUI that acquires the global lock for reads.
//! Uses a non-blocking shared acquire for the poll tick (TUI-15, TUI-25)
//! so the UI never freezes behind a writer.
//!
//! Change detection: the source-set and manifest are compared across polls,
//! and the freshly built snapshot is compared by value against the last
//! applied one so an unchanged tick skips the rebuild (TUI-15). A source's
//! catalog is re-scanned only when its registry record changes, or for a
//! linked source on the on-screen schedule (TUI-85, TUI-87, [`SCAN_CACHE`]);
//! the item list is still
//! complete on every load, which is what lets `load_inner` size the hash memo
//! to the current catalog before any staleness check reads it.

use std::path::PathBuf;

use cached::Cached as _;

use crate::discovery::catalog;
use crate::error::Result;
use crate::kind::ItemKind;
use crate::lock;
use crate::manifest::{InstalledItem, Manifest};
use crate::paths::Paths;
use crate::sanitize::strip_ansi;
use crate::source::Registry;

/// A snapshot of the TUI's data, built from registry + manifest + catalog.
///
/// Change detection is by VALUE (`PartialEq`), not by a counter: the poll tick
/// compares the freshly loaded snapshot against the last applied one and skips
/// the rebuild when they are equal (TUI-15). An earlier `generation` counter was
/// minted fresh on every load, so it always compared unequal and the gate never
/// fired -- every tick rebuilt the tree even when nothing had changed.
// spec: TUI-15
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub installed: Vec<SnapshotInstalled>,
    pub available: Vec<SnapshotAvailable>,
    /// Unmanaged lobe items: skills/agents/rules present in a configured agent
    /// home that `mind` did not install (UNM-6).
    // spec: UNM-6
    pub unmanaged: Vec<SnapshotUnmanaged>,
    /// Names of all melded sources; empty means nothing is melded, which picks
    /// the empty-state row's wording (TUI-68).
    pub source_names: Vec<String>,
    /// The sources that could not be scanned, each with the first line of the
    /// error, both sanitized (TUI-89).
    // spec: TUI-89
    pub source_errors: std::collections::BTreeMap<String, String>,
    /// Not-yet-melded sources from the suggested registry (TUI-31).
    pub suggestions: Vec<crate::tui::preview::RegistrySuggestion>,
    /// Configured agent homes (lobes) from config.toml (TUI-23).
    /// Empty when the managed policy locks the lobes (TUI-90).
    // spec: TUI-23 TUI-90
    pub lobes: Vec<String>,
    /// The lobes the managed policy names (TUI-90).
    // spec: TUI-90
    pub policy_lobes: Vec<String>,
    /// The managed policy fixes the lobes (POL-40).
    // spec: TUI-90
    pub lobes_locked: bool,
    /// Effective namespace prefix for each melded source (NS-1), by source name;
    /// `None` when the source has no prefix. The plugins of a marketplace each
    /// have their own, and are listed.
    // spec: TUI-53
    pub source_namespaces: std::collections::HashMap<String, Option<String>>,
    /// The manifest origin of each source whose items came from a plugin
    /// manifest, with the plugin's version (MKT-6).
    // spec: MKT-10
    pub source_origins: std::collections::HashMap<String, String>,
    /// The mind home of each source in an extra home (HOME-13); a source in
    /// the default home has no entry.
    // spec: HOME-13
    pub source_homes: std::collections::HashMap<String, std::path::PathBuf>,
    /// Declared and enabled profiles per melded source (TUI-78, PROF-29). A
    /// source with no `[profiles]` (or an unreadable table) has no entry.
    // spec: TUI-78
    pub source_profiles: std::collections::HashMap<String, SourceProfiles>,
    /// The hook history (HOOK-163), oldest first, for each dialog's last hook
    /// result (TUI-83). Empty when there is none or it cannot be read.
    // spec: TUI-83
    pub hook_results: Vec<crate::hook::log::HookRecord>,
    /// What the poll rolled back of an interrupted command before it read this
    /// (LIFE-61), for the status line.
    // spec: TUI-95
    pub recovered: Vec<String>,
}

/// What the lobes window lists: the config's lobes, the managed policy's, and
/// whether the policy locks them, which leaves the config's out (POL-40).
// spec: TUI-90
fn lobe_lists(
    config: Vec<String>,
    policy: Option<crate::paths::PolicyLobes>,
) -> (Vec<String>, Vec<String>, bool) {
    let Some(policy) = policy else {
        return (config, Vec::new(), false);
    };
    let homes = policy.homes.iter();
    let homes = homes.map(|l| l.path.display().to_string()).collect();
    let config = if policy.locked { Vec::new() } else { config };
    (config, homes, policy.locked)
}

/// One source's profiles for the details dialog (TUI-78).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SourceProfiles {
    /// Declared profile names, sorted (the table's key order).
    pub declared: Vec<String>,
    /// The recorded enabled set (PROF-19); empty when untracked.
    pub enabled: Vec<String>,
}

/// One installed item in the snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotInstalled {
    /// Identity, NOT display: drives TUI action dispatch (`ActionKind::Forget
    /// { item_key }`, `upgrade_keys`, tree.rs node ids) and the manifest/store
    /// path lookup. The name is source-derived (a directory name, or a
    /// `[[items]] name`) and can carry ANSI/control/bidi code points, so it is
    /// NEVER rendered directly -- see [`Self::display_key`] for the sanitized
    /// counterpart (H1/TUI-75).
    pub key: String,
    /// The sanitized form of `key` (`ItemKey::display`, DSC-95): the ONLY
    /// reading of this item's key that may reach a confirm-modal description,
    /// dependents list, or any other terminal/`--json` print site (TUI-75).
    // spec: TUI-75
    pub display_key: String,
    pub name: String,
    pub source: String,
    pub kind: ItemKind,
    pub commit: String,
    pub description: Option<String>,
    /// Direct dependency keys (`kind:name`) for TUI-50 dependency subtree.
    // spec: TUI-50
    pub deps: Vec<String>,
    /// Whether `upgrade` would act on this item: its source content hash has
    /// drifted from the recorded manifest hash, or its effective name has
    /// changed (a rename, e.g. a prefix change). Mirrors the CLI-75 outdated
    /// check (commands/, three call sites) at the TUI snapshot boundary so
    /// the browse tree and item dialog can show the same drift a user would
    /// see from `recall`, without re-deriving the comparison at draw time.
    // spec: TUI-63
    pub stale: bool,
    /// The item's live catalog path as of the last load/poll, or `None` when
    /// it currently has no matching catalog entry (its source was unmelded,
    /// or the item was removed upstream) -- the same condition under which
    /// `stale` is false above. Carried on the snapshot itself (not a
    /// thread-local side index) so the "never staler than `last_snapshot`"
    /// property `is_actually_stale` relies on holds by construction: it is
    /// set in the same `load_inner` pass that computes every other field on
    /// this struct, from the exact same snapshot generation.
    pub path: Option<PathBuf>,
    /// The recorded manifest hash for this item as of the last load/poll,
    /// paired with `path` above for the TUI-74 authoritative recompute
    /// (`hash_path_ignoring(path, ignore) != recorded_hash`).
    pub recorded_hash: String,
    /// The item's effective ignore patterns (IGN-1) as of the last load/poll,
    /// carried alongside `path`/`recorded_hash` so the TUI-74 authoritative
    /// recompute can build the SAME ignore set the recorded hash was computed
    /// with (`CatalogItem::ignore_set`), not an empty one (H1): comparing
    /// `hash_path` (zero rules, not even the IGN-2 built-ins) against a
    /// manifest hash computed with the item's ignores applied reports
    /// permanent, unfixable drift for any item with declared ignores, and for
    /// every `path = "."` item (which always has a `.git` dir). Kept as
    /// `Vec<String>` (the raw, uncompiled patterns) rather than a compiled
    /// `IgnoreSet` so this struct's `PartialEq`/`Eq` derives stay intact.
    // spec: TUI-74 IGN-10
    pub ignore: Vec<String>,
    /// The profiles this item was installed for (PROF-20); empty for an item
    /// installed by name or before profiles existed (TUI-78).
    pub profiles: Vec<String>,
    /// Asked for by name on top of its profile reasons (PROF-20).
    pub explicit: bool,
}

/// One available (catalog) item in the snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotAvailable {
    /// Identity, NOT display: see the identical note on
    /// [`SnapshotInstalled::key`].
    pub key: String,
    /// The sanitized form of `key` (TUI-75); see
    /// [`SnapshotInstalled::display_key`].
    // spec: TUI-75
    pub display_key: String,
    pub name: String,
    pub source: String,
    pub kind: ItemKind,
    pub description: Option<String>,
    pub path: PathBuf,
    /// Direct dependency keys (`kind:name`) for TUI-50 dependency subtree.
    // spec: TUI-50
    pub deps: Vec<String>,
    /// Why it is not there to install, `None` when it is.
    pub held: Option<Held>,
}

/// Why a catalog item is not there to install.
// spec: TUI-13 TUI-94
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Held {
    /// It is installed, under this name or an earlier one.
    Installed,
    /// Another item is installed under its name, from this source (sanitized).
    NameTaken(String),
}

/// One unmanaged lobe item in the snapshot (UNM-6). Its `key` is the
/// `kind:name` form so the `forget` action resolves it like a managed ref.
// spec: UNM-6
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotUnmanaged {
    /// Identity, NOT display: see the identical note on
    /// [`SnapshotInstalled::key`]. Unmanaged names come straight off the
    /// filesystem (a lobe directory/file entry) with NO validation gate
    /// equivalent to DSC-96's catalog-scan rejection (H1/TUI-75) -- the one
    /// name class where a hostile value is guaranteed to reach this struct.
    pub key: String,
    /// The sanitized form of `key` (TUI-75); see
    /// [`SnapshotInstalled::display_key`].
    // spec: TUI-75
    pub display_key: String,
    pub name: String,
    pub kind: ItemKind,
    pub paths: Vec<PathBuf>,
}

/// Memo of item content hashes for the TUI's staleness check, keyed on the
/// pair (item path, cheap stat fingerprint).
///
/// The poll tick runs about once a second and computes TUI-63 staleness for
/// every installed item, which means a full content hash of every item's source
/// tree. For a markdown skill that is trivial; for a `tool` directory carrying a
/// vendored binary it is tens of megabytes re-read per second. The cheap stat
/// fingerprint (`hash::stat_fingerprint_ignoring`: `mtime`, `size`, `ctime`,
/// and inode number) stands in for the content: it is
/// part of the KEY, not a token stored beside the value and compared by hand,
/// so a tree that changed simply misses and re-reads. There is no validity
/// check to get wrong, and no way to serve a value whose fingerprint does not
/// match the one asked for.
///
/// The ignore set is deliberately NOT part of the key. A changed set changes
/// which entries the fingerprint walk sees, so it already moves the
/// fingerprint; and two sets that walk the identical files agree on the content
/// hash too, so they are interchangeable here (IGN-10).
///
/// Sized and pruned by [`fit_hash_memo`] on every full load rather than held at
/// a fixed capacity. Capacity is a runtime value for a reason: `load_inner`
/// hashes every installed item once per tick in a stable order, which is a
/// cyclic sequential scan, the worst case for LRU. At N items and capacity C
/// the hit rate is ~100% while N <= C and collapses to ~0% the moment N > C,
/// because each tick evicts exactly the entries the next tick reaches for
/// first. That is a cliff, not a slope, and past it the memo costs a full
/// re-read of every item tree every second: precisely what it exists to
/// prevent. Deriving C from the catalog keeps N below it by construction.
///
/// Display-side only (TUI-72): `upgrade`/`introspect`/`recall` all call
/// `CatalogItem::content_hash` directly, never this memo, so a missed
/// fingerprint change can never change what a verb ACTS on -- at most it makes
/// the TUI-63 confirm modal list fewer stale items than the no-sync apply
/// (TUI-73) then acts on, since that apply always re-hashes for real. A miss is
/// NOT bounded to "one tick": with no TTL it is served until the entry is
/// pruned or evicted. `stat_fingerprint`'s `ctime`/inode fields close the
/// realistic miss case -- a same-size, mtime-preserving replace (`cp -p`,
/// `rsync -a`, `tar -p`, `touch -r`) -- but the fingerprint is still not a
/// content hash and must never be compared against a recorded manifest hash.
static HASH_MEMO: std::sync::LazyLock<HashMemo> =
    std::sync::LazyLock::new(|| cached::sync_sync::RwLock::new(new_hash_memo(HASH_MEMO_FLOOR)));

type HashMemo = cached::sync_sync::RwLock<cached::LruCache<(PathBuf, String), String>>;

/// The capacity the memo starts at and never drops below, covering the load
/// before the first [`fit_hash_memo`] call and every install smaller than it.
const HASH_MEMO_FLOOR: usize = 1024;

/// Entries per catalog item. One holds the item's current fingerprint; the
/// spare covers items that SHARE a path: two `[[items]]` may declare the same
/// `path` with different `ignore` lists, which walk different file sets and so
/// hold different keys under one path. An in-flight edit needs no headroom of
/// its own, contrary to what this said before: at a miss the least-recently
/// used entry is the item's OWN superseded one, since every item ahead of it
/// this tick has already been touched, so the edit evicts its own dead entry
/// rather than a neighbour.
const HASH_MEMO_PER_ITEM: usize = 2;

fn new_hash_memo(capacity: usize) -> cached::LruCache<(PathBuf, String), String> {
    cached::LruCache::builder()
        .max_size(capacity.max(1))
        .build()
        .expect("a non-zero max_size is the only failure mode")
}

/// The capacity that fits `item_count` catalog items, never below the floor.
/// Counts ITEMS rather than distinct paths: items sharing a path still need an
/// entry each, so the deduped path count can under-size the memo.
fn hash_memo_capacity_for(item_count: usize) -> usize {
    (item_count * HASH_MEMO_PER_ITEM).max(HASH_MEMO_FLOOR)
}

/// Drop entries whose path left the catalog, and grow the memo if the current
/// catalog no longer fits. Called once per full load with the freshly scanned
/// item paths.
///
/// This is what keeps the LRU bound from becoming a cliff (see [`HASH_MEMO`]):
/// capacity tracks the workload instead of a constant chosen in advance, so the
/// N > C regime is not reachable by installing more items. The prune half also
/// keeps a dead path (its source unmelded, or the item removed upstream) from
/// occupying capacity that live items need, which a bare LRU would let it do
/// until it aged out on its own.
fn fit_hash_memo(live_paths: &std::collections::HashSet<PathBuf>, item_count: usize) {
    fit_memo(&mut HASH_MEMO.write(), live_paths, item_count);
}

/// The prune-and-resize logic behind [`fit_hash_memo`], split out so it can be
/// unit-tested against a local cache rather than the process-global
/// `HASH_MEMO`. Every test in this module shares that static, so a test that
/// pruned the real one would evict a concurrently running test's entries: the
/// live set it prunes to is its own, and every other test's paths are absent
/// from it.
fn fit_memo(
    memo: &mut cached::LruCache<(PathBuf, String), String>,
    live_paths: &std::collections::HashSet<PathBuf>,
    item_count: usize,
) {
    memo.retain(|(path, _), _| live_paths.contains(path));
    // Resizes in place, evicting least-recently-used entries when the new bound
    // is smaller, so an install set that shrank gives its capacity back instead
    // of holding it for the rest of the session.
    memo.set_max_size(hash_memo_capacity_for(item_count));
}

/// Test-only: seed `HASH_MEMO` with the entry `memoized_hash` would look up
/// for `path` under `ignore`, but carrying an arbitrary (possibly wrong)
/// `fake_hash`. This simulates "the memo believes this path is clean"
/// independent of whatever `path`'s real content hash is right now.
///
/// Needed because `stat_fingerprint_ignoring` folds in `ctime`/inode, so a
/// real on-disk edit always moves the fingerprint and the memo always
/// recomputes -- there is no longer a realistic sequence of filesystem calls
/// that reproduces "memo says clean, real content differs". Poisoning the
/// memo directly is the only way to construct that condition in a test, to
/// prove the display-only `stale` flag `load_inner` computes via
/// `memoized_hash` really can lag reality (TUI-72).
///
/// Takes the SAME `ignore` the matching `memoized_hash` call will pass, and
/// builds the key the same way it does. The two must not diverge: the
/// fingerprint is half the key now, so a helper that computed it from a
/// different ignore set would seed an entry nothing ever looks up, and the
/// test would fail reporting "served the real hash" rather than naming the
/// mismatch.
///
/// Takes the memo to seed, for a test to pass its own to [`hash_through`]:
/// [`HASH_MEMO`] is shared by the whole test binary, and any concurrently
/// running test that reaches `load_inner` prunes it to that test's own catalog
/// ([`fit_memo`]).
#[cfg(test)]
fn poison_memo_for_test(
    memo: &HashMemo,
    path: &std::path::Path,
    ignore: &crate::ignore::IgnoreSet,
    fake_hash: &str,
) {
    if let Ok(fp) = crate::hash::stat_fingerprint_ignoring(path, ignore) {
        memo.write()
            .cache_set((path.to_path_buf(), fp), fake_hash.to_string());
    }
}

/// The content hash of `path`, served from [`HASH_MEMO`] when
/// the tree's cheap stat fingerprint is one already seen. `None` on any hash
/// failure, which callers treat as drift (matching `content_hash().ok()`, the
/// CLI-75 rule). When the fingerprint itself cannot be computed, this falls back
/// to hashing every time and caches nothing, so an unsupported-mtime platform
/// behaves exactly as before the memo existed.
///
/// spec: IGN-10 -- both the fingerprint and the hash take the ITEM's ignore
/// set, so the memo measures the same tree the install wrote and the recorded
/// manifest hash was computed from. A set that changes (the source edited its
/// `ignore` list) also changes the fingerprint, since the newly excluded
/// entries' stats were part of it, so the memo misses and re-hashes.
fn memoized_hash(path: &std::path::Path, ignore: &crate::ignore::IgnoreSet) -> Option<String> {
    hash_through(&HASH_MEMO, path, ignore)
}

/// [`memoized_hash`] over the given memo.
fn hash_through(
    memo: &HashMemo,
    path: &std::path::Path,
    ignore: &crate::ignore::IgnoreSet,
) -> Option<String> {
    // No fingerprint (an unsupported-mtime platform): hash every time and cache
    // nothing, exactly as before the memo existed.
    let Ok(fingerprint) = crate::hash::stat_fingerprint_ignoring(path, ignore) else {
        return crate::hash::hash_path_ignoring(path, ignore).ok();
    };

    let key = (path.to_path_buf(), fingerprint);
    if let Some(hit) = memo.write().cache_get(&key) {
        return Some(hit.clone());
    }
    // A failure is not stored, so it is retried on the next tick rather than
    // remembered for the life of the entry.
    let hash = crate::hash::hash_path_ignoring(path, ignore).ok()?;
    memo.write().cache_set(key, hash.clone());
    Some(hash)
}

/// The catalog-derived part of the snapshot for one source: its scanned items,
/// each item's sanitized direct dependency keys (same index), and its
/// `available` rows. Dependency edges never leave a source (DEP-2), so this is
/// complete on its own.
struct SourceScan {
    items: Vec<catalog::CatalogItem>,
    deps: Vec<Vec<String>>,
    available: Vec<SnapshotAvailable>,
}

/// How long a poll may reuse a linked source's scan, or an installed item's
/// stale flag, when the source is not on screen (TUI-87).
pub const OFF_SCREEN_REFRESH: std::time::Duration = std::time::Duration::from_secs(10);

/// What a load must read fresh (TUI-87).
#[derive(Debug, Clone, Copy)]
pub enum Refresh<'a> {
    /// Everything: the initial load and an action's reload.
    All,
    /// A poll: the named (sanitized) sources, the ones on screen, are read
    /// fresh; any other source's live parts are reused until they are
    /// [`OFF_SCREEN_REFRESH`] old.
    Focused(&'a std::collections::HashSet<String>),
}

impl Refresh<'_> {
    /// Whether a live result for `source` (a raw registry name) last computed
    /// at `at` must be recomputed now.
    fn due(&self, source: &str, at: std::time::Instant, now: std::time::Instant) -> bool {
        match self {
            Refresh::All => true,
            Refresh::Focused(names) => {
                names.contains(strip_ansi(source).as_str())
                    || now.saturating_duration_since(at) >= OFF_SCREEN_REFRESH
            }
        }
    }
}

/// A cached [`SourceScan`] and when it was taken.
struct CachedScan {
    scan: std::sync::Arc<SourceScan>,
    at: std::time::Instant,
}

/// What an installed item's stale flag was computed from: its manifest
/// identity and recorded hash and name, and the catalog path and effective
/// name it was compared against. Any change recomputes it.
type StaleKey = (String, String, String, PathBuf, String);

/// Per-source [`SourceScan`]s kept across polls, so a tick re-scans only what
/// may have changed (TUI-15). Keyed on the source's serialized registry record,
/// which carries the recorded commit and every discovery setting: a `sync` that
/// moved the commit, a namespace change, or a re-meld changes the key and so
/// re-scans. A linked source (CLI-27) is read live from the user's working tree,
/// which can change without touching its record, so its scan is reused only
/// while it is off screen and younger than [`OFF_SCREEN_REFRESH`] (TUI-87).
/// A source that cannot be scanned (TUI-89) is not kept, so it is tried again
/// on every load.
///
/// `stale` holds each installed item's TUI-63 flag on the same schedule.
///
/// One slot per process, tagged with the `mind_home` it was built for, so a
/// load against a different home (tests run many in one process) starts empty
/// rather than serving another home's catalog.
struct ScanCache {
    mind_home: PathBuf,
    by_record: std::collections::HashMap<String, CachedScan>,
    stale: std::collections::HashMap<StaleKey, (bool, std::time::Instant)>,
}

static SCAN_CACHE: std::sync::Mutex<Option<ScanCache>> = std::sync::Mutex::new(None);

fn build_source_scan(items: Vec<catalog::CatalogItem>) -> SourceScan {
    let dep_index = crate::deps::DepIndex::new(&items);
    // spec: TUI-50 TUI-60 - dep keys are catalog-derived `kind:name` keys,
    // sanitized at the model boundary like every sibling field.
    let deps: Vec<Vec<String>> = (0..items.len())
        .map(|node| sanitize_dep_keys(dep_index.direct_keys(node, &catalog::read_item_text)))
        .collect();
    let available = items
        .iter()
        .zip(&deps)
        .map(|(it, deps)| SnapshotAvailable {
            // See the identical `key` note on `SnapshotInstalled`.
            key: it.key().into(),
            // spec: TUI-75
            display_key: it.display_key(),
            name: strip_ansi(&it.effective_name()),
            source: strip_ansi(&it.source),
            kind: it.kind,
            // spec: WF-51
            description: it.display_description().as_deref().map(strip_ansi),
            path: it.path.clone(),
            deps: deps.clone(),
            // Not of the source: `mark_held` sets it on each load.
            held: None,
        })
        .collect();
    SourceScan {
        items,
        deps,
        available,
    }
}

/// Scan every melded source against an explicit cache slot (tests drive one
/// that concurrently running tests do not share), reusing a cached
/// [`SourceScan`] for each clone-backed source whose registry record is
/// unchanged, and for a linked source that `refresh` does not make due. The
/// slot is left holding a cache for `paths`, with the previous stale flags.
/// Returns the scans, and the sources that could not be scanned.
// spec: TUI-15 TUI-85 TUI-87 TUI-89
fn scan_catalog_with(
    slot: &mut Option<ScanCache>,
    paths: &Paths,
    registry: &Registry,
    refresh: Refresh<'_>,
    now: std::time::Instant,
) -> (Vec<std::sync::Arc<SourceScan>>, Vec<catalog::Unread>) {
    let (mut prev, stale) = match slot.take() {
        Some(c) if c.mind_home == paths.mind_home => (c.by_record, c.stale),
        _ => Default::default(),
    };
    let mut next = std::collections::HashMap::new();
    let mut scans = Vec::with_capacity(registry.sources.len());
    let mut unread = Vec::new();
    for source in &registry.sources {
        let record = serde_json::to_string(source).ok();
        let cached = record
            .as_ref()
            .and_then(|r| prev.remove(r))
            .filter(|c| !source.is_linked() || !refresh.due(&source.name, c.at, now));
        let cached = match cached {
            Some(c) => c,
            None => match catalog::scan_one_strict(paths, source) {
                Ok(items) => CachedScan {
                    scan: std::sync::Arc::new(build_source_scan(items)),
                    at: now,
                },
                Err(e) => {
                    unread.push((source.name.clone(), e));
                    continue;
                }
            },
        };
        scans.push(cached.scan.clone());
        if let Some(r) = record {
            next.insert(r, cached);
        }
    }
    // Records no longer in the registry are dropped with `prev`.
    *slot = Some(ScanCache {
        mind_home: paths.mind_home.clone(),
        by_record: next,
        stale,
    });
    (scans, unread)
}

/// Load the initial snapshot under a blocking shared lock, before the TUI takes
/// the terminal. Returns an error if the lock cannot be acquired.
// spec: TUI-25 TUI-95
pub fn load(paths: &Paths) -> Result<Snapshot> {
    let mut lock = lock::open(paths)?;
    loop {
        {
            let _guard = lock.read()?;
            if !crate::transaction::pending(paths)? {
                return load_inner(paths, Refresh::All);
            }
        }
        let _guard = lock.write()?;
        crate::transaction::recover(paths)?;
    }
}

/// [`load`] for a caller that holds the exclusive lock.
pub fn load_locked(paths: &Paths) -> Result<Snapshot> {
    load_inner(paths, Refresh::All)
}

/// Try to load a refreshed snapshot under a NON-BLOCKING shared lock.
/// Returns `None` if the lock is held exclusively (e.g. a mutation is in
/// progress). Reads everything fresh; the poll thread uses
/// [`try_poll_focused`].
// spec: TUI-15 TUI-25
#[cfg(test)]
pub fn try_poll(paths: &Paths) -> Option<Snapshot> {
    try_poll_with(paths, Refresh::All).ok().flatten()
}

/// [`try_poll`] for the poll tick: only the sources in `on_screen` are read
/// fresh (TUI-87).
// spec: TUI-15 TUI-25 TUI-87
pub fn try_poll_focused(
    paths: &Paths,
    on_screen: &std::collections::HashSet<String>,
) -> Result<Option<Snapshot>> {
    try_poll_with(paths, Refresh::Focused(on_screen))
}

fn try_poll_with(paths: &Paths, refresh: Refresh<'_>) -> Result<Option<Snapshot>> {
    let mut lock = lock::open(paths)?;
    {
        let Some(_guard) = lock.try_read() else {
            return Ok(None);
        };
        if !crate::transaction::pending(paths)? {
            return load_inner(paths, refresh).map(Some);
        }
    }
    let Some(_guard) = lock.try_write() else {
        return Ok(None);
    };
    // The TUI has the terminal, so what is rolled back goes to its status line.
    let mut recovered = Vec::new();
    crate::transaction::recover_noting(paths, &mut recovered)?;
    let snapshot = load_inner(paths, refresh)?;
    Ok(Some(Snapshot {
        recovered,
        ..snapshot
    }))
}

/// Sanitize a set of dependency keys (`kind:name`) through the same TUI-60
/// model boundary as the sibling `name`/`source`/`description` fields on
/// `SnapshotInstalled`/`SnapshotAvailable` -- L15: dep keys were the only
/// source-derived strings on those structs that skipped `strip_ansi`.
/// `catalog::scan` already rejects an unsafe item NAME outright (a control
/// character or bidi/zero-width code point never survives into a `CatalogItem`
/// in the first place), so today this is defense-in-depth rather than a live
/// path: it closes the gap the moment a label reaches a non-ratatui sink, or a
/// future dep-key source that is not name-gated the same way.
fn sanitize_dep_keys(keys: Vec<String>) -> Vec<String> {
    keys.iter().map(|k| strip_ansi(k)).collect()
}

/// Previous and next stale flags, as [`ScanCache::stale`] holds them.
type StaleFlags<'a> = (
    &'a mut std::collections::HashMap<StaleKey, (bool, std::time::Instant)>,
    &'a mut std::collections::HashMap<StaleKey, (bool, std::time::Instant)>,
);

/// An installed item's stale flag: the previous one while `refresh` does not
/// make `source` due, else `compute()`. Either way it is carried into `next`.
// spec: TUI-87
fn tiered_stale(
    (prev, next): StaleFlags<'_>,
    key: StaleKey,
    refresh: Refresh<'_>,
    source: &str,
    now: std::time::Instant,
    compute: impl FnOnce() -> bool,
) -> bool {
    let (stale, at) = match prev.remove(&key) {
        Some((stale, at)) if !refresh.due(source, at, now) => (stale, at),
        _ => (compute(), now),
    };
    next.insert(key, (stale, at));
    stale
}

/// Load registry, manifest, and catalog without acquiring the lock (the
/// caller must already hold an appropriate guard).
fn load_inner(paths: &Paths, refresh: Refresh<'_>) -> Result<Snapshot> {
    let registry = Registry::load(paths)?;
    let manifest = Manifest::load(paths)?;
    let now = std::time::Instant::now();
    let mut slot = SCAN_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let (scans, unread) = scan_catalog_with(&mut slot, paths, &registry, refresh, now);
    let cache = slot.as_mut().expect("scan_catalog_with fills the slot");
    let catalog_items: Vec<&catalog::CatalogItem> =
        scans.iter().flat_map(|s| s.items.iter()).collect();

    // spec: TUI-72 -- size the memo to this catalog and drop entries whose path
    // has left it, before it is consulted below.
    let live_paths: std::collections::HashSet<PathBuf> =
        catalog_items.iter().map(|c| c.path.clone()).collect();
    fit_hash_memo(&live_paths, catalog_items.len());

    // Stale flags not carried into `next_stale` (items no longer installed or
    // no longer matching their key) are dropped with `prev_stale`.
    let mut prev_stale = std::mem::take(&mut cache.stale);
    let mut next_stale = std::collections::HashMap::with_capacity(manifest.items.len());
    let index = crate::manifest::CatalogIndex::new(catalog_items.iter().copied());
    let deps: Vec<&Vec<String>> = scans.iter().flat_map(|s| s.deps.iter()).collect();
    // Same order as `catalog_items`.
    let mut available: Vec<SnapshotAvailable> = scans
        .iter()
        .flat_map(|s| s.available.iter().cloned())
        .collect();
    mark_held(&mut available, &manifest, &index);
    let installed: Vec<SnapshotInstalled> = manifest
        .items
        .values()
        .map(|it| {
            let entry = index.position(it).map(|i| (catalog_items[i], deps[i]));
            let flags = (&mut prev_stale, &mut next_stale);
            let mut row = snapshot_installed(it, entry, flags, refresh, now);
            // spec: CLI-271 TUI-63 -- one stat, so never memoized.
            row.stale |= entry.is_some() && paths.store_copy_missing(it);
            row
        })
        .collect();
    cache.stale = next_stale;
    drop(slot);

    // spec: TUI-60 - source names are source-controlled and must be sanitized.
    let source_names: Vec<String> = registry
        .sources
        .iter()
        .map(|s| strip_ansi(&s.name))
        .collect();

    // Build the suggested registry (TUI-31). Failures are silently ignored
    // so a bad mind.toml in a melded source does not break the whole TUI.
    let suggestions = crate::tui::preview::suggested_registry(paths).unwrap_or_default();

    // Load configured lobes for TUI-23. Falls back to empty (default lobe used).
    // spec: TUI-23
    let lobes = paths
        .settings()
        .config()
        .map(|c| c.lobes.iter().map(|e| e.path().to_string()).collect())
        .unwrap_or_default();
    // An unreadable policy fails the action that needs it, not the load.
    let (lobes, policy_lobes, lobes_locked) =
        lobe_lists(lobes, paths.policy_lobes().ok().flatten());

    Ok(Snapshot {
        installed,
        available,
        unmanaged: snapshot_unmanaged(paths, &manifest),
        source_names,
        // spec: TUI-89 TUI-60
        source_errors: unread
            .iter()
            .map(|(name, e)| {
                let line = e.to_string().lines().next().map(strip_ansi);
                (strip_ansi(name), line.unwrap_or_default())
            })
            .collect(),
        suggestions,
        lobes,
        policy_lobes,
        lobes_locked,
        source_namespaces: source_namespaces(&registry, &catalog_items),
        source_origins: registry
            .sources
            .iter()
            .filter_map(|s| Some((s.name.clone(), source_origin(s)?)))
            .collect(),
        source_homes: registry
            .sources
            .iter()
            .filter_map(|s| Some((s.name.clone(), paths.source_home(&s.name)?)))
            .collect(),
        source_profiles: source_profiles(paths, &registry),
        // spec: TUI-83
        hook_results: crate::hook::log::read_history(&crate::hook::log::history_file(
            &paths.mind_home,
        ))
        .unwrap_or_default(),
        recovered: Vec::new(),
    })
}

/// Mark the rows of `available`, one per item of `index` in its order, that are
/// not there to install.
// spec: TUI-13 TUI-94
fn mark_held(
    available: &mut [SnapshotAvailable],
    manifest: &Manifest,
    index: &crate::manifest::CatalogIndex<'_>,
) {
    for row in available.iter_mut() {
        let holder = manifest.items.get(&row.key);
        row.held = holder.map(|it| Held::NameTaken(strip_ansi(&it.source)));
    }
    for i in manifest.items.values().filter_map(|it| index.position(it)) {
        available[i].held = Some(Held::Installed);
    }
}

/// A catalog item and its direct dependency keys.
type CatalogEntry<'a> = (&'a catalog::CatalogItem, &'a Vec<String>);

// spec: TUI-50 - compute direct dep keys for each installed item so the TUI can
// render the dependency subtree without extra I/O at display time.
// spec: TUI-60 - all source-derived strings are sanitized through strip_ansi at
// the model boundary to prevent terminal injection from catalog-controlled
// content (consistent with the CLI's DSC-69 / MKT-9 call sites).
// spec: TUI-63 - out-of-date detection mirrors the CLI's CLI-75 check: hash
// drift (the source content changed) or a rename (effective name no longer
// matches the recorded manifest name), computed against the matching catalog
// item.
fn snapshot_installed(
    it: &InstalledItem,
    entry: Option<CatalogEntry<'_>>,
    flags: StaleFlags<'_>,
    refresh: Refresh<'_>,
    now: std::time::Instant,
) -> SnapshotInstalled {
    let matched = entry.map(|(ci, _)| ci);
    // spec: TUI-60 - dep keys were sanitized when the source was scanned
    // (`build_source_scan`).
    let deps: Vec<String> = entry.map(|(_, d)| d.clone()).unwrap_or_default();
    // spec: TUI-74 IGN-10 - compiled once per item per load pass (L7), not
    // inside the per-tick fast path the memo exists to keep cheap. The raw
    // (uncompiled) patterns are taken straight from `ci.ignore` below for the
    // snapshot field, so this is the only compile.
    let ignore_set = matched.and_then(|ci| ci.ignore_set().ok());
    let stale = matched.is_some_and(|ci| {
        let effective = ci.effective_name();
        let key: StaleKey = (
            it.key().into(),
            it.hash.clone(),
            it.name.clone(),
            ci.path.clone(),
            effective.clone(),
        );
        tiered_stale(flags, key, refresh, &ci.source, now, || {
            // Memoized on the cheap stat fingerprint: the poll tick would
            // otherwise re-read every installed item's content every second.
            let cur = ignore_set
                .as_ref()
                .and_then(|ig| memoized_hash(&ci.path, ig));
            let hash_drift = cur.as_deref().is_none_or(|h| h != it.hash);
            let rename_drift = effective != it.name;
            hash_drift || rename_drift
        })
    });
    SnapshotInstalled {
        // `key` is identity, not display: it drives TUI action dispatch
        // (learn/forget refs), tree.rs node ids, and `manifest`/store lookups,
        // all keyed on the raw string. It is NEVER rendered directly --
        // `display_key` below is the sanitized reading a confirm-modal
        // description or any other print site must use instead (H1/TUI-75).
        key: it.key().into(),
        // spec: TUI-75
        display_key: it.display_key(),
        name: strip_ansi(&it.name),
        source: strip_ansi(&it.source),
        kind: it.kind,
        commit: it.commit.clone(),
        description: it.description.as_deref().map(strip_ansi),
        deps,
        stale,
        // spec: TUI-72 TUI-73 TUI-74 - carried on the snapshot itself (M10),
        // not a side thread-local index, so `is_actually_stale`'s "never staler
        // than `last_snapshot`" property holds by construction: both are set in
        // the same load pass.
        path: matched.map(|ci| ci.path.clone()),
        recorded_hash: it.hash.clone(),
        // spec: TUI-74 IGN-10 - the item's effective (resolved) ignore
        // patterns, so `is_actually_stale` (app.rs) can rebuild the SAME ignore
        // set the recorded hash was computed with instead of comparing against
        // a `hash_path` result computed with none (H1).
        ignore: matched
            .map(|ci| ci.ignore.clone().unwrap_or_default())
            .unwrap_or_default(),
        // spec: TUI-78 - profile names pass PROF-2's grammar, so they need no
        // sanitizing.
        profiles: it.profiles.clone(),
        explicit: it.explicit,
    }
}

/// Unmanaged lobe items (UNM-6): kind-dir entries in a configured agent home
/// that mind did not install. A scan failure is non-fatal: the rest of the TUI
/// stays usable, the unmanaged group is simply empty.
// spec: UNM-6
// spec: TUI-60 - strip_ansi on name (unmanaged item names come from lobe filenames).
fn snapshot_unmanaged(paths: &Paths, manifest: &Manifest) -> Vec<SnapshotUnmanaged> {
    crate::unmanaged::scan(paths, manifest)
        .unwrap_or_default()
        .into_iter()
        .map(|u| SnapshotUnmanaged {
            // See the identical `key` note in `snapshot_installed`.
            key: u.key().into(),
            // spec: TUI-75
            display_key: u.display_key(),
            name: strip_ansi(&u.name),
            kind: u.kind,
            paths: u.paths,
        })
        .collect()
}

/// The effective prefix per source (TUI-53, NS-1): the one its items have, or
/// each one, in catalog order, for a marketplace's plugins (MKT-5). A source
/// with no catalog items falls back to the raw alias.
// spec: TUI-53
fn source_namespaces(
    registry: &Registry,
    catalog_items: &[&catalog::CatalogItem],
) -> std::collections::HashMap<String, Option<String>> {
    let mut found: std::collections::HashMap<&str, Vec<&str>> = Default::default();
    for item in catalog_items {
        let prefixes = found.entry(&item.source).or_default();
        if let Some(p) = item.prefix.as_deref()
            && !prefixes.contains(&p)
        {
            prefixes.push(p);
        }
    }
    registry
        .sources
        .iter()
        .map(|source| {
            let shown = match found.get(source.name.as_str()) {
                Some(prefixes) => prefixes.join(", "),
                None => source.alias.clone().unwrap_or_default(),
            };
            (source.name.clone(), Some(shown).filter(|p| !p.is_empty()))
        })
        .collect()
}

/// What the source dialog shows as `source`'s origin, `None` for a convention
/// or `mind.toml` source.
// spec: MKT-10 MKT-6
fn source_origin(source: &crate::source::Source) -> Option<String> {
    let label = source.origin?.label();
    Some(match &source.plugin_version {
        Some(v) => format!("{label} {}", strip_ansi(v)),
        None => label.to_string(),
    })
}

/// Declared and enabled profiles per source (TUI-78). A table that fails to load
/// is left out rather than failing the poll, like the suggested registry;
/// `review` and the CLI report it.
// spec: TUI-78 PROF-29
fn source_profiles(
    paths: &Paths,
    registry: &Registry,
) -> std::collections::HashMap<String, SourceProfiles> {
    registry
        .sources
        .iter()
        .filter_map(|s| {
            let table = crate::commands::source_profile_table(paths, s).ok()??;
            Some((
                s.name.clone(),
                SourceProfiles {
                    declared: table.keys().cloned().collect(),
                    enabled: s.profiles.clone().unwrap_or_default(),
                },
            ))
        })
        .collect()
}

#[cfg(test)]
mod tests;
