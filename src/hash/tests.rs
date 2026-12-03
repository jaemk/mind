#![cfg(test)]

use super::*;

/// A temp dir that removes itself on drop, so each test self-cleans even
/// when an assertion panics (Drop runs during unwinding). Derefs to the dir
/// `Path` so existing `&dir` / `dir.join(..)` call sites are unchanged.
struct TmpDir(std::path::PathBuf);

impl Drop for TmpDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl std::ops::Deref for TmpDir {
    type Target = std::path::Path;
    fn deref(&self) -> &std::path::Path {
        &self.0
    }
}

fn tmp(name: &str) -> TmpDir {
    let dir = std::env::temp_dir().join(format!("mind-hashtest-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    TmpDir(dir)
}

/// Create a FIFO at `p`. Opening one for reading blocks until a writer
/// appears, which is the hang LIFE-65 guards against.
#[cfg(unix)]
fn mkfifo(p: &Path) {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o644) }, 0, "mkfifo");
}

/// Run `f` under a deadline so a hang fails the test instead of the suite.
#[cfg(unix)]
fn bounded<T: Send + 'static>(what: &str, f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx.recv_timeout(std::time::Duration::from_secs(10))
        .unwrap_or_else(|_| panic!("{what} hung"))
}

// spec: LIFE-65
#[cfg(unix)]
#[test]
fn a_fifo_in_an_item_tree_is_refused_not_opened() {
    let dir = tmp("fifo-tree");
    std::fs::write(dir.join("SKILL.md"), b"x").unwrap();
    mkfifo(&dir.join("pipe"));
    let root = dir.to_path_buf();
    let err = bounded("hashing a tree holding a FIFO", move || {
        hash_path_ignoring(&root, &crate::ignore::IgnoreSet::builtin())
    })
    .expect_err("a FIFO must be refused");
    let msg = err.to_string();
    assert!(msg.contains("pipe"), "the error names the entry: {msg}");
    assert!(msg.contains("not a regular file"), "{msg}");
    // An ignored FIFO is never looked at, like any ignored entry (IGN-10).
    let ignore = crate::ignore::IgnoreSet::new(&["pipe".to_string()], "skill:t").unwrap();
    let root = dir.to_path_buf();
    bounded("hashing with the FIFO ignored", move || {
        hash_path_ignoring(&root, &ignore)
    })
    .expect("an ignored FIFO is skipped");
}

// spec: LIFE-65
#[cfg(unix)]
#[test]
fn a_fifo_as_the_item_path_is_refused_not_opened() {
    let dir = tmp("fifo-item");
    let pipe = dir.join("rule.md");
    mkfifo(&pipe);
    let err = bounded("hashing a FIFO item", move || hash_path(&pipe))
        .expect_err("a FIFO item must be refused");
    assert!(err.to_string().contains("not a regular file"), "{err}");
}

/// A fixed tree covering every entry kind the hash frames: an empty file, a
/// small file, a file larger than several read buffers, a nested
/// directory, and (on unix) a symlink.
fn golden_tree(dir: &Path) {
    std::fs::write(dir.join("empty.txt"), b"").unwrap();
    std::fs::write(
        dir.join("SKILL.md"),
        b"---\ndescription: golden\n---\nbody\n",
    )
    .unwrap();
    let big: Vec<u8> = (0..300_000u32).map(|i| (i * 31 % 251) as u8).collect();
    std::fs::create_dir_all(dir.join("sub").join("deeper")).unwrap();
    std::fs::write(dir.join("sub").join("big.bin"), &big).unwrap();
    std::fs::write(dir.join("sub").join("deeper").join("x"), b"x").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("sub/deeper/x", dir.join("link")).unwrap();
}

