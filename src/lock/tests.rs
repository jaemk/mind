#![cfg(test)]

use super::*;
use crate::error::MindError;
use std::sync::atomic::{AtomicU32, Ordering};

static COUNTER: AtomicU32 = AtomicU32::new(0);

fn temp_paths(label: &str) -> (Paths, std::path::PathBuf) {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let base = std::env::temp_dir().join(format!("mind-lock-{}-{n}-{label}", std::process::id()));
    let paths = Paths::new(base.join("mind"), base.join("claude"));
    (paths, base)
}

fn cleanup(base: &std::path::Path) {
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn exclusive_lock_on_fresh_home_succeeds() {
    // spec: STO-42
    let (paths, base) = temp_paths("excl");
    let mut lock = open(&paths).expect("open lock on fresh mind home");
    let _guard = lock.write().expect("exclusive acquire should succeed");
    let holder = read_holder(&paths.lock_file()).expect("an exclusive holder is recorded");
    assert_eq!(holder.pid, std::process::id());
    drop(_guard);
    assert!(
        !holder_path(&paths.lock_file()).exists(),
        "the holder record is removed on release"
    );
    cleanup(&base);
}

#[test]
fn shared_lock_on_fresh_home_succeeds() {
    // spec: STO-42
    let (paths, base) = temp_paths("shared");
    let lock = open(&paths).expect("open lock on fresh mind home");
    let _guard = lock.read().expect("shared acquire should succeed");
    let mut other = open(&paths).expect("second handle");
    assert!(
        other.try_write().is_none(),
        "a shared holder blocks an exclusive writer"
    );
    drop(_guard);
    assert!(
        other.try_write().is_some(),
        "released: the writer now acquires"
    );
    cleanup(&base);
}

#[test]
fn two_shared_locks_coexist() {
    // Two separate RwLock handles on the same file can both hold a read lock.
    // spec: STO-41 STO-42
    let (paths, base) = temp_paths("twoshared");
    // Ensure the mind home and lock file exist first.
    mkdir_p(&paths.mind_home).unwrap();
    let lock_path = paths.lock_file();

    let f1 = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&lock_path)
        .unwrap();
    let f2 = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&lock_path)
        .unwrap();

    let l1 = RwLock::new(f1);
    let l2 = RwLock::new(f2);

    // Both shared guards held at the same time.
    let _g1 = l1.read().expect("first shared lock");
    // A second shared lock must not block - use try_read to avoid blocking.
    let _g2 = l2
        .try_read()
        .expect("second shared lock should succeed while first is held");
    cleanup(&base);
}

#[test]
fn exclusive_lock_excludes_a_second_exclusive_holder() {
    // Hold an exclusive lock on one handle; a second handle's try_write must
    // be refused while the first is held, then succeed once it is dropped.
    // This is the core mutual-exclusion guarantee; it would fail if write()
    // did not take a real OS-level exclusive lock.
    // spec: STO-41 STO-42
    let (paths, base) = temp_paths("exclexcl");
    mkdir_p(&paths.mind_home).unwrap();
    let lock_path = paths.lock_file();

    let f1 = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&lock_path)
        .unwrap();
    let f2 = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&lock_path)
        .unwrap();
    let mut l1 = RwLock::new(f1);
    let mut l2 = RwLock::new(f2);

    let g1 = l1.write().expect("first exclusive lock");
    assert!(
        l2.try_write().is_err(),
        "a second exclusive lock must be refused while the first is held"
    );
    drop(g1);
    // After release the second exclusive lock must now succeed.
    let _g2 = l2
        .try_write()
        .expect("second exclusive lock should succeed after the first is released");
    cleanup(&base);
}

