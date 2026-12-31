#![cfg(test)]

use super::*;
use crate::hash::hash_path;
use crate::paths::Paths;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Instant;

#[test]
fn an_off_screen_stale_flag_is_reused_until_the_slow_interval() {
    // spec: TUI-87
    let key: StaleKey = (
        "skill:a".into(),
        "h".into(),
        "a".into(),
        PathBuf::from("/x"),
        "a".into(),
    );
    let (mut prev, mut next) = Default::default();
    let t0 = Instant::now();
    let none = std::collections::HashSet::new();
    let off = Refresh::Focused(&none);
    let shown = std::collections::HashSet::from(["src".to_string()]);
    let on = Refresh::Focused(&shown);
    let mut run = |refresh, now, value: bool| {
        let prev_map: &mut std::collections::HashMap<_, _> = &mut prev;
        let next_map: &mut std::collections::HashMap<_, _> = &mut next;
        let got = tiered_stale(
            (prev_map, next_map),
            key.clone(),
            refresh,
            "src",
            now,
            || value,
        );
        std::mem::swap(prev_map, next_map);
        next_map.clear();
        got
    };
    assert!(!run(off, t0, false), "no previous flag: computed");
    let soon = t0 + std::time::Duration::from_secs(1);
    assert!(!run(off, soon, true), "off screen: reused");
    assert!(run(on, soon, true), "on screen: recomputed");
    let later = soon + OFF_SCREEN_REFRESH;
    assert!(run(off, soon, false), "off screen: reused again");
    assert!(
        !run(off, later, false),
        "off screen, interval passed: recomputed"
    );
    assert!(run(Refresh::All, later, true), "a full load recomputes");
}

static COUNTER: AtomicU32 = AtomicU32::new(0);

fn temp_paths() -> (Paths, std::path::PathBuf) {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let base = std::env::temp_dir().join(format!("mind-tui-data-{}-{n}", std::process::id()));
    let paths = Paths::new(base.join("mind"), base.join("claude"));
    (paths, base)
}

/// Write `files` (relative path, content) into a fresh git repo under
/// `base`, commit it, and meld it into `paths`. Returns the repo dir.
fn meld_fixture(paths: &Paths, base: &std::path::Path, files: &[(&str, &str)]) -> PathBuf {
    meld_fixture_pinned(paths, base, files, crate::commands::PinRequest::None)
}

/// [`meld_fixture`] with a pin. `PinRequest::None` leaves the local source
/// linked (CLI-27); `Freeze(None)` clones it.
fn meld_fixture_pinned(
    paths: &Paths,
    base: &std::path::Path,
    files: &[(&str, &str)],
    pin: crate::commands::PinRequest,
) -> PathBuf {
    use std::process::Command;

    let src = base.join("fixture-source");
    for (rel, content) in files {
        let file = src.join(rel);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, content).unwrap();
    }
    let git = |args: &[&str]| {
        Command::new("git")
            .args(args)
            .current_dir(&src)
            .output()
            .expect("git");
    };
    git(&["-c", "init.defaultBranch=main", "init", "-q"]);
    git(&["config", "user.email", "t@t"]);
    git(&["config", "user.name", "t"]);
    git(&["add", "-A"]);
    git(&["commit", "-qm", "initial"]);

    crate::commands::meld(
        paths,
        src.to_str().unwrap(),
        crate::commands::MeldOptions {
            pin,
            ..Default::default()
        },
    )
    .expect("meld");
    src
}

/// A full load's scan pass ([`Refresh::All`]) against `slot`, or the first
/// source's error.
fn scan_all(
    slot: &mut Option<ScanCache>,
    paths: &Paths,
    registry: &Registry,
) -> Result<Vec<std::sync::Arc<SourceScan>>> {
    match scan_catalog_with(slot, paths, registry, Refresh::All, Instant::now()) {
        (scans, unread) if unread.is_empty() => Ok(scans),
        (_, mut unread) => Err(unread.remove(0).1),
    }
}

fn skill_names(scans: &[std::sync::Arc<SourceScan>]) -> Vec<String> {
    let mut names: Vec<String> = scans
        .iter()
        .flat_map(|s| s.items.iter().map(|i| i.name.clone()))
        .collect();
    names.sort();
    names
}

#[test]
fn a_cloned_source_is_rescanned_only_when_its_record_changes() {
    // spec: TUI-85 TUI-15
    let (paths, base) = temp_paths();
    crate::paths::mkdir_p(&paths.mind_home).unwrap();
    meld_fixture_pinned(
        &paths,
        &base,
        &[("skills/a/SKILL.md", "---\ndescription: a\n---\n# a\n")],
        crate::commands::PinRequest::Freeze(None),
    );
    let mut registry = Registry::load(&paths).unwrap();
    assert!(!registry.sources[0].is_linked(), "fixture must be a clone");
    let mut slot = None;
    let first = scan_all(&mut slot, &paths, &registry).unwrap();
    assert_eq!(skill_names(&first), ["a"]);

    // A skill appearing in the clone without a registry change is not
    // picked up: the cached scan is served as-is.
    let clone = registry.sources[0].clone_dir(&paths);
    std::fs::create_dir_all(clone.join("skills/b")).unwrap();
    std::fs::write(clone.join("skills/b/SKILL.md"), "# b\n").unwrap();
    let second = scan_all(&mut slot, &paths, &registry).unwrap();
    assert!(std::sync::Arc::ptr_eq(&first[0], &second[0]));
    assert_eq!(skill_names(&second), ["a"]);

    // A changed record (what a sync that moved the commit writes) re-scans.
    registry.sources[0].commit = Some("0".repeat(40));
    let third = scan_all(&mut slot, &paths, &registry).unwrap();
    assert_eq!(skill_names(&third), ["a", "b"]);

    // A different home never reuses another home's scans: it scans its own
    // (empty) sources tree, which here fails, instead of serving `third`.
    let (other, other_base) = temp_paths();
    let fourth = scan_all(&mut slot, &other, &registry);
    assert!(!fourth.is_ok_and(|s| std::sync::Arc::ptr_eq(&s[0], &third[0])));
    cleanup(&base);
    cleanup(&other_base);
}

