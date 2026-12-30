//! Install profiles (spec/profiles.md): named sets of a source's items,
//! declared in the root `mind.toml` `[profiles]` table and selected at `meld` /
//! `learn` with `--profile`, `--no-default-profile`, and `--all-profiles`.
//!
//! This module is the pure core. It parses and validates the table (PROF-2..4),
//! turns a consumer selection into the enabled set (PROF-7, PROF-9..11,
//! PROF-26), expands the enabled set against a catalog (PROF-1, PROF-3, PROF-5),
//! and computes the bookkeeping the verbs record and act on: the install reasons
//! on a manifest entry (PROF-20), the source's enabled set and snapshot
//! (PROF-19), the snapshot diff `upgrade` reports (PROF-21..23), and what
//! disabling a profile removes (PROF-25). It does no I/O.
//!
//! Keys throughout are bare `kind:name` strings in source truth (the namespace
//! is an install-time transform, PROF-3), the same shape a `[discover].sources`
//! `install-items` entry uses (DSC-63).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::discovery::catalog::CatalogItem;
use crate::error::{BadRefReason, MindError, Result};
use crate::kind::ItemKind;
use crate::manifest::InstalledItem;
use crate::sanitize::strip_ansi;
use crate::source::Source;

/// The profile enabled when the consumer names none and does not opt out
/// (PROF-7).
pub const DEFAULT: &str = "default";

/// A `[profiles]` table: profile name to its members as written (PROF-1).
pub type ProfileTable = BTreeMap<String, Vec<String>>;

/// The longest profile name accepted, in bytes (PROF-2).
const MAX_NAME_LEN: usize = 64;

/// Why `name` is not a valid profile name (PROF-2), as a clause that reads
/// after the name ("'X' is empty"), or `None` when it is valid.
pub fn name_problem(name: &str) -> Option<&'static str> {
    let bytes = name.as_bytes();
    let Some(&first) = bytes.first() else {
        return Some("is empty");
    };
    if bytes.len() > MAX_NAME_LEN {
        return Some("is longer than 64 bytes");
    }
    if name.contains(':') {
        return Some("contains ':', which marks an item pattern ('kind:name'), not a profile");
    }
    if !(first.is_ascii_lowercase() || first.is_ascii_digit()) {
        return Some("must start with a lowercase letter or digit");
    }
    let ok = |b: &u8| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_' || *b == b'-';
    if !bytes.iter().all(ok) {
        return Some("may contain only lowercase letters, digits, '_', and '-'");
    }
    None
}

/// Whether `name` is a valid profile name: `[a-z0-9][a-z0-9_-]*`, at most 64
/// bytes (PROF-2). Production callers use [`name_problem`] for the reason.
#[cfg(test)]
pub fn is_valid_name(name: &str) -> bool {
    name_problem(name).is_none()
}

/// One parsed profile member (PROF-3).
#[derive(Debug, Clone)]
pub enum Member {
    /// `"*"`: every item the source offers.
    All,
    /// `kind:name`, where `name` is a bare name or, when `glob` is set, a glob
    /// over bare names.
    Item {
        kind: ItemKind,
        name: String,
        glob: Option<glob::Pattern>,
    },
    /// A profile name (no `:`), including that profile's members.
    Profile(String),
}

impl Member {
    /// Whether this member selects `item` (an item or `*` member). A profile
    /// member selects nothing directly.
    fn matches(&self, item: &CatalogItem) -> bool {
        match self {
            Member::All => true,
            Member::Item { kind, name, glob } => {
                item.kind == *kind
                    && match glob {
                        Some(p) => p.matches(&item.name),
                        None => item.name == *name,
                    }
            }
            Member::Profile(_) => false,
        }
    }
}