// spec: LIFE-35 -- the hash's byte stream is pinned: these are the values
// the whole-file implementation produced before the walk was streamed, so
// a change to the framing or the read path that would make every recorded
// manifest hash read as drift fails here instead.
#[test]
fn hash_values_are_pinned() {
    let dir = tmp("golden");
    golden_tree(&dir);
    let tree = hash_path_ignoring(&dir, &crate::ignore::IgnoreSet::builtin()).unwrap();
    let file = hash_path(&dir.join("sub").join("big.bin")).unwrap();
    #[cfg(unix)]
    assert_eq!(tree, "34d773935e8a118f", "tree hash");
    assert_eq!(file, "18f801807acd8e9b", "single-file hash");
}

// spec: LIFE-66 -- toggling an execute bit with unchanged content changes
// both the tree hash and the single-file hash, and clearing it restores the
// original value (the `F` hash `hash_values_are_pinned` pins).
#[cfg(unix)]
#[test]
fn execute_bit_changes_the_hash() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tmp("execbit");
    golden_tree(&dir);
    let script = dir.join("sub").join("deeper").join("x");
    let set_mode = |mode: u32| {
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(mode)).unwrap()
    };
    set_mode(0o644);
    let tree_before = hash_path(&dir).unwrap();
    let file_before = hash_path(&script).unwrap();

    set_mode(0o755);
    assert_ne!(hash_path(&dir).unwrap(), tree_before, "tree hash");
    assert_ne!(hash_path(&script).unwrap(), file_before, "single-file hash");
    // Any execute bit counts, not only the owner's.
    set_mode(0o645);
    assert_ne!(hash_path(&script).unwrap(), file_before, "other-x only");
    // Non-execute permission changes are not content.
    set_mode(0o600);
    assert_eq!(hash_path(&dir).unwrap(), tree_before, "rw bits ignored");

    set_mode(0o644);
    assert_eq!(hash_path(&dir).unwrap(), tree_before, "restored tree hash");
    assert_eq!(
        hash_path(&script).unwrap(),
        file_before,
        "restored file hash"
    );
}

/// The digest `write_framed_with` should leave for `content` under a
/// correct stated length: the length prefix, then the bytes.
fn framed_digest(content: &[u8]) -> u64 {
    let mut h = Fnv::new();
    h.write(&(content.len() as u64).to_le_bytes());
    h.write(content);
    h.value()
}

// spec: LIFE-35 -- a file whose size changed between the stat and the
// read is re-read once; the retry's hash replaces the first attempt's
// entirely, so the result is exactly the stable file's framing.
#[test]
fn a_file_that_changes_once_mid_hash_is_re_read() {
    let mut calls = 0;
    let mut h = Fnv::new();
    write_framed_with(&mut h, Path::new("f"), &mut [0u8; 4], || {
        calls += 1;
        // First open: stated 3 bytes, reads 5 (it grew). Then stable.
        let (len, bytes): (u64, &[u8]) = match calls {
            1 => (3, b"hello"),
            _ => (5, b"hello"),
        };
        Ok((len, bytes))
    })
    .expect("the retry reads a stable file");
    assert_eq!(calls, 2);
    assert_eq!(h.value(), framed_digest(b"hello"));
}

// spec: LIFE-35 -- paths and symlink targets are hashed as raw bytes on
// unix, so renaming a file, or retargeting a symlink, between two names
// that differ only in invalid UTF-8 changes both the hash and the stat
// fingerprint. A filesystem that refuses such names (APFS: `EILSEQ`)
// cannot hold them, so the test has nothing to check there.
#[cfg(unix)]
#[test]
fn non_utf8_rename_and_retarget_change_the_hash() {
    use std::os::unix::ffi::OsStrExt;
    let name = |raw: &'static [u8]| std::ffi::OsStr::from_bytes(raw);
    let dir = tmp("non-utf8-rename");
    if let Err(e) = std::fs::write(dir.join(name(b"a\xff")), b"same") {
        assert_eq!(e.raw_os_error(), Some(libc::EILSEQ), "{e}");
        return;
    }
    let before = hash_path(&dir).unwrap();
    let fp_before = stat_fingerprint(&dir).unwrap();
    std::fs::rename(dir.join(name(b"a\xff")), dir.join(name(b"a\xfe"))).unwrap();
    assert_ne!(hash_path(&dir).unwrap(), before, "file rename");
    assert_ne!(stat_fingerprint(&dir).unwrap(), fp_before, "file rename");
    std::fs::remove_file(dir.join(name(b"a\xfe"))).unwrap();

    let link = dir.join("link");
    std::os::unix::fs::symlink(name(b"t\xff"), &link).unwrap();
    let tree_before = hash_path(&dir).unwrap();
    let single_before = hash_path(&link).unwrap();
    let fp_before = stat_fingerprint(&dir).unwrap();
    std::fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(name(b"t\xfe"), &link).unwrap();
    assert_ne!(hash_path(&dir).unwrap(), tree_before, "tree retarget");
    assert_ne!(hash_path(&link).unwrap(), single_before, "single retarget");
    assert_ne!(stat_fingerprint(&dir).unwrap(), fp_before, "fp retarget");
}