#[test]
fn a_source_that_fails_to_scan_keeps_the_others_cached() {
    // spec: TUI-85
    let (paths, base) = temp_paths();
    crate::paths::mkdir_p(&paths.mind_home).unwrap();
    meld_fixture_pinned(
        &paths,
        &base,
        &[("skills/a/SKILL.md", "---\ndescription: a\n---\n# a\n")],
        crate::commands::PinRequest::Freeze(None),
    );
    let registry = Registry::load(&paths).unwrap();
    let mut slot = None;
    let first = scan_all(&mut slot, &paths, &registry).unwrap();

    // A second, cloned source whose clone is missing cannot be scanned.
    let mut broken = Registry::load(&paths).unwrap();
    let mut missing = broken.sources[0].clone();
    missing.name = format!("{}-missing", missing.name);
    missing.repo = format!("{}-missing", missing.repo);
    assert!(!missing.clone_dir(&paths).exists());
    broken.sources.push(missing);
    assert!(scan_all(&mut slot, &paths, &broken).is_err());

    let again = scan_all(&mut slot, &paths, &registry).unwrap();
    assert!(
        std::sync::Arc::ptr_eq(&first[0], &again[0]),
        "the healthy source's scan must survive the failed one"
    );
    cleanup(&base);
}

#[test]
fn a_source_that_fails_to_scan_is_reported_beside_the_others() {
    // spec: TUI-89
    let (paths, base) = temp_paths();
    crate::paths::mkdir_p(&paths.mind_home).unwrap();
    meld_fixture_pinned(
        &paths,
        &base,
        &[("skills/a/SKILL.md", "---\ndescription: a\n---\n# a\n")],
        crate::commands::PinRequest::Freeze(None),
    );
    let other = base.join("other");
    std::fs::create_dir_all(&other).unwrap();
    let src = meld_fixture(
        &paths,
        &other,
        &[("skills/b/SKILL.md", "---\ndescription: b\n---\n# b\n")],
    );
    let name = Registry::load(&paths)
        .unwrap()
        .sources
        .iter()
        .find(|s| s.is_linked())
        .unwrap()
        .name
        .clone();
    let names = |snap: &Snapshot| -> Vec<String> {
        snap.available.iter().map(|a| a.name.clone()).collect()
    };
    let snap = load(&paths).unwrap();
    assert_eq!(names(&snap), ["a", "b"]);
    assert!(snap.source_errors.is_empty());

    std::fs::write(src.join("mind.toml"), "broken\n").unwrap();
    let snap = load(&paths).unwrap();
    assert_eq!(names(&snap), ["a"]);
    let [(source, error)] = snap.source_errors.iter().collect::<Vec<_>>()[..] else {
        panic!("{:?}", snap.source_errors);
    };
    assert_eq!(*source, name);
    assert!(error.starts_with("invalid mind.toml at "), "{error}");
    assert!(!error.contains('\n'), "{error}");

    std::fs::remove_file(src.join("mind.toml")).unwrap();
    let snap = load(&paths).unwrap();
    assert_eq!(names(&snap), ["a", "b"], "read again once fixed");
    assert!(snap.source_errors.is_empty());
    cleanup(&base);
}

#[test]
fn a_linked_source_is_rescanned_on_every_full_load() {
    // spec: TUI-85
    let (paths, base) = temp_paths();
    crate::paths::mkdir_p(&paths.mind_home).unwrap();
    let src = meld_fixture(
        &paths,
        &base,
        &[("skills/a/SKILL.md", "---\ndescription: a\n---\n# a\n")],
    );
    let registry = Registry::load(&paths).unwrap();
    assert!(registry.sources[0].is_linked(), "fixture must be linked");
    let mut slot = None;
    let first = scan_all(&mut slot, &paths, &registry).unwrap();
    assert_eq!(skill_names(&first), ["a"]);

    std::fs::create_dir_all(src.join("skills/b")).unwrap();
    std::fs::write(src.join("skills/b/SKILL.md"), "# b\n").unwrap();
    let second = scan_all(&mut slot, &paths, &registry).unwrap();
    assert_eq!(skill_names(&second), ["a", "b"]);
    cleanup(&base);
}

#[test]
fn a_linked_source_off_screen_is_rescanned_on_the_slow_interval() {
    // spec: TUI-87
    let (paths, base) = temp_paths();
    crate::paths::mkdir_p(&paths.mind_home).unwrap();
    let src = meld_fixture(
        &paths,
        &base,
        &[("skills/a/SKILL.md", "---\ndescription: a\n---\n# a\n")],
    );
    let registry = Registry::load(&paths).unwrap();
    let name = registry.sources[0].name.clone();
    let add = |n: &str| {
        std::fs::create_dir_all(src.join("skills").join(n)).unwrap();
        std::fs::write(src.join("skills").join(n).join("SKILL.md"), "# x\n").unwrap();
    };
    let t0 = Instant::now();
    let mut slot = None;
    scan_catalog_with(&mut slot, &paths, &registry, Refresh::All, t0);
    add("b");

    // Off screen and younger than the interval: the scan is reused.
    let none = std::collections::HashSet::new();
    let off = Refresh::Focused(&none);
    let early = t0 + OFF_SCREEN_REFRESH - std::time::Duration::from_millis(1);
    let (s, _) = scan_catalog_with(&mut slot, &paths, &registry, off, early);
    assert_eq!(skill_names(&s), ["a"]);

    // On screen: re-scanned at once.
    let shown = std::collections::HashSet::from([name]);
    let on = Refresh::Focused(&shown);
    let (s, _) = scan_catalog_with(&mut slot, &paths, &registry, on, early);
    assert_eq!(skill_names(&s), ["a", "b"]);

    // Off screen again: due once the interval has passed since the last
    // scan, not since the first.
    add("c");
    let (s, _) = scan_catalog_with(&mut slot, &paths, &registry, off, t0 + OFF_SCREEN_REFRESH);
    assert_eq!(
        skill_names(&s),
        ["a", "b"],
        "the on-screen scan restarted the clock"
    );
    let late = early + OFF_SCREEN_REFRESH;
    let (s, _) = scan_catalog_with(&mut slot, &paths, &registry, off, late);
    assert_eq!(skill_names(&s), ["a", "b", "c"]);
    cleanup(&base);
}