/// Parse one member string (PROF-3). The error is a short clause naming the
/// defect; [`validate_table`] wraps it with the profile and member.
///
/// The kind is split at the FIRST `:`, so an item name that itself carries a
/// `:` (a command group, CMD-2) parses as `command:frontend:build`.
pub fn parse_member(raw: &str) -> std::result::Result<Member, String> {
    if raw == "*" {
        return Ok(Member::All);
    }
    if let Some((kind_word, name)) = raw.split_once(':') {
        let kind = ItemKind::parse(kind_word).ok_or_else(|| {
            format!(
                "has unknown kind '{}' (expected one of: {})",
                strip_ansi(kind_word),
                ItemKind::word_list()
            )
        })?;
        if name.is_empty() {
            return Err("has an empty item name".to_string());
        }
        let glob = if crate::resolve::is_glob(name) {
            Some(glob::Pattern::new(name).map_err(|e| format!("is not a valid glob ({e})"))?)
        } else {
            None
        };
        return Ok(Member::Item {
            kind,
            name: name.to_string(),
            glob,
        });
    }
    if let Some(reason) = name_problem(raw) {
        return Err(format!(
            "is neither 'kind:name', '*', nor a profile name: it {reason}"
        ));
    }
    Ok(Member::Profile(raw.to_string()))
}

/// Validate a `[profiles]` table at `mind.toml` load (PROF-2, PROF-3, PROF-4):
/// every key is a valid name, every member parses, every profile member is a
/// key of the table, and inclusion is acyclic. Every error is a `MindToml`
/// whose message starts with `[profiles]: `. Whether an exact item member
/// names a real item needs the catalog and is [`expand`]'s check (PROF-5).
pub fn validate_table(table: &ProfileTable, toml_path: &Path) -> Result<()> {
    let err = |msg: String| MindError::MindToml {
        path: toml_path.to_path_buf(),
        msg: format!("[profiles]: {msg}"),
    };
    for (name, members) in table {
        if let Some(reason) = name_problem(name) {
            return Err(err(format!("profile name '{}' {reason}", strip_ansi(name))));
        }
        for raw in members {
            match parse_member(raw) {
                Ok(Member::Profile(inc)) if !table.contains_key(&inc) => {
                    return Err(err(format!(
                        "profile '{name}': member '{inc}' names a profile the table does not declare"
                    )));
                }
                Ok(_) => {}
                Err(reason) => {
                    return Err(err(format!(
                        "profile '{name}': member '{}' {reason}",
                        strip_ansi(raw)
                    )));
                }
            }
        }
    }
    if let Some(cycle) = find_cycle(table) {
        return Err(err(format!(
            "profile inclusion cycle: {}",
            cycle.join(" -> ")
        )));
    }
    // spec: PROF-42
    if closures_exceed(table, MAX_CLOSURE_TOTAL) {
        return Err(err(format!(
            "profile inclusion reaches more than {MAX_CLOSURE_TOTAL} profiles in total \
             across the table's profiles; flatten the inclusion chains"
        )));
    }
    Ok(())
}

/// The bound on the summed size of every profile's inclusion closure
/// (PROF-42): the work `--all-profiles` and `review`'s lint can be made to do.
const MAX_CLOSURE_TOTAL: usize = 1_000_000;

/// Whether the closures of `table`'s profiles, summed, exceed `limit`. Stops
/// as soon as they do, so the check itself is bounded by `limit`.
fn closures_exceed(table: &ProfileTable, limit: usize) -> bool {
    // The inclusion graph by index, built once, so each step of the walk is
    // a vector lookup rather than a member parse.
    let index: BTreeMap<&str, usize> = table
        .keys()
        .enumerate()
        .map(|(i, k)| (k.as_str(), i))
        .collect();
    let edges: Vec<Vec<usize>> = table
        .keys()
        .map(|k| {
            includes(table, k)
                .filter_map(|p| index.get(p.as_str()).copied())
                .collect()
        })
        .collect();
    // `seen[p] == root + 1` marks `p` visited in `root`'s walk.
    let mut seen = vec![0usize; edges.len()];
    let mut todo: Vec<usize> = Vec::new();
    let mut total = 0usize;
    for root in 0..edges.len() {
        todo.push(root);
        while let Some(p) = todo.pop() {
            if seen[p] == root + 1 {
                continue;
            }
            seen[p] = root + 1;
            total += 1;
            if total > limit {
                return true;
            }
            todo.extend(&edges[p]);
        }
    }
    false
}

/// The profiles `name` includes directly, in declaration order. Unparseable
/// members are skipped (a validated table has none).
fn includes<'a>(table: &'a ProfileTable, name: &str) -> impl Iterator<Item = String> + 'a {
    table
        .get(name)
        .into_iter()
        .flatten()
        .filter_map(|raw| match parse_member(raw) {
            Ok(Member::Profile(p)) => Some(p),
            _ => None,
        })
}