#[test]
fn exclusive_lock_excludes_a_shared_reader() {
    // A held exclusive lock must block shared readers too: a reader must not
    // observe a writer mid-update. try_read must be refused while the
    // exclusive lock is held.
    // spec: STO-41 STO-42
    let (paths, base) = temp_paths("exclshared");
    mkdir_p(&paths.mind_home).unwrap();
    let lock_path = paths.lock_file();

    let f1 = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&lock_path)
        .unwrap();
    let f2 = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&lock_path)
        .unwrap();
    let mut l1 = RwLock::new(f1);
    let l2 = RwLock::new(f2);

    let g1 = l1.write().expect("exclusive lock");
    assert!(
        l2.try_read().is_err(),
        "a shared reader must be refused while an exclusive lock is held"
    );
    drop(g1);
    let _g2 = l2
        .try_read()
        .expect("shared read should succeed after the exclusive lock is released");
    cleanup(&base);
}

#[test]
fn shared_lock_excludes_an_exclusive_writer() {
    // A held shared lock must block a would-be exclusive writer: the writer
    // cannot begin a mutation while a reader holds the snapshot.
    // spec: STO-41 STO-42
    let (paths, base) = temp_paths("sharedexcl");
    mkdir_p(&paths.mind_home).unwrap();
    let lock_path = paths.lock_file();

    let f1 = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&lock_path)
        .unwrap();
    let f2 = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&lock_path)
        .unwrap();
    let l1 = RwLock::new(f1);
    let mut l2 = RwLock::new(f2);

    let g1 = l1.read().expect("shared lock");
    assert!(
        l2.try_write().is_err(),
        "an exclusive writer must be refused while a shared lock is held"
    );
    drop(g1);
    let _g2 = l2
        .try_write()
        .expect("exclusive write should succeed after the shared lock is released");
    cleanup(&base);
}

#[test]
fn exclusive_write_blocks_until_holder_releases() {
    // End-to-end through the public API (open + write): a second exclusive
    // acquisition must BLOCK (not error, not proceed) until the first is
    // released. We prove blocking by ordering: A sets a flag just before it
    // releases, and B must find it set once it acquires. A non-locking
    // implementation would let B proceed during A's hold and find it unset.
    // spec: STO-42
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use std::time::Duration;

    let (paths, base) = temp_paths("blockwait");
    mkdir_p(&paths.mind_home).unwrap();
    let paths = Arc::new(paths);
    let a_acquired = Arc::new(AtomicBool::new(false));
    let a_released = Arc::new(AtomicBool::new(false));

    let hold = Duration::from_millis(300);
    let p_a = Arc::clone(&paths);
    let acq_a = Arc::clone(&a_acquired);
    let rel_a = Arc::clone(&a_released);
    let a = std::thread::spawn(move || {
        let mut lock = open(&p_a).expect("open A");
        let guard = lock.write().expect("A exclusive");
        // Signal acquisition before the hold so B contends for real. A fixed
        // head-start sleep is unreliable on a loaded runner: it can oversleep
        // past the whole hold, so B starts after A already released.
        acq_a.store(true, Ordering::SeqCst);
        // Hold long enough that B must observe the release ordering.
        std::thread::sleep(hold);
        rel_a.store(true, Ordering::SeqCst);
        drop(guard);
    });

    // Wait until A actually holds the exclusive lock.
    while !a_acquired.load(Ordering::SeqCst) {
        std::thread::yield_now();
    }

    let p_b = Arc::clone(&paths);
    let rel_b = Arc::clone(&a_released);
    let b = std::thread::spawn(move || {
        let mut lock = open(&p_b).expect("open B");
        let _guard = lock.write().expect("B exclusive");
        // When B finally acquires, A must already have released.
        assert!(
            rel_b.load(Ordering::SeqCst),
            "B acquired the exclusive lock before A released it (no mutual exclusion)"
        );
    });

    a.join().unwrap();
    b.join().unwrap();
    cleanup(&base);
}