fn cleanup(base: &std::path::Path) {
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn load_returns_empty_snapshot_on_fresh_home() {
    // spec: TUI-12 TUI-13 TUI-15
    let (paths, base) = temp_paths();
    crate::paths::mkdir_p(&paths.mind_home).unwrap();
    let snap = load(&paths).expect("load should succeed on fresh home");
    assert!(snap.installed.is_empty(), "fresh home: no installed items");
    assert!(snap.available.is_empty(), "fresh home: no available items");
    assert!(snap.unmanaged.is_empty(), "fresh home: no unmanaged items");
    assert!(snap.source_names.is_empty(), "fresh home: no sources");
    cleanup(&base);
}

#[test]
fn snapshot_carries_declared_and_enabled_profiles() {
    // spec: TUI-78 PROF-29 - each source declaring `[profiles]` gets its
    // declared names and its recorded enabled set; a source without
    // profiles gets no entry.
    let (paths, base) = temp_paths();
    crate::paths::mkdir_p(&paths.mind_home).unwrap();
    meld_fixture(
        &paths,
        &base,
        &[
            ("skills/a/SKILL.md", "---\ndescription: a\n---\n# a\n"),
            ("skills/b/SKILL.md", "---\ndescription: b\n---\n# b\n"),
            (
                "mind.toml",
                "[profiles]\nfull = [\"skill:b\"]\ndefault = [\"skill:a\"]\n",
            ),
        ],
    );
    let name = Registry::load(&paths).unwrap().sources[0].name.clone();
    let snap = load(&paths).unwrap();
    assert_eq!(
        snap.source_profiles.get(&name),
        Some(&SourceProfiles {
            declared: vec!["default".to_string(), "full".to_string()],
            enabled: vec![],
        })
    );

    let mut reg = Registry::load(&paths).unwrap();
    reg.sources[0].profiles = Some(vec!["full".to_string()]);
    reg.save(&paths).unwrap();
    let snap = load(&paths).unwrap();
    assert_eq!(
        snap.source_profiles[&name].enabled,
        vec!["full".to_string()]
    );
    cleanup(&base);
}

#[test]
fn a_marketplaces_plugins_are_each_named_as_a_namespace() {
    // spec: TUI-53 MKT-5
    let (paths, base) = temp_paths();
    crate::paths::mkdir_p(&paths.mind_home).unwrap();
    let skill = "---\ndescription: x\n---\n";
    meld_fixture(
        &paths,
        &base,
        &[
            (
                ".claude-plugin/marketplace.json",
                r#"{"name":"m","plugins":[{"name":"b","source":"./b"},{"name":"a","source":"./a"}]}"#,
            ),
            ("a/skills/one/SKILL.md", skill),
            ("b/skills/two/SKILL.md", skill),
            ("b/skills/three/SKILL.md", skill),
        ],
    );
    let snap = load(&paths).unwrap();
    let name = snap.source_names[0].clone();
    assert_eq!(snap.source_namespaces[&name].as_deref(), Some("b, a"));
    // spec: MKT-10
    assert_eq!(snap.source_origins[&name], "claude-marketplace");
    cleanup(&base);
}

#[test]
fn a_plugins_origin_carries_its_version() {
    // spec: MKT-10 MKT-6 TUI-60
    let (paths, base) = temp_paths();
    crate::paths::mkdir_p(&paths.mind_home).unwrap();
    meld_fixture(
        &paths,
        &base,
        &[
            (
                ".claude-plugin/plugin.json",
                r#"{"name":"p","version":"1.2.0"}"#,
            ),
            ("skills/one/SKILL.md", "---\ndescription: x\n---\n"),
        ],
    );
    let mut reg = Registry::load(&paths).unwrap();
    let name = reg.sources[0].name.clone();
    assert_eq!(
        load(&paths).unwrap().source_origins[&name],
        "claude-plugin 1.2.0"
    );

    // The registry is a file anyone can edit.
    reg.sources[0].plugin_version = Some("1\u{1b}[31m.3".to_string());
    reg.save(&paths).unwrap();
    assert_eq!(
        load(&paths).unwrap().source_origins[&name],
        "claude-plugin 1.3"
    );
    cleanup(&base);
}

#[test]
fn snapshot_has_no_profiles_entry_for_a_plain_source() {
    // spec: TUI-78 - no `[profiles]`, no entry.
    let (paths, base) = temp_paths();
    crate::paths::mkdir_p(&paths.mind_home).unwrap();
    meld_fixture(
        &paths,
        &base,
        &[("skills/a/SKILL.md", "---\ndescription: a\n---\n# a\n")],
    );
    let snap = load(&paths).unwrap();
    assert!(snap.source_profiles.is_empty());
    // spec: MKT-10 - nor an origin.
    assert!(snap.source_origins.is_empty());
    cleanup(&base);
}

#[test]
fn try_poll_succeeds_when_no_exclusive_lock_held() {
    // spec: TUI-15 TUI-25
    let (paths, base) = temp_paths();
    crate::paths::mkdir_p(&paths.mind_home).unwrap();
    let snap = try_poll(&paths);
    assert!(
        snap.is_some(),
        "try_poll should succeed when no exclusive lock is held"
    );
    cleanup(&base);
}

#[test]
fn a_poll_that_recovers_says_so_in_its_snapshot() {
    // spec: TUI-95 LIFE-61 - not on the screen the TUI draws on.
    let (paths, base) = temp_paths();
    crate::paths::mkdir_p(&paths.mind_home).unwrap();
    let journal = paths.mind_home.join(".tx-journal.json");
    std::fs::write(
        &journal,
        r#"{"version": 1, "decision": "Preparing", "intents": []}"#,
    )
    .unwrap();
    let snap = try_poll(&paths).expect("no one holds the lock");
    assert_eq!(
        snap.recovered,
        ["rolled back an interrupted change to installed items"]
    );
    assert!(!journal.exists());
    let next = try_poll(&paths).expect("no one holds the lock");
    assert!(next.recovered.is_empty());
    cleanup(&base);
}

#[test]
fn try_poll_returns_none_when_exclusive_lock_held() {
    // spec: TUI-25 (non-blocking poll skips while mutation holds exclusive lock)
    use fd_lock::RwLock;
    use std::fs::OpenOptions;

    let (paths, base) = temp_paths();
    crate::paths::mkdir_p(&paths.mind_home).unwrap();

    // Hold an exclusive lock on the lock file directly.
    let lock_path = paths.lock_file();
    std::fs::write(&lock_path, b"").unwrap();
    let f = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&lock_path)
        .unwrap();
    let mut raw_lock = RwLock::new(f);
    let _excl = raw_lock.write().expect("acquire exclusive lock");

    // try_poll must return None (non-blocking, skips under exclusive lock).
    let snap = try_poll(&paths);
    assert!(
        snap.is_none(),
        "try_poll must return None when exclusive lock is held"
    );
    drop(_excl);
    cleanup(&base);
}