/// The first inclusion cycle in `table`, as the path that closes it
/// (`["full", "basic", "full"]`), or `None` (PROF-4). Depth-first, keys in
/// table order, so the reported cycle is deterministic. Iterative with an
/// explicit stack: a source-controlled inclusion chain can be as deep as the
/// metadata size cap allows, which would overflow a recursive walk.
fn find_cycle(table: &ProfileTable) -> Option<Vec<String>> {
    // The path from the root to the current node, and each node's position on it.
    let mut path: Vec<String> = Vec::new();
    let mut on_path: BTreeMap<String, usize> = BTreeMap::new();
    // One frame per path entry: the included profiles still to visit, reversed.
    let mut frames: Vec<Vec<String>> = Vec::new();
    let mut done: BTreeSet<String> = BTreeSet::new();
    for root in table.keys() {
        let mut next = Some(root.clone());
        loop {
            if let Some(node) = next.take() {
                if let Some(&at) = on_path.get(&node) {
                    let mut cycle = path[at..].to_vec();
                    cycle.push(node);
                    return Some(cycle);
                }
                if !done.contains(&node) && table.contains_key(&node) {
                    let mut todo: Vec<String> = includes(table, &node).collect();
                    todo.reverse();
                    on_path.insert(node.clone(), path.len());
                    path.push(node);
                    frames.push(todo);
                }
            }
            let Some(todo) = frames.last_mut() else { break };
            match todo.pop() {
                Some(child) => next = Some(child),
                None => {
                    frames.pop();
                    let node = path.pop().expect("a frame per path entry");
                    on_path.remove(&node);
                    done.insert(node);
                }
            }
        }
    }
    None
}

/// Every profile reachable from `name` by inclusion, `name` itself included.
/// Guarded by the visited set, so it terminates on an unvalidated table too.
fn closure(table: &ProfileTable, name: &str) -> BTreeSet<String> {
    let mut seen = BTreeSet::new();
    let mut todo = vec![name.to_string()];
    while let Some(p) = todo.pop() {
        if !table.contains_key(&p) || !seen.insert(p.clone()) {
            continue;
        }
        todo.extend(includes(table, &p));
    }
    seen
}

/// A consumer's profile selection, from the flags (PROF-9..11) or a curator
/// entry (PROF-26).
#[derive(Debug, Clone, Default)]
pub struct Selection {
    /// Enable `default` when the source declares it (false under
    /// `--no-default-profile` / `default-profile = false`, PROF-10).
    pub include_default: bool,
    /// Profiles named with `--profile` / `profiles = [...]` (PROF-9).
    pub named: Vec<String>,
    /// `--all-profiles` (PROF-11).
    pub all: bool,
}

impl Selection {
    /// The selection a curator's `[discover].sources` entry directs (PROF-26):
    /// its `profiles` as `--profile`, and `default-profile = false` as
    /// `--no-default-profile`. Names were syntax-checked by
    /// [`crate::discovery::mindfile::NestedSource::validate`].
    pub fn from_nested(entry: &crate::discovery::mindfile::NestedSource) -> Selection {
        Selection {
            include_default: entry.default_profile.unwrap_or(true),
            named: entry.profiles.clone().unwrap_or_default(),
            all: false,
        }
    }

    /// Whether it enables no profile, whatever the source declares.
    // spec: PROF-10
    pub fn is_nothing(&self) -> bool {
        !self.include_default && self.named.is_empty() && !self.all
    }
}

/// The profile flags set on a `meld`/`learn`, spelled as typed, in a fixed
/// order (PROF-8 names the first in its usage error).
pub fn flags_given(names: &[String], no_default: bool, all: bool) -> Vec<&'static str> {
    let mut flags = Vec::new();
    if !names.is_empty() {
        flags.push("--profile");
    }
    if no_default {
        flags.push("--no-default-profile");
    }
    if all {
        flags.push("--all-profiles");
    }
    flags
}

/// Parse `--profile` values (PROF-9, PROF-14): each value may be a
/// comma-separated list; names are trimmed and deduped in first-seen order.
/// A malformed name (including an empty segment) is `InvalidProfileName`, a
/// pure syntax check that runs before any clone.
pub fn parse_cli_names(values: &[String]) -> Result<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    for value in values {
        for part in value.split(',') {
            let name = part.trim();
            if let Some(reason) = name_problem(name) {
                return Err(MindError::InvalidProfileName {
                    name: name.to_string(),
                    reason: format!("it {reason}"),
                });
            }
            if !out.iter().any(|n| n == name) {
                out.push(name.to_string());
            }
        }
    }
    Ok(out)
}