// spec: LIFE-35 -- the same tree of non-UTF-8 names hashes the same
// whatever order its entries were created (and so listed) in. A filesystem
// that refuses such names (APFS: `EILSEQ`) cannot hold the tie, so the
// test has nothing to check there.
#[cfg(unix)]
#[test]
fn non_utf8_names_hash_the_same_in_any_creation_order() {
    use std::os::unix::ffi::OsStrExt;
    let make = |label: &str, order: [&[u8]; 2]| {
        let dir = tmp(label);
        for raw in order {
            let name = std::ffi::OsStr::from_bytes(raw);
            if let Err(e) = std::fs::write(dir.join(name), raw) {
                assert_eq!(e.raw_os_error(), Some(libc::EILSEQ), "{e}");
                return None;
            }
        }
        Some(hash_path(&dir).unwrap())
    };
    let Some(a) = make("lossy-fwd", [b"a\xff", b"a\xfe"]) else {
        return;
    };
    let b = make("lossy-rev", [b"a\xfe", b"a\xff"]).unwrap();
    assert_eq!(a, b);
}

// spec: LIFE-35 -- a file that keeps growing is read only one byte past
// its stated length, so an endless writer cannot keep the hash reading.
#[test]
fn a_file_that_keeps_growing_is_not_read_to_the_end() {
    let mut h = Fnv::new();
    let err = write_framed_with(&mut h, Path::new("grow.log"), &mut [0u8; 64], || {
        Ok::<_, MindError>((5u64, std::io::repeat(b'x')))
    })
    .expect_err("an endless file is refused, not read forever");
    assert!(
        err.to_string()
            .contains("changed while it was being hashed")
    );
}

// spec: LIFE-35 -- a file that keeps changing is an error naming it, never
// a hash of a torn read.
#[test]
fn a_file_that_keeps_changing_mid_hash_is_an_error() {
    let mut h = Fnv::new();
    let before = h.value();
    let err = write_framed_with(&mut h, Path::new("busy.bin"), &mut [0u8; 4], || {
        Ok::<_, MindError>((10u64, &b"short"[..]))
    })
    .expect_err("a persistent mismatch is refused");
    let msg = err.to_string();
    assert!(msg.contains("busy.bin"), "{msg}");
    assert!(msg.contains("changed while it was being hashed"), "{msg}");
    assert_eq!(
        h.value(),
        before,
        "a failed attempt leaves the hash untouched"
    );
}

// spec: STO-70
#[test]
fn hash_str_is_stable_16_hex_and_distinguishes_input() {
    let a = hash_str("skills/foo");
    let b = hash_str("skills/foo");
    let c = hash_str("skills/bar");
    assert_eq!(a, b, "hash_str must be deterministic for the same input");
    assert_ne!(a, c, "distinct inputs must (in practice) hash differently");
    assert_eq!(a.len(), 16, "hash_str must return a 16-hex-digit digest");
    assert!(
        a.chars().all(|ch| ch.is_ascii_hexdigit()),
        "hash_str digest must be pure hex: {a}"
    );
}