// spec: TUI-72
#[test]
fn memoized_hash_matches_hash_path_and_refreshes_on_change() {
    // The memo must be transparent: the value it returns is always the value
    // `hash_path` would return, both on the cold path and on a memo hit, and
    // it must pick up a content change rather than serving a stale hash.
    let (paths, base) = temp_paths();
    crate::paths::mkdir_p(&paths.mind_home).unwrap();
    let item = base.join("item");
    crate::paths::mkdir_p(&item).unwrap();
    std::fs::write(item.join("SKILL.md"), b"v1").unwrap();

    // Cold: computes and caches.
    let first = memoized_hash(&item, &crate::ignore::IgnoreSet::default()).expect("hash");
    assert_eq!(
        first,
        hash_path(&item).unwrap(),
        "cold value must be correct"
    );
    // Warm: served from the memo, same value.
    let second = memoized_hash(&item, &crate::ignore::IgnoreSet::default()).expect("hash");
    assert_eq!(second, first, "a memo hit must return the same hash");

    // Content change (also a size change): the fingerprint moves, so the
    // memo must recompute rather than serve the cached value.
    std::fs::write(item.join("SKILL.md"), b"v2 is longer than v1").unwrap();
    let after = memoized_hash(&item, &crate::ignore::IgnoreSet::default()).expect("hash");
    assert_ne!(after, first, "a content change must invalidate the memo");
    assert_eq!(
        after,
        hash_path(&item).unwrap(),
        "the refreshed value must equal a direct hash_path"
    );

    cleanup(&base);
}

// spec: TUI-72
#[test]
fn memoized_hash_detects_same_size_content_change() {
    // M3(d): the test above only edits content in a way that also changes
    // SIZE. A same-size rewrite (mtime advances, size does not) exercises
    // the other half of the fingerprint and must still invalidate the memo.
    let (paths, base) = temp_paths();
    crate::paths::mkdir_p(&paths.mind_home).unwrap();
    let item = base.join("item-same-size");
    crate::paths::mkdir_p(&item).unwrap();
    std::fs::write(item.join("SKILL.md"), b"aaaaa").unwrap();

    let first = memoized_hash(&item, &crate::ignore::IgnoreSet::default()).expect("hash");
    std::fs::write(item.join("SKILL.md"), b"bbbbb").unwrap();
    let after = memoized_hash(&item, &crate::ignore::IgnoreSet::default()).expect("hash");
    assert_ne!(
        first, after,
        "a same-size content rewrite must invalidate the memo"
    );
    assert_eq!(
        after,
        hash_path(&item).unwrap(),
        "the refreshed memo value must equal a direct hash_path"
    );

    cleanup(&base);
}

// spec: TUI-72
#[test]
fn fitting_the_memo_grows_capacity_past_a_large_catalog() {
    // The property that matters is that capacity TRACKS the catalog, not
    // that it equals any particular number. `load_inner` hashes every
    // installed item once per tick in a stable order, so the memo sees a
    // cyclic sequential scan: at N items over capacity C the LRU evicts
    // exactly what the next tick wants first and the hit rate goes to ~0,
    // re-reading every tree every second. A fixed capacity makes that
    // regime reachable by installing more items; deriving it from the live
    // set does not.
    let mut memo = new_hash_memo(HASH_MEMO_FLOOR);
    let many: std::collections::HashSet<PathBuf> = (0..5000)
        .map(|i| PathBuf::from(format!("/fake/item-{i}")))
        .collect();
    fit_memo(&mut memo, &many, many.len());

    let capacity = memo.capacity();
    assert!(
        capacity >= many.len(),
        "capacity must cover the catalog ({} items), got {capacity}: below \
             it the memo does not degrade, it stops working",
        many.len()
    );

    // Shrinking back gives the capacity up rather than holding a peak for
    // the rest of the session, and still never drops below the floor.
    fit_memo(&mut memo, &std::collections::HashSet::new(), 0);
    let shrunk = memo.capacity();
    assert_eq!(
        shrunk, HASH_MEMO_FLOOR,
        "an empty catalog must return the memo to the floor, not keep the \
             capacity a since-uninstalled set once needed"
    );
    assert!(
        shrunk < capacity,
        "the shrink must actually reduce the bound ({capacity} -> {shrunk})"
    );
}