/// The enabled set for `selection` against the source's table, sorted and
/// deduped (PROF-7, PROF-9..11). `default` is enabled only when the table
/// declares it and `include_default` holds; `all` enables every declared
/// profile. A named profile the table does not declare is `ProfileNotFound`
/// listing the declared ones (PROF-14).
pub fn enabled_set(
    table: Option<&ProfileTable>,
    selection: &Selection,
    source_name: &str,
) -> Result<Vec<String>> {
    enabled_with(table, selection, |name, declared| {
        MindError::ProfileNotFound {
            profile: name.to_string(),
            source_name: source_name.to_string(),
            declared,
        }
    })
}

/// [`enabled_set`] for a curator's `[discover].sources` entry (PROF-26): an
/// undeclared profile name is `BadReference` naming the curator, the profile,
/// and the nested source, rather than the consumer-facing `ProfileNotFound`.
pub fn enabled_set_for_curator(
    table: Option<&ProfileTable>,
    selection: &Selection,
    source_name: &str,
    curator: &str,
) -> Result<Vec<String>> {
    enabled_with(table, selection, |name, _| MindError::BadReference {
        item: format!("curator '{}' [discover].sources entry", strip_ansi(curator)),
        referent: format!("profile '{}'", strip_ansi(name)),
        reason: BadRefReason::NoMatch,
        in_source: strip_ansi(source_name),
    })
}

fn enabled_with(
    table: Option<&ProfileTable>,
    selection: &Selection,
    undeclared: impl Fn(&str, Vec<String>) -> MindError,
) -> Result<Vec<String>> {
    let empty = ProfileTable::new();
    let table = table.unwrap_or(&empty);
    let mut out: BTreeSet<String> = BTreeSet::new();
    if selection.include_default && table.contains_key(DEFAULT) {
        out.insert(DEFAULT.to_string());
    }
    if selection.all {
        out.extend(table.keys().cloned());
    }
    for name in &selection.named {
        if !table.contains_key(name) {
            return Err(undeclared(name, table.keys().cloned().collect()));
        }
        out.insert(name.clone());
    }
    Ok(out.into_iter().collect())
}

/// The bare `kind:name` key of a catalog item.
fn bare_key(item: &CatalogItem) -> String {
    format!("{}:{}", item.kind.as_str(), item.name)
}

/// The expansion of an enabled set (PROF-5): each bare `kind:name` key it
/// reaches, mapped to the ENABLED profiles it came through. A key reached via
/// an included profile is attributed to the enabled profile that included it
/// (enabling `full`, which includes `basic`, tags `basic`'s items `full`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Expansion {
    pub keys: BTreeMap<String, BTreeSet<String>>,
}

impl Expansion {
    /// The expanded keys, sorted.
    pub fn key_list(&self) -> Vec<String> {
        self.keys.keys().cloned().collect()
    }
}

/// Expand `enabled` against `items` (PROF-1, PROF-3, PROF-5). Only items whose
/// `source` is `source_name` are considered, matched by BARE name, so a
/// profile never reaches past the source's own offer. An exact member that
/// matches nothing is `BadReference` naming the profile that lists it; a glob
/// that matches nothing is fine. An enabled name the table does not declare
/// contributes nothing (reporting it is the caller's, PROF-24).
pub fn expand(
    table: &ProfileTable,
    enabled: &[String],
    items: &[CatalogItem],
    source_name: &str,
) -> Result<Expansion> {
    let own: Vec<&CatalogItem> = items.iter().filter(|i| i.source == source_name).collect();
    let mut out = Expansion::default();
    // Each profile's own members are matched once, however many enabled roots
    // reach it (`--all-profiles` on a long inclusion chain reaches most
    // profiles from most roots).
    let mut direct: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for root in enabled {
        for profile in closure(table, root) {
            if !direct.contains_key(&profile) {
                let keys = direct_keys(table, &profile, &own, source_name)?;
                direct.insert(profile.clone(), keys);
            }
            for key in &direct[&profile] {
                out.keys
                    .entry(key.clone())
                    .or_default()
                    .insert(root.clone());
            }
        }
    }
    Ok(out)
}