// spec: TUI-72
#[test]
fn stat_fingerprint_is_stable_and_changes_with_content() {
    // The fingerprint gates whether the TUI re-hashes content, so it must be
    // stable across repeated calls over an untouched tree, and must change
    // when a file's content changes (here also changing its size, the case
    // the fingerprint is designed to catch).
    let dir = tmp("fingerprint");
    std::fs::write(dir.join("a.txt"), b"hello").unwrap();
    let f1 = stat_fingerprint(&dir).unwrap();
    let f2 = stat_fingerprint(&dir).unwrap();
    assert_eq!(f1, f2, "fingerprint must be stable for an untouched tree");

    std::fs::write(dir.join("a.txt"), b"hello world, longer").unwrap();
    let f3 = stat_fingerprint(&dir).unwrap();
    assert_ne!(f1, f3, "a content+size change must change the fingerprint");

    // A NEW file changes it too (the walk covers the whole tree).
    std::fs::write(dir.join("b.txt"), b"x").unwrap();
    let f4 = stat_fingerprint(&dir).unwrap();
    assert_ne!(f3, f4, "adding a file must change the fingerprint");

    // Removing it again returns to the previous fingerprint's shape (a
    // different mtime is possible, so just assert it moved off f4).
    std::fs::remove_file(dir.join("b.txt")).unwrap();
    let f5 = stat_fingerprint(&dir).unwrap();
    assert_ne!(f4, f5, "removing a file must change the fingerprint");
}

// spec: TUI-72
#[test]
fn stat_fingerprint_covers_nested_files_and_symlink_targets() {
    // A nested edit must be visible: caching on the ROOT directory's mtime
    // alone would miss this, which is why the fingerprint walks the tree.
    let dir = tmp("fingerprint-nested");
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    std::fs::write(dir.join("sub/deep.txt"), b"one").unwrap();
    let before = stat_fingerprint(&dir).unwrap();
    std::fs::write(dir.join("sub/deep.txt"), b"two different").unwrap();
    assert_ne!(
        before,
        stat_fingerprint(&dir).unwrap(),
        "a nested file edit must change the fingerprint"
    );

    // A symlink retarget changes the fingerprint even though its own stat
    // need not: the target string is folded in (matching hash_path, LIFE-34).
    #[cfg(unix)]
    {
        let link = dir.join("link");
        std::os::unix::fs::symlink("first-target", &link).unwrap();
        let with_first = stat_fingerprint(&dir).unwrap();
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink("second-target", &link).unwrap();
        assert_ne!(
            with_first,
            stat_fingerprint(&dir).unwrap(),
            "a symlink retarget must change the fingerprint"
        );
    }
}

// spec: TUI-72 IGN-10
#[test]
fn stat_fingerprint_ignoring_skips_ignored_dir_and_still_sees_tracked_changes() {
    // M16-a: every other fingerprint test in this module calls the walk
    // with `IgnoreSet::default()` (zero rules), so none of them ever
    // exercise `stat_fingerprint_ignoring`'s `ignore.is_ignored(..)` filter
    // (collect_stats) with a rule that actually MATCHES. A regression that
    // deleted that filter would pass every existing test here while
    // reintroducing a permanent ~1 Hz full-tree rehash for any item
    // containing a `.git` dir -- the exact cost TUI-72 exists to avoid.
    let dir = tmp("fingerprint-ignoring-git");
    std::fs::write(dir.join("SKILL.md"), b"tracked v1").unwrap();
    std::fs::create_dir_all(dir.join(".git")).unwrap();
    std::fs::write(dir.join(".git").join("HEAD"), b"ref: refs/heads/main").unwrap();

    let ignore = crate::ignore::IgnoreSet::builtin();
    let before = stat_fingerprint_ignoring(&dir, &ignore).unwrap();

    // A mutation INSIDE the ignored `.git` dir must NOT move the
    // fingerprint: it is excluded from the walk entirely.
    std::fs::write(dir.join(".git").join("HEAD"), b"ref: refs/heads/other").unwrap();
    let after_git_edit = stat_fingerprint_ignoring(&dir, &ignore).unwrap();
    assert_eq!(
        before, after_git_edit,
        "a change inside an ignored .git dir must not move the fingerprint"
    );

    // A mutation to a TRACKED file must still move the fingerprint.
    std::fs::write(dir.join("SKILL.md"), b"tracked v2, different").unwrap();
    let after_tracked_edit = stat_fingerprint_ignoring(&dir, &ignore).unwrap();
    assert_ne!(
        after_git_edit, after_tracked_edit,
        "a change to a tracked file must still move the fingerprint"
    );
}