// spec: TUI-72
#[test]
fn fitting_the_memo_drops_entries_whose_path_left_the_catalog() {
    // A dead path (its source unmelded, or the item removed upstream)
    // otherwise sits in the memo occupying capacity that live items need,
    // until it happens to age out on its own.
    let live = PathBuf::from("/fake/still-in-catalog");
    let dead = PathBuf::from("/fake/dropped-from-catalog");
    let mut memo = new_hash_memo(HASH_MEMO_FLOOR);
    memo.cache_set((live.clone(), "fp".into()), "hash-live".into());
    memo.cache_set((dead.clone(), "fp".into()), "hash-dead".into());

    let mut live_paths = std::collections::HashSet::new();
    live_paths.insert(live.clone());
    fit_memo(&mut memo, &live_paths, live_paths.len());

    assert!(
        memo.cache_get(&(live, "fp".to_string())).is_some(),
        "a path still in the catalog must survive the prune"
    );
    assert!(
        memo.cache_get(&(dead, "fp".to_string())).is_none(),
        "a path no longer in the catalog must be dropped, not retained"
    );
}

// spec: TUI-72
#[test]
fn fitting_the_memo_prunes_before_it_resizes() {
    // The order is load-bearing and both statements are one line apart, so
    // it is easy to swap them. Resizing FIRST applies the smaller bound
    // while the dead entries are still present, and LRU evicts by recency
    // rather than by liveness, so live entries get pushed out to make room
    // for entries the prune was about to delete anyway. Pruning first means
    // the resize only ever sees entries worth keeping.
    let live: Vec<PathBuf> = (0..40)
        .map(|i| PathBuf::from(format!("/live/{i}")))
        .collect();
    let mut memo = new_hash_memo(HASH_MEMO_FLOOR);

    // Dead entries are the MOST recently used, so a resize-first
    // implementation keeps them and evicts the live ones.
    for path in &live {
        memo.cache_set((path.clone(), "fp".into()), "live".into());
    }
    for i in 0..200 {
        memo.cache_set(
            (PathBuf::from(format!("/dead/{i}")), "fp".into()),
            "dead".into(),
        );
    }

    let live_paths: std::collections::HashSet<PathBuf> = live.iter().cloned().collect();
    // A bound far below the pre-prune entry count, so the ordering decides
    // which entries survive.
    fit_memo(&mut memo, &live_paths, 1);

    let survivors = live
        .iter()
        .filter(|p| memo.cache_get(&((*p).clone(), "fp".to_string())).is_some())
        .count();
    assert_eq!(
        survivors,
        live.len(),
        "every live entry must survive: pruning the dead ones first leaves \
             the resize nothing worth evicting"
    );
}

// spec: TUI-72
#[test]
fn a_failed_hash_is_not_cached_and_is_retried() {
    // The failure has to happen with the FINGERPRINT intact, or the test
    // proves nothing: a path that does not exist fails at
    // `stat_fingerprint_ignoring` and takes `memoized_hash`'s
    // no-fingerprint early return, never reaching the memo at all. An
    // unreadable file is the reachable case, because `collect_stats` only
    // stats each entry while `collect_files` reads it, so mode 000 fails
    // the hash and not the fingerprint.
    use std::os::unix::fs::PermissionsExt as _;

    let (_paths, base) = temp_paths();
    let item = base.join("unreadable-item");
    crate::paths::mkdir_p(&item).unwrap();
    let file = item.join("SKILL.md");
    std::fs::write(&file, b"unreadable").unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
    let ignore = crate::ignore::IgnoreSet::default();

    // Skip rather than assert a false pass: root reads a mode-000 file
    // regardless, so this cannot fail the hash when the suite runs as root.
    if crate::hash::hash_path_ignoring(&item, &ignore).is_ok() {
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        cleanup(&base);
        return;
    }

    let key_before = crate::hash::stat_fingerprint_ignoring(&item, &ignore)
        .expect("the fingerprint must still succeed: only the read fails");
    assert!(
        memoized_hash(&item, &ignore).is_none(),
        "an unreadable file must fail the hash"
    );
    assert!(
        HASH_MEMO
            .write()
            .cache_get(&(item.clone(), key_before))
            .is_none(),
        "a failed hash must leave NO entry under the key it failed at: a \
             stored failure would be served instead of being retried"
    );

    // Make it readable again and re-ask. Restoring the mode moves ctime, so
    // re-derive the key rather than assuming it held.
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(
        memoized_hash(&item, &ignore).is_some(),
        "the next poll must recompute rather than serve a remembered failure"
    );

    cleanup(&base);
}

// spec: TUI-72
#[test]
fn poisoned_memo_serves_the_seeded_hash_instead_of_the_real_one() {
    // A memo of its own: the shared one is pruned by every other test that
    // loads a snapshot.
    let memo = cached::sync_sync::RwLock::new(new_hash_memo(1));
    let (paths, base) = temp_paths();
    crate::paths::mkdir_p(&paths.mind_home).unwrap();
    let item = base.join("poison-target");
    crate::paths::mkdir_p(&item).unwrap();
    std::fs::write(item.join("SKILL.md"), b"v1").unwrap();

    // A real edit, so the poisoned value and the real value are provably
    // different (not just "the memo returned SOMETHING").
    std::fs::write(item.join("SKILL.md"), b"v2 is longer than v1").unwrap();
    let real_hash = hash_path(&item).expect("real hash");

    let fake_hash = "0000000000000000000000000000000000000000000000000000000000000000";
    let ignore = crate::ignore::IgnoreSet::default();
    poison_memo_for_test(&memo, &item, &ignore, fake_hash);
    let served = hash_through(&memo, &item, &ignore).expect("a hash after poisoning");

    assert_eq!(
        served, fake_hash,
        "a poisoned memo must serve the seeded fake hash, not recompute"
    );
    assert_ne!(
        served, real_hash,
        "the seeded fake hash must differ from the item's real current hash \
             -- otherwise this test cannot distinguish 'served from memo' from \
             'recomputed and happened to match'"
    );

    cleanup(&base);
}

#[test]
fn a_policy_lock_hides_the_config_lobes() {
    // spec: TUI-90
    let config = || vec!["~/.claude".to_string()];
    let policy = |locked| {
        Some(crate::paths::PolicyLobes {
            locked,
            homes: vec![crate::paths::Lobe::all_kinds(PathBuf::from(
                "/opt/corp/claude",
            ))],
        })
    };
    let corp = vec!["/opt/corp/claude".to_string()];
    assert_eq!(lobe_lists(config(), None), (config(), vec![], false));
    assert_eq!(
        lobe_lists(config(), policy(false)),
        (config(), corp.clone(), false)
    );
    assert_eq!(lobe_lists(config(), policy(true)), (vec![], corp, true));
}