/// The bare keys `profile`'s own (non-inclusion) members match among `own`.
/// An exact member that matches nothing is `BadReference` (PROF-5).
fn direct_keys(
    table: &ProfileTable,
    profile: &str,
    own: &[&CatalogItem],
    source_name: &str,
) -> Result<Vec<String>> {
    let mut keys = Vec::new();
    for raw in &table[profile] {
        let Ok(member) = parse_member(raw) else {
            continue;
        };
        if matches!(member, Member::Profile(_)) {
            continue;
        }
        let before = keys.len();
        keys.extend(
            own.iter()
                .filter(|i| member.matches(i))
                .map(|i| bare_key(i)),
        );
        if keys.len() == before && matches!(member, Member::Item { glob: None, .. }) {
            // spec: PROF-5
            return Err(MindError::BadReference {
                item: format!("profile '{profile}'"),
                referent: strip_ansi(raw),
                reason: BadRefReason::NoMatch,
                in_source: strip_ansi(source_name),
            });
        }
    }
    Ok(keys)
}

/// Problems in a profile table against a catalog, collected rather than
/// failing on the first (PROF-30, for `review`). Pairs are `(profile, member
/// as written)`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProfileLint {
    /// Exact item members naming an item the source does not offer (hard).
    pub missing_exact: Vec<(String, String)>,
    /// Glob members (and `*`) matching nothing (advisory,
    /// `empty-profile-member`).
    pub empty_globs: Vec<(String, String)>,
    /// Profiles whose whole expansion is empty (advisory, `empty-profile`).
    pub empty_profiles: Vec<String>,
}

/// Lint `table` against the source's items (PROF-30). Tolerates an
/// unvalidated table: unparseable members are skipped (the PROF-2..4 findings
/// come from [`validate_table`]).
pub fn lint(table: &ProfileTable, items: &[CatalogItem], source_name: &str) -> ProfileLint {
    let own: Vec<&CatalogItem> = items.iter().filter(|i| i.source == source_name).collect();
    let mut out = ProfileLint::default();
    // Per profile, whether its own (non-inclusion) members matched anything.
    let mut direct_hit: BTreeMap<&str, bool> = BTreeMap::new();
    for (profile, members) in table {
        let mut any = false;
        for raw in members {
            let Ok(member) = parse_member(raw) else {
                continue;
            };
            if matches!(member, Member::Profile(_)) {
                continue;
            }
            let hit = own.iter().any(|i| member.matches(i));
            any |= hit;
            if !hit {
                let pair = (profile.clone(), raw.clone());
                match member {
                    Member::Item { glob: None, .. } => out.missing_exact.push(pair),
                    _ => out.empty_globs.push(pair),
                }
            }
        }
        direct_hit.insert(profile, any);
    }
    // A profile's expansion is non-empty when it reaches a profile whose own
    // members matched. Walk the inclusion edges backward from every such
    // profile once, rather than taking each profile's closure (quadratic on a
    // long inclusion chain).
    let mut included_by: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for profile in table.keys() {
        for child in includes(table, profile) {
            included_by.entry(child).or_default().push(profile);
        }
    }
    let mut reached: BTreeSet<&str> = BTreeSet::new();
    let mut todo: Vec<&str> = direct_hit
        .iter()
        .filter(|(_, hit)| **hit)
        .map(|(p, _)| *p)
        .collect();
    while let Some(p) = todo.pop() {
        if reached.insert(p)
            && let Some(parents) = included_by.get(p)
        {
            todo.extend(parents.iter().copied());
        }
    }
    for profile in table.keys() {
        if !reached.contains(profile.as_str()) {
            out.empty_profiles.push(profile.clone());
        }
    }
    out
}

/// How a fresh expansion differs from a source's snapshot (PROF-21, PROF-22).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SnapshotDiff {
    /// Keys in the expansion and not in the snapshot, with the profiles each
    /// came through: pending additions (PROF-21).
    pub additions: Vec<(String, BTreeSet<String>)>,
    /// Keys in the snapshot that left the expansion (PROF-22).
    pub departures: Vec<String>,
}