#[test]
fn a_bounded_wait_gives_up_on_a_busy_lock_and_names_its_holder() {
    // spec: TUI-95
    use std::time::{Duration, Instant};
    let (paths, base) = temp_paths("bounded");
    let mut holder = open(&paths).expect("open the holder's lock");
    let mut other = open(&paths).expect("open a second handle");
    let patience = Duration::from_millis(250);

    let held = holder.write().expect("exclusive acquire");
    let started = Instant::now();
    let refusals = [
        other
            .write_within(patience)
            .err()
            .expect("busy for a write"),
        other.read_within(patience).err().expect("busy for a read"),
    ];
    assert!(
        started.elapsed() >= patience * 2,
        "it waits before it gives up"
    );
    for e in refusals {
        assert_eq!(e.kind(), "lock-busy");
        let text = e.to_string();
        let pid = format!("pid {}", std::process::id());
        assert!(text.contains(&pid), "{text}");
    }
    drop(held);

    // A shared holder records nothing, so there is no one to name.
    let held = holder.read().expect("shared acquire");
    drop(other.read_within(patience).expect("readers share the lock"));
    let e = other
        .write_within(patience)
        .err()
        .expect("busy for a write");
    assert!(!e.to_string().contains("pid"), "{e}");
    drop(held);

    let guard = other
        .write_within(Duration::ZERO)
        .expect("the lock is free");
    assert!(read_holder(&paths.lock_file()).is_some(), "it is recorded");
    drop(guard);
    assert!(!holder_path(&paths.lock_file()).exists());
    cleanup(&base);
}

#[test]
fn a_bounded_wait_gets_the_lock_that_is_released_in_time() {
    // spec: TUI-95
    use std::time::Duration;
    let (paths, base) = temp_paths("bounded-released");
    let mut holder = open(&paths).expect("open the holder's lock");
    let mut other = open(&paths).expect("open a second handle");
    std::thread::scope(|s| {
        let held = holder.write().expect("exclusive acquire");
        let waiter = s.spawn(|| other.write_within(Duration::from_secs(60)).is_ok());
        std::thread::sleep(Duration::from_millis(200));
        drop(held);
        assert!(waiter.join().unwrap());
    });
    cleanup(&base);
}

#[test]
fn exclusive_holder_records_itself_until_released() {
    // spec: STO-84
    let (paths, base) = temp_paths("holder");
    let lock_path = paths.lock_file();
    let mut lock = open(&paths).expect("open lock");
    let guard = lock.write().expect("exclusive acquire");
    let holder = read_holder(&lock_path).expect("a live holder is recorded");
    assert_eq!(holder.pid, std::process::id());
    assert!(holder.command.starts_with("mind"), "{holder:?}");
    assert!(holder.started > 0);
    drop(guard);
    assert!(
        !holder_path(&lock_path).exists(),
        "the record is removed on release"
    );
    cleanup(&base);
}

#[test]
fn try_write_records_the_holder_and_shared_holders_record_nothing() {
    // spec: STO-84
    let (paths, base) = temp_paths("holder-try");
    let lock_path = paths.lock_file();
    {
        let lock = open(&paths).expect("open lock");
        let _shared = lock.read().expect("shared acquire");
        assert!(
            !holder_path(&lock_path).exists(),
            "a reader records nothing"
        );
    }
    let mut lock = open(&paths).expect("open lock");
    let guard = lock.try_write().expect("uncontended try_write");
    let holder = read_holder(&lock_path).expect("a held lock records its holder");
    assert_eq!(holder.pid, std::process::id());
    drop(guard);
    assert!(!holder_path(&lock_path).exists());
    cleanup(&base);
}