#[test]
fn two_loads_with_no_change_produce_equal_snapshots() {
    // spec: TUI-15 - change detection is by VALUE, so two loads over
    // unchanged state must compare equal; otherwise the poll tick's
    // `apply_snapshot_if_changed` gate can never fire and every tick
    // rebuilds the tree. (The previous `generation` counter was minted
    // fresh per load, which is exactly the bug this pins against.)
    //
    // M-test5: a fresh, empty MIND_HOME makes every snapshot vector empty,
    // so the comparison would pass trivially even if `installed`/
    // `available` ordering were nondeterministic (a future switch away
    // from the current BTreeMap/sorted-scan ordering would silently
    // reinstate the "every tick rebuilds" bug with no failing test). Seed
    // a melded source (with an installed AND an uninstalled item, so both
    // `installed` and `available` are non-empty) before comparing.
    use std::process::Command;

    let (paths, base) = temp_paths();
    crate::paths::mkdir_p(&paths.mind_home).unwrap();
    crate::config::Config {
        lobes: vec![crate::config::LobeEntry::bare(
            paths.claude_home.to_str().unwrap(),
        )],
        ..Default::default()
    }
    .save(&paths)
    .unwrap();

    let src = base.join("determinism-source");
    std::fs::create_dir_all(src.join("skills/review")).unwrap();
    std::fs::write(
        src.join("skills/review/SKILL.md"),
        "---\ndescription: review skill\n---\n# review\n",
    )
    .unwrap();
    std::fs::create_dir_all(src.join("skills/extra")).unwrap();
    std::fs::write(
        src.join("skills/extra/SKILL.md"),
        "---\ndescription: extra skill\n---\n# extra\n",
    )
    .unwrap();
    let git = |args: &[&str]| {
        Command::new("git")
            .args(args)
            .current_dir(&src)
            .output()
            .expect("git");
    };
    git(&["-c", "init.defaultBranch=main", "init", "-q"]);
    git(&["config", "user.email", "t@t"]);
    git(&["config", "user.name", "t"]);
    git(&["add", "-A"]);
    git(&["commit", "-qm", "initial"]);

    crate::commands::meld(
        &paths,
        src.to_str().unwrap(),
        crate::commands::MeldOptions {
            ..Default::default()
        },
    )
    .expect("meld");
    crate::commands::learn(
        &paths,
        "skill:review",
        false,
        crate::commands::InstallFlow {
            yes: true,
            clobber: crate::commands::Clobber::Force,
            accept: crate::hook::Accept::ALL,
        },
    )
    .expect("learn");

    let snap1 = load(&paths).unwrap();
    let snap2 = load(&paths).unwrap();
    assert!(
        !snap1.installed.is_empty(),
        "fixture must have an installed item for this test to be meaningful"
    );
    assert!(
        !snap1.available.is_empty(),
        "fixture must have an available item for this test to be meaningful"
    );
    assert_eq!(
        snap1, snap2,
        "two loads over unchanged state (melded source + installed item) must be \
             equal so the poll gate can skip the rebuild"
    );
    cleanup(&base);
}

/// ANSI escapes and bidi-override code points in source-derived strings
/// must be stripped before they enter the TUI snapshot model (TUI-60).
///
/// Builds a manifest.json with ANSI color escapes in name/source and a
/// bidi-override (U+202E) in description, loads the snapshot, and asserts
/// every model field is clean. The bidi character is injected via format!
/// to avoid triggering the text_direction_codepoint_in_literal lint.
#[test]
fn snapshot_installed_strips_ansi_from_source_derived_strings() {
    // spec: TUI-60
    let (paths, base) = temp_paths();
    crate::paths::mkdir_p(&paths.mind_home).unwrap();

    // U+202E RIGHT-TO-LEFT OVERRIDE injected at runtime to avoid lint.
    let bidi = '\u{202E}';
    let manifest_json = format!(
        concat!(
            "{{\n",
            "  \"items\": {{\n",
            "    \"skill:\\u001b[31mevil\\u001b[0m\": {{\n",
            "      \"kind\": \"skill\",\n",
            "      \"name\": \"\\u001b[31mevil\\u001b[0m\",\n",
            "      \"bare_name\": \"evil\",\n",
            "      \"source\": \"\\u001b[32msrc\\u001b[0m\",\n",
            "      \"commit\": \"abc1234\",\n",
            "      \"hash\": \"deadbeef\",\n",
            "      \"store\": \"store/skill/evil\",\n",
            "      \"links\": [],\n",
            "      \"description\": \"\\u001b[1mbold\\u001b[0m with {}bidi\"\n",
            "    }}\n",
            "  }}\n",
            "}}"
        ),
        bidi
    );
    std::fs::write(paths.manifest_file(), manifest_json).unwrap();

    let snap = load(&paths).expect("load should succeed");

    assert_eq!(snap.installed.len(), 1, "one installed item");
    let item = &snap.installed[0];

    assert_eq!(
        item.name, "evil",
        "ANSI escapes must be stripped from name; got: {:?}",
        item.name
    );
    assert_eq!(
        item.source, "src",
        "ANSI escapes must be stripped from source; got: {:?}",
        item.source
    );
    let desc = item.description.as_deref().unwrap_or("");
    assert!(
        !desc.contains('\x1b'),
        "ANSI escapes must be stripped from description; got: {:?}",
        desc
    );
    assert!(
        !desc.contains('\u{202E}'),
        "bidi-override must be stripped from description; got: {:?}",
        desc
    );
    assert_eq!(item.kind, ItemKind::Skill, "kind field must be preserved");

    cleanup(&base);
}