// spec: TUI-72
#[test]
fn stat_fingerprint_detects_same_size_content_change() {
    // M3(d): every prior fingerprint test above also changed the file's
    // SIZE alongside its content, so a fingerprint keyed on `size` alone
    // (with `mtime` silently dropped by a future edit) would still have
    // passed those tests. Isolate a same-size rewrite.
    let dir = tmp("fingerprint-same-size");
    std::fs::write(dir.join("a.txt"), b"aaaaa").unwrap();
    let f1 = stat_fingerprint(&dir).unwrap();
    std::fs::write(dir.join("a.txt"), b"bbbbb").unwrap();
    let f2 = stat_fingerprint(&dir).unwrap();
    assert_ne!(
        f1, f2,
        "a same-size content rewrite must change the fingerprint"
    );
}

/// Force `path`'s mtime to an exact `(seconds, nanos)` value since the
/// epoch, to simulate an mtime-PRESERVING replace (`cp -p`, `rsync -a`,
/// `touch -r`) precisely rather than relying on two writes racing the
/// clock. `ctime` cannot be forced this way (or any way, from userland):
/// the kernel always bumps it to "now" on the `utimensat` call itself, so
/// this helper is exactly the tool that would defeat a fingerprint keyed
/// on `(mtime, size)` alone.
#[cfg(unix)]
fn force_mtime(path: &std::path::Path, seconds: i64, nanos: i64) {
    use std::ffi::CString;
    let c_path = CString::new(path.to_str().unwrap()).unwrap();
    let times = [
        libc::timespec {
            tv_sec: seconds,
            tv_nsec: nanos,
        },
        libc::timespec {
            tv_sec: seconds,
            tv_nsec: nanos,
        },
    ];
    let rc = unsafe { libc::utimensat(libc::AT_FDCWD, c_path.as_ptr(), times.as_ptr(), 0) };
    assert_eq!(rc, 0, "utimensat must succeed to force mtime for this test");
}

// spec: TUI-72
#[cfg(unix)]
#[test]
fn stat_fingerprint_same_size_mtime_preserving_rewrite_still_changes() {
    // M3(a)/(c): the realistic blind spot is not mtime granularity, it is
    // a same-size replace that deliberately PRESERVES mtime -- exactly what
    // `cp -p`/`rsync -a`/`tar -p`/`touch -r` do. `(mtime, size)` alone would
    // miss this entirely, regardless of clock resolution. `ctime`/inode
    // close it: this test forces mtime back to its original value after a
    // same-size content rewrite and still expects the fingerprint to move.
    let dir = tmp("fingerprint-mtime-preserving");
    let f = dir.join("a.txt");
    std::fs::write(&f, b"aaaaa").unwrap();
    let meta_before = std::fs::metadata(&f).unwrap();
    let mtime_before = meta_before.modified().unwrap();
    let dur = mtime_before.duration_since(std::time::UNIX_EPOCH).unwrap();
    let before = stat_fingerprint(&dir).unwrap();

    // Same-size content change, then force mtime back to the original.
    std::fs::write(&f, b"bbbbb").unwrap();
    force_mtime(&f, dur.as_secs() as i64, dur.subsec_nanos() as i64);
    let mtime_after = std::fs::metadata(&f).unwrap().modified().unwrap();
    assert_eq!(
        mtime_after, mtime_before,
        "mtime must be forced back to its original value for this test to be meaningful"
    );

    let after = stat_fingerprint(&dir).unwrap();
    assert_ne!(
        before, after,
        "a same-size, mtime-preserving content change must still move the \
             fingerprint (ctime/inode must catch what mtime/size cannot)"
    );
}