#[test]
fn a_stale_or_garbled_record_names_no_holder() {
    // spec: STO-85
    let (paths, base) = temp_paths("holder-stale");
    mkdir_p(&paths.mind_home).unwrap();
    let lock_path = paths.lock_file();
    let record = holder_path(&lock_path);
    std::fs::write(&record, b"not json").unwrap();
    assert_eq!(read_holder(&lock_path), None);
    assert_eq!(wait_label(&lock_path), WAITING);
    // A pid past any real pid_max: the holder crashed and left its record.
    let dead = Holder {
        pid: i32::MAX as u32,
        command: "mind upgrade".into(),
        cwd: None,
        started: 0,
    };
    std::fs::write(&record, serde_json::to_vec(&dead).unwrap()).unwrap();
    assert_eq!(read_holder(&lock_path), None);
    assert_eq!(wait_label(&lock_path), WAITING);
    cleanup(&base);
}

#[test]
fn a_record_from_another_version_still_parses() {
    // spec: STO-86
    let (paths, base) = temp_paths("holder-compat");
    mkdir_p(&paths.mind_home).unwrap();
    let lock_path = paths.lock_file();
    let pid = std::process::id();
    std::fs::write(
        holder_path(&lock_path),
        format!(r#"{{"pid":{pid},"command":"mind sync","host":"x","extra":[1]}}"#),
    )
    .unwrap();
    let h = read_holder(&lock_path).expect("unknown fields ignored, started defaulted");
    assert_eq!(h.command, "mind sync");
    assert_eq!(h.started, 0);
    cleanup(&base);
}

#[test]
fn a_lock_held_without_a_record_keeps_the_bare_label() {
    // spec: STO-86 -- an older `mind` holds the lock but writes no record.
    let (paths, base) = temp_paths("holder-old");
    mkdir_p(&paths.mind_home).unwrap();
    let lock_path = paths.lock_file();
    let mut old = RwLock::new(
        OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&lock_path)
            .unwrap(),
    );
    let _held = old.write().unwrap();
    assert!(!holder_path(&lock_path).exists());
    assert_eq!(wait_label(&lock_path), WAITING);
    assert_eq!(
        std::fs::metadata(&lock_path).unwrap().len(),
        0,
        "the lock file itself stays empty"
    );
    cleanup(&base);
}

#[test]
fn wait_label_names_a_live_holder() {
    // spec: STO-85 PRG-4
    let h = Holder {
        pid: 42,
        command: "mind upgrade --yes".into(),
        cwd: Some("/w".into()),
        started: 1000,
    };
    assert_eq!(
        h.label(1075),
        "waiting for another mind command to finish: mind upgrade --yes (pid 42, running 1m15s)"
    );
    assert_eq!(elapsed(9), "9s");
    assert_eq!(elapsed(3600 + 120 + 5), "1h02m");
}

#[test]
fn holder_command_drops_url_credentials() {
    // spec: STO-84
    assert_eq!(
        redact_userinfo("https://user:tok@github.com/o/r"),
        "https://github.com/o/r"
    );
    assert_eq!(
        redact_userinfo("ssh://git@host/o/r#a@b"),
        "ssh://host/o/r#a@b"
    );
    assert_eq!(redact_userinfo("o/r@v1"), "o/r@v1");
    assert_eq!(redact_userinfo("--yes"), "--yes");
}

#[test]
fn lock_failure_is_io_error_with_lock_path() {
    // When we cannot open the lock file (e.g. the path is a directory),
    // the error must be MindError::Io carrying the lock file path.
    // spec: STO-42
    let (paths, base) = temp_paths("err");
    // Create the mind home directory first.
    mkdir_p(&paths.mind_home).unwrap();
    let lock_path = paths.lock_file();
    // Make the lock path a directory so opening it as a file fails.
    std::fs::create_dir_all(&lock_path).unwrap();

    let result = open(&paths);
    cleanup(&base);
    match result {
        Err(MindError::Io { path, .. }) => {
            assert_eq!(path, lock_path, "Io error should carry the lock path");
        }
        Ok(_) => panic!("expected an error when lock path is a directory"),
        Err(e) => panic!("unexpected error variant: {e:?}"),
    }
}