// spec: TUI-60
#[test]
fn sanitize_dep_keys_strips_ansi_and_bidi() {
    // L15: dep keys were the only source-derived strings on
    // SnapshotInstalled/SnapshotAvailable that skipped strip_ansi, unlike
    // the sibling name/source/description fields on the same structs.
    // `catalog::scan` already rejects an unsafe item NAME outright, so a
    // full end-to-end reproduction through a real catalog scan can no
    // longer smuggle an escape into a dep key; test the mapping function
    // itself (what `load_inner` actually calls) directly instead.
    let bidi = '\u{202E}';
    let raw = vec![
        // Not `format!`: there is nothing to interpolate here, and clippy's
        // `useless_format` (a hard error under `-D warnings`) rejects it.
        // The sibling below keeps `format!` because it interpolates `bidi`.
        "skill:re\x1b[31mview".to_string(),
        format!("agent:d{bidi}ev"),
        "rule:clean".to_string(),
    ];
    let sanitized = sanitize_dep_keys(raw);
    assert_eq!(
        sanitized,
        vec![
            "skill:review".to_string(),
            "agent:dev".to_string(),
            "rule:clean".to_string(),
        ]
    );
    assert!(
        sanitized
            .iter()
            .all(|s| !s.contains('\x1b') && !s.contains(bidi)),
        "no dep key may retain a raw ANSI escape or bidi override: {sanitized:?}"
    );
}

/// M2/TUI-63: `SnapshotInstalled.stale` mirrors the CLI's CLI-75 outdated
/// check. A local-path source is read live from its working tree (no
/// separate clone step), so editing the item file in place changes its
/// content hash while the recorded commit stays put -- exactly the CLI-75
/// scenario (`recall_marks_item_outdated_after_in_place_content_edit`).
#[test]
fn snapshot_installed_marks_stale_after_in_place_content_edit() {
    // spec: TUI-63
    use std::process::Command;

    let (paths, base) = temp_paths();
    crate::paths::mkdir_p(&paths.mind_home).unwrap();
    crate::config::Config {
        lobes: vec![crate::config::LobeEntry::bare(
            paths.claude_home.to_str().unwrap(),
        )],
        ..Default::default()
    }
    .save(&paths)
    .unwrap();

    let src = base.join("stale-source");
    std::fs::create_dir_all(src.join("skills/review")).unwrap();
    std::fs::write(
        src.join("skills/review/SKILL.md"),
        "---\ndescription: review skill\n---\n# review\noriginal content\n",
    )
    .unwrap();
    let git = |args: &[&str]| {
        Command::new("git")
            .args(args)
            .current_dir(&src)
            .output()
            .expect("git");
    };
    git(&["-c", "init.defaultBranch=main", "init", "-q"]);
    git(&["config", "user.email", "t@t"]);
    git(&["config", "user.name", "t"]);
    git(&["add", "-A"]);
    git(&["commit", "-qm", "initial"]);

    crate::commands::meld(
        &paths,
        src.to_str().unwrap(),
        crate::commands::MeldOptions {
            ..Default::default()
        },
    )
    .expect("meld");
    crate::commands::learn(
        &paths,
        "skill:review",
        false,
        crate::commands::InstallFlow {
            yes: true,
            clobber: crate::commands::Clobber::Force,
            accept: crate::hook::Accept::ALL,
        },
    )
    .expect("learn");

    let snap = load(&paths).expect("load should succeed");
    assert_eq!(snap.installed.len(), 1, "one installed item");
    assert!(
        !snap.installed[0].stale,
        "a freshly installed item must not be marked stale"
    );

    // spec: CLI-271 -- a store copy that is gone marks it too, on the next poll.
    let store = paths.mind_home.join("store/skill/review");
    let aside = base.join("review-aside");
    std::fs::rename(&store, &aside).unwrap();
    assert!(load(&paths).unwrap().installed[0].stale, "store copy gone");
    std::fs::rename(&aside, &store).unwrap();
    assert!(!load(&paths).unwrap().installed[0].stale, "store copy back");

    // Edit the item source file in place without committing (mirrors the
    // CLI-75 test): content hash changes, commit does not.
    std::fs::write(
        src.join("skills/review/SKILL.md"),
        "---\ndescription: review skill\n---\n# review\nmodified content\n",
    )
    .unwrap();

    let snap2 = load(&paths).expect("load should succeed after edit");
    assert_eq!(snap2.installed.len(), 1, "still one installed item");
    assert!(
        snap2.installed[0].stale,
        "an in-place content edit must mark the item stale (TUI-63)"
    );

    cleanup(&base);
}

/// `load_inner`'s `available` list must read a workflow's description
/// through `CatalogItem::display_description` (WF-51: `<description> -
/// <whenToUse>`), not the bare `description` field. This regresses
/// silently if the `available` row built in `load_inner` from
/// `display_description()` is ever swapped back for `it.description`,
/// since both are `Option<String>` and the code still compiles either
/// way. The TUI keeps the joined human form (WF-51); `--json` emits the
/// pair separately (WF-62).
#[test]
fn available_workflow_description_is_composed_with_when_to_use() {
    // spec: WF-51
    let (paths, base) = temp_paths();
    crate::paths::mkdir_p(&paths.mind_home).unwrap();

    meld_fixture(
        &paths,
        &base,
        &[(
            "workflows/review.js",
            "export const meta = {\n  name: 'review-changes',\n  \
                 description: 'Review changed files',\n  whenToUse: 'before a PR',\n}\n",
        )],
    );

    let snap = load(&paths).expect("load should succeed");
    let wf = snap
        .available
        .iter()
        .find(|a| a.kind == ItemKind::Workflow)
        .expect("the melded workflow item must appear in `available`");
    assert_eq!(
        wf.description.as_deref(),
        Some("Review changed files - before a PR"),
        "an available workflow's description must be the composed \
             \"description - whenToUse\" pair (display_description, WF-51), \
             not the bare `meta.description` alone: {:?}",
        wf.description
    );

    cleanup(&base);
}