#[test]
fn hash_is_stable_for_same_content() {
    let dir = tmp("stable");
    std::fs::write(dir.join("a.txt"), b"hello").unwrap();
    let h1 = hash_path(&dir).unwrap();
    let h2 = hash_path(&dir).unwrap();
    assert_eq!(h1, h2);
}

#[test]
fn hash_changes_when_content_changes() {
    let dir = tmp("change");
    let f = dir.join("a.txt");
    std::fs::write(&f, b"hello").unwrap();
    let before = hash_path(&dir).unwrap();
    std::fs::write(&f, b"hello!").unwrap();
    let after = hash_path(&dir).unwrap();
    assert_ne!(before, after);
}

#[test]
fn single_file_and_dir_both_hash() {
    let dir = tmp("file");
    let f = dir.join("only.md");
    std::fs::write(&f, b"x").unwrap();
    let file_hash = hash_path(&f).unwrap();
    let dir_hash = hash_path(&dir).unwrap();
    assert!(!file_hash.is_empty() && !dir_hash.is_empty());
    assert_eq!(
        file_hash,
        hash_path(&f).unwrap(),
        "hashing is deterministic"
    );
    assert_ne!(
        file_hash, dir_hash,
        "a file and its parent dir hash differently"
    );
    std::fs::write(&f, b"y").unwrap();
    assert_ne!(
        file_hash,
        hash_path(&f).unwrap(),
        "content changes the hash"
    );
    assert_ne!(
        dir_hash,
        hash_path(&dir).unwrap(),
        "content changes the dir hash"
    );
}

/// A symlink that points to its own parent directory (a cycle) must not
/// cause unbounded recursion or a stack overflow (LIFE-34).
#[cfg(unix)]
#[test]
fn hash_path_symlink_cycle_does_not_overflow() {
    // spec: LIFE-34
    let dir = tmp("symlink-cycle");
    // Create a symlink inside the dir that points back to the dir itself.
    std::os::unix::fs::symlink(&*dir, dir.join("loop")).unwrap();
    // Before the fix this would infinite-recurse; after it must terminate.
    let result = hash_path(&dir);
    assert!(
        result.is_ok(),
        "symlink cycle must not overflow: {result:?}"
    );
}

/// A tree nested deeper than the LIFE-52 cap fails with a structured
/// error instead of overflowing the stack.
#[test]
fn hash_path_depth_caps_a_pathological_tree() {
    // spec: LIFE-52
    let dir = tmp("deep-tree");
    let mut deep = dir.to_path_buf();
    for _ in 0..(crate::install::MAX_ITEM_TREE_DEPTH + 2) {
        deep.push("d");
    }
    std::fs::create_dir_all(&deep).unwrap();
    let result = hash_path(&dir);
    assert!(
        result.is_err(),
        "hash_path must refuse a tree deeper than the cap: {result:?}"
    );
    let msg = result.unwrap_err().to_string();
    assert!(
        msg.contains("nested directories"),
        "error message must name the depth cap: {msg}"
    );
    // The TUI-72 fingerprint walks the same tree, so it is capped too.
    let msg = stat_fingerprint(&dir)
        .expect_err("the fingerprint must refuse a tree deeper than the cap")
        .to_string();
    assert!(msg.contains("nested directories"), "{msg}");
}

/// A symlink's presence and its target must affect the hash so that adding,
/// removing, or retargeting a symlink is detected as drift (LIFE-34).
#[cfg(unix)]
#[test]
fn hash_path_symlink_target_affects_hash() {
    // spec: LIFE-34
    let dir = tmp("symlink-hash");
    std::fs::write(dir.join("file.txt"), b"content").unwrap();

    std::os::unix::fs::symlink("/target/a", dir.join("link")).unwrap();
    let h_a = hash_path(&dir).unwrap();

    // Retarget the symlink: hash must change.
    std::fs::remove_file(dir.join("link")).unwrap();
    std::os::unix::fs::symlink("/target/b", dir.join("link")).unwrap();
    let h_b = hash_path(&dir).unwrap();
    assert_ne!(h_a, h_b, "retargeting a symlink must change the hash");

    // Remove the symlink entirely: hash must change again.
    std::fs::remove_file(dir.join("link")).unwrap();
    let h_none = hash_path(&dir).unwrap();
    assert_ne!(h_a, h_none, "removing a symlink must change the hash");
}