/// Diff `snapshot` against `expansion` (PROF-21..23). A key the consumer
/// forgot is still in the snapshot, so it is never an addition while it
/// remains a member (PROF-23).
pub fn diff(snapshot: &[String], expansion: &Expansion) -> SnapshotDiff {
    let snap: BTreeSet<&str> = snapshot.iter().map(String::as_str).collect();
    let additions = expansion
        .keys
        .iter()
        .filter(|(k, _)| !snap.contains(k.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let departures = snap
        .into_iter()
        .filter(|k| !expansion.keys.contains_key(*k))
        .map(str::to_string)
        .collect();
    SnapshotDiff {
        additions,
        departures,
    }
}

/// Carry the install reasons of `previous` onto `fresh` (PROF-20): the
/// install path builds a new manifest entry on every (re)install, so a caller
/// replacing an existing entry calls this before [`tag_reasons`] to keep what
/// the old entry recorded.
pub fn carry_reasons(fresh: &mut InstalledItem, previous: &InstalledItem) {
    fresh.profiles = previous.profiles.clone();
    fresh.explicit = previous.explicit;
}

/// Record that `item` was installed for `profiles` (PROF-20), unioning the
/// names into its reasons.
///
/// `pre_existing` says whether the item was already installed before this
/// profile install touched it (the caller knows; the entry alone cannot tell
/// a fresh install from a by-name one, both having no reasons). A pre-existing
/// item with no reasons was installed by name or before profiles existed, so
/// it is marked explicit first: enabling a profile must not make a
/// hand-installed item removable by disabling that profile later (PROF-25).
pub fn tag_reasons(item: &mut InstalledItem, profiles: &BTreeSet<String>, pre_existing: bool) {
    if profiles.is_empty() {
        return;
    }
    if pre_existing && item.profiles.is_empty() {
        item.explicit = true;
    }
    let mut set: BTreeSet<String> = item.profiles.drain(..).collect();
    set.extend(profiles.iter().cloned());
    item.profiles = set.into_iter().collect();
}

/// A by-name `learn` of `item` (PROF-20): mark it explicit, keeping its
/// profile names. An item with no profile reasons is already explicit
/// ([`InstalledItem::is_explicit`]), so the flag is left unset there to keep
/// the manifest entry unchanged.
pub fn mark_explicit(item: &mut InstalledItem) {
    if !item.profiles.is_empty() {
        item.explicit = true;
    }
}

/// Record an applied profile install on `source` (PROF-16, PROF-19): union
/// `enabled` into its recorded set and `applied_keys` into its snapshot, both
/// kept sorted. Pass only the keys actually installed or already present: a
/// declined addition stays out of the snapshot so it is offered again
/// (PROF-21).
pub fn record_applied(source: &mut Source, enabled: &[String], applied_keys: &[String]) {
    let union = |cur: Option<Vec<String>>, add: &[String]| -> Vec<String> {
        let mut set: BTreeSet<String> = cur.unwrap_or_default().into_iter().collect();
        set.extend(add.iter().cloned());
        set.into_iter().collect()
    };
    source.profiles = Some(union(source.profiles.take(), enabled));
    source.profile_snapshot = Some(union(source.profile_snapshot.take(), applied_keys));
}

/// Record a profile install that replaces `source`'s enabled set (PROF-40,
/// PROF-41): the recorded set becomes exactly `enabled`, and the snapshot
/// keeps the keys still in `expansion_keys` plus `applied_keys`, so a member
/// the consumer forgot stays out of the offer (PROF-23) while a key that left
/// the expansion is dropped. An empty `enabled` clears both fields, as
/// disabling the last profile does (PROF-25).
pub fn record_replaced(
    source: &mut Source,
    enabled: &[String],
    expansion_keys: &[String],
    applied_keys: &[String],
) {
    if enabled.is_empty() {
        source.profiles = None;
        source.profile_snapshot = None;
        return;
    }
    let mut snapshot: BTreeSet<String> = source
        .profile_snapshot
        .take()
        .unwrap_or_default()
        .into_iter()
        .filter(|k| expansion_keys.contains(k))
        .collect();
    snapshot.extend(applied_keys.iter().cloned());
    let set: BTreeSet<String> = enabled.iter().cloned().collect();
    source.profiles = Some(set.into_iter().collect());
    source.profile_snapshot = Some(snapshot.into_iter().collect());
}

/// Drop the profile names not in `enabled` from `item`'s reasons when at
/// least one enabled name remains (PROF-40). An item none of whose reasons is
/// enabled keeps them, so it is still recognized as installed for profiles
/// and stays a leftover candidate (PROF-37), as PROF-25 keeps the reasons of
/// an item kept for a dependent.
pub fn strip_disabled_reasons(item: &mut InstalledItem, enabled: &[String]) {
    if item.profiles.iter().any(|p| enabled.contains(p)) {
        item.profiles.retain(|p| enabled.contains(p));
    }
}

/// The leftover candidates among one source's installed items (PROF-37): each
/// installed for profiles (PROF-20), not marked explicit, still offered by
/// the source (`offered`, bare `kind:name` keys; an item the source no longer
/// offers is a dropped item, CLI-245, not a leftover), and outside
/// `expansion`, the source's enabled set expanded against its catalog. The
/// caller then keeps any candidate another installed item depends on
/// (DEP-60). Returns manifest keys, sorted.
pub fn leftover_candidates(
    items_of_source: &[&InstalledItem],
    offered: &BTreeSet<String>,
    expansion: &Expansion,
) -> Vec<String> {
    let mut out: Vec<String> = items_of_source
        .iter()
        .filter(|m| !m.profiles.is_empty() && !m.is_explicit())
        .filter(|m| {
            let bare = format!("{}:{}", m.kind.as_str(), m.bare_name);
            offered.contains(&bare) && !expansion.keys.contains_key(&bare)
        })
        .map(|m| m.key().into())
        .collect();
    out.sort();
    out
}

/// What disabling one profile does (PROF-25), computed by [`disable_plan`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DisablePlan {
    /// Whether the profile was in the source's recorded set at all. When
    /// false the plan is a no-op and the caller decides how to report it.
    pub was_enabled: bool,
    /// The recorded set after the disable; `None` when nothing stays enabled,
    /// which also clears the snapshot (the source stops being
    /// profile-tracked).
    pub remaining_enabled: Option<Vec<String>>,
    /// Manifest keys of items whose every recorded reason is now disabled and
    /// that are not explicit: forget candidates (subject to DEP-60, the
    /// caller's check).
    pub removable: Vec<String>,
    /// Manifest keys of kept items that lose some reasons, with their new
    /// reason list.
    pub strip: Vec<(String, Vec<String>)>,
    /// The snapshot after the disable: the remaining expansion's keys, or
    /// `None` alongside `remaining_enabled == None`.
    pub new_snapshot: Option<Vec<String>>,
}

/// Plan disabling profile `name` on `source` (PROF-25). `items_of_source` are
/// the source's manifest entries; `remaining_expansion` is [`expand`] of the
/// remaining enabled set (the caller computes it against the current catalog).
pub fn disable_plan(
    source: &Source,
    items_of_source: &[&InstalledItem],
    name: &str,
    remaining_expansion: &Expansion,
) -> DisablePlan {
    let current: Vec<String> = source.profiles.clone().unwrap_or_default();
    if !source.is_profile_tracked() || !current.iter().any(|p| p == name) {
        return DisablePlan {
            was_enabled: false,
            remaining_enabled: source.profiles.clone(),
            removable: Vec::new(),
            strip: Vec::new(),
            new_snapshot: source.profile_snapshot.clone(),
        };
    }
    let remaining: Vec<String> = current.into_iter().filter(|p| p != name).collect();
    let mut plan = DisablePlan {
        was_enabled: true,
        ..DisablePlan::default()
    };
    for item in items_of_source {
        if item.profiles.is_empty() {
            continue;
        }
        let kept: Vec<String> = item
            .profiles
            .iter()
            .filter(|p| remaining.contains(p))
            .cloned()
            .collect();
        if kept.len() == item.profiles.len() {
            continue;
        }
        let key: String = item.key().into();
        if kept.is_empty() && !item.is_explicit() {
            plan.removable.push(key);
        } else {
            plan.strip.push((key, kept));
        }
    }
    if remaining.is_empty() {
        plan.remaining_enabled = None;
        plan.new_snapshot = None;
    } else {
        plan.remaining_enabled = Some(remaining);
        plan.new_snapshot = Some(remaining_expansion.key_list());
    }
    plan
}

/// Refuse profile flags on an item link (PROF-8): `flags` are the profile
/// flags the consumer set, spelled as typed (`--profile`, ...). The first one
/// is named in the error.
pub fn reject_on_item_link(flags: &[&str]) -> Result<()> {
    match flags.first() {
        Some(flag) => Err(MindError::ProfileFlagOnItemLink {
            flag: (*flag).to_string(),
        }),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests;