/// The WF-51 split is by DATA SOURCE, not by surface, and both halves of it
/// are visible in one snapshot: the `available` row is catalog-derived and
/// so carries the composed `<description> - <whenToUse>` pair, while the
/// `installed` row for that same workflow is manifest-derived
/// (`install/` records `item.description`, never `when_to_use`) and so
/// carries the bare description. Documented on
/// `CatalogItem::display_description`, but nothing pinned it: the
/// `installed` row is built from the manifest's `description` where the
/// `available` row is built in `load_inner` from `display_description()`,
/// and "fixing" the inconsistency in either direction compiles clean.
/// The TUI keeps the joined human form (WF-51) while `--json` emits the
/// pair separately (WF-62). Recording
/// `whenToUse` in the manifest is a deliberate deferral, so this test is
/// the one that should fail and be rewritten when that changes.
#[test]
fn an_installed_workflow_row_is_bare_where_the_available_row_composes() {
    // spec: WF-51
    let (paths, base) = temp_paths();
    crate::paths::mkdir_p(&paths.mind_home).unwrap();
    crate::config::Config {
        lobes: vec![crate::config::LobeEntry::bare(
            paths.claude_home.to_str().unwrap(),
        )],
        ..Default::default()
    }
    .save(&paths)
    .unwrap();

    meld_fixture(
        &paths,
        &base,
        &[(
            "workflows/review.js",
            "export const meta = {\n  name: 'review',\n  \
                 description: 'Review changed files',\n  whenToUse: 'before a PR',\n}\n",
        )],
    );
    crate::commands::learn(
        &paths,
        "workflow:review",
        false,
        crate::commands::InstallFlow {
            yes: true,
            clobber: crate::commands::Clobber::Force,
            accept: crate::hook::Accept::ALL,
        },
    )
    .expect("learn");

    let snap = load(&paths).expect("load should succeed");
    let installed = snap
        .installed
        .iter()
        .find(|i| i.kind == ItemKind::Workflow)
        .expect("the learned workflow must appear in `installed`");
    assert_eq!(
        installed.description.as_deref(),
        Some("Review changed files"),
        "an INSTALLED workflow row is manifest-derived, and the manifest \
             never records `whenToUse` (WF-51), so its description must be the \
             bare one: {:?}",
        installed.description
    );
    let available = snap
        .available
        .iter()
        .find(|a| a.kind == ItemKind::Workflow)
        .expect("the same workflow must still appear in `available`");
    assert_eq!(
        available.description.as_deref(),
        Some("Review changed files - before a PR"),
        "the AVAILABLE row for the same workflow is catalog-derived, so it \
             must still compose the pair even once the item is installed: {:?}",
        available.description
    );

    cleanup(&base);
}

/// A workflow whose `meta` gives a `whenToUse` and no `description` is
/// malformed by the harness's own rules (WF-30 reports it), but the TUI
/// still shows what it has: `display_description`'s `(None, Some(w))` arm
/// returns the `whenToUse` alone rather than `None`. That arm had no test
/// at any layer -- only the `(Some, Some)` and `(None, None)` pairs did --
/// so collapsing it to `None` (an easy "simplify the match" edit) would
/// have silently blanked the row and left search with nothing to match on.
#[test]
fn an_available_workflow_with_only_when_to_use_shows_it_as_the_description() {
    // spec: WF-51
    let (paths, base) = temp_paths();
    crate::paths::mkdir_p(&paths.mind_home).unwrap();

    meld_fixture(
        &paths,
        &base,
        &[(
            "workflows/review.js",
            "export const meta = {\n  name: 'review',\n  whenToUse: 'before a PR',\n}\n",
        )],
    );

    let snap = load(&paths).expect("load should succeed");
    let wf = snap
        .available
        .iter()
        .find(|a| a.kind == ItemKind::Workflow)
        .expect("the melded workflow item must appear in `available`");
    assert_eq!(
        wf.description.as_deref(),
        Some("before a PR"),
        "a workflow with a `whenToUse` and no `description` must show the \
             `whenToUse` alone, not nothing and not a dangling \" - \" \
             separator: {:?}",
        wf.description
    );

    cleanup(&base);
}

/// A `{{ns:sibling}}` token in a non-markdown, non-`expand:`-listed bundled
/// file draws no TUI-50 dependency edge, since install never expands it there
/// (NS-53/NS-57/WF-25). A sibling skill whose SKILL.md carries the same token
/// IS an edge, so the negative case is not just an always-empty dep list.
// spec: TUI-50
#[test]
fn a_token_in_an_unlisted_bundled_file_draws_no_tui_dependency_edge() {
    let (paths, base) = temp_paths();
    crate::paths::mkdir_p(&paths.mind_home).unwrap();

    meld_fixture(
        &paths,
        &base,
        &[
            (
                "skills/review/SKILL.md",
                "---\ndescription: review skill\n---\n# review\nsee {{self}}\n",
            ),
            ("skills/review/resources/pr.py", "# {{ns:helper}}\n"),
            (
                "skills/linked/SKILL.md",
                "---\ndescription: linked skill, references {{ns:helper}} in prose\n---\n# linked\n",
            ),
            (
                "skills/helper/SKILL.md",
                "---\ndescription: helper skill\n---\n# helper\n",
            ),
        ],
    );

    let snap = load(&paths).expect("load should succeed");
    let review = snap
        .available
        .iter()
        .find(|a| a.kind == ItemKind::Skill && a.name == "review")
        .expect("the review skill must appear in `available`");
    assert!(
        !review.deps.iter().any(|d| d.contains("helper")),
        "a {{{{ns:helper}}}} token in a non-markdown, non-expand-listed \
             bundled file must not draw a dependency edge (install never \
             expands it there either): {:?}",
        review.deps
    );

    let linked = snap
        .available
        .iter()
        .find(|a| a.kind == ItemKind::Skill && a.name == "linked")
        .expect("the linked skill must appear in `available`");
    assert!(
        linked.deps.iter().any(|d| d.contains("helper")),
        "a {{{{ns:helper}}}} token in SKILL.md itself must still draw a \
             dependency edge, proving the negative case above is a real gate \
             and not an always-empty dep list: {:?}",
        linked.deps
    );

    cleanup(&base);
}