/// Two entries `("ab", "c")` and `("a", "bc")` must hash differently.
/// Without length-prefixed fields the old framing wrote `rel + '\0' +
/// content` per entry, so the combined byte stream was identical for both.
/// With length framing each field boundary is unambiguous.
#[test]
fn hash_length_framing_prevents_path_content_split_collision() {
    // spec: LIFE-35
    let dir_ab_c = tmp("framing-ab-c");
    std::fs::create_dir_all(dir_ab_c.join("ab")).unwrap();
    std::fs::write(dir_ab_c.join("ab").join("x"), b"c").unwrap();
    // Use a flat file named "ab" with content "c" in one dir...
    let dir1 = tmp("framing-flat-ab-c");
    std::fs::write(dir1.join("ab"), b"c").unwrap();

    // ...and a flat file named "a" with content "bc" in another dir.
    let dir2 = tmp("framing-flat-a-bc");
    std::fs::write(dir2.join("a"), b"bc").unwrap();

    let h1 = hash_path(&dir1).unwrap();
    let h2 = hash_path(&dir2).unwrap();
    assert_ne!(
        h1, h2,
        "entry ('ab','c') must not collide with ('a','bc') under length framing"
    );
}

/// A regular file whose name is the same as a symlink's target-rel path
/// must hash differently from that symlink, so the two are not confused.
/// The old framing used a `"symlink:"` key prefix that could be matched
/// by a real file; the new framing uses a 1-byte type tag.
#[cfg(unix)]
#[test]
fn hash_type_tag_prevents_file_symlink_collision() {
    // spec: LIFE-35
    // Dir 1: a regular file named "foo" with content = "/target".
    let dir1 = tmp("tag-file");
    std::fs::write(dir1.join("foo"), b"/target").unwrap();

    // Dir 2: a symlink named "foo" pointing to "/target".
    let dir2 = tmp("tag-symlink");
    std::os::unix::fs::symlink("/target", dir2.join("foo")).unwrap();

    let h1 = hash_path(&dir1).unwrap();
    let h2 = hash_path(&dir2).unwrap();
    assert_ne!(
        h1, h2,
        "a file and a symlink with matching name/content must not collide"
    );
}

/// A single symlink hashed directly via `hash_path` must not collide with
/// a single regular file whose raw bytes equal the symlink's target string.
#[cfg(unix)]
#[test]
fn hash_single_file_vs_single_symlink_distinct() {
    // spec: LIFE-35
    let dir = tmp("single-vs-sym");

    let file_path = dir.join("f");
    std::fs::write(&file_path, b"/target").unwrap();

    let sym_path = dir.join("s");
    std::os::unix::fs::symlink("/target", &sym_path).unwrap();

    let h_file = hash_path(&file_path).unwrap();
    let h_sym = hash_path(&sym_path).unwrap();
    assert_ne!(
        h_file, h_sym,
        "file with content '/target' must not collide with symlink -> '/target'"
    );
}

/// Two entries where swapping path/content bytes would look identical
/// without length framing: `("abc", "")` vs `("ab", "c")`.
#[test]
fn hash_length_framing_empty_content_vs_suffix() {
    // spec: LIFE-35
    let dir1 = tmp("framing-abc-empty");
    std::fs::write(dir1.join("abc"), b"").unwrap();

    let dir2 = tmp("framing-ab-c2");
    std::fs::write(dir2.join("ab"), b"c").unwrap();

    let h1 = hash_path(&dir1).unwrap();
    let h2 = hash_path(&dir2).unwrap();
    assert_ne!(
        h1, h2,
        "entry ('abc','') must not collide with ('ab','c') under length framing"
    );
}
