#![cfg(test)]

use super::*;
use std::sync::atomic::{AtomicU64, Ordering};
static NEXT: AtomicU64 = AtomicU64::new(0);

fn dir() -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "mind-journal-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir(&path).unwrap();
    path
}

// spec: LIFE-59
#[test]
fn journal_persists_intents_and_irreversible_decision() {
    let dir = dir();
    let file = dir.join("journal.json");
    let mut journal = Journal::begin(&file).unwrap();
    let intent = Intent::Move {
        from: dir.join("old"),
        to: dir.join("backup"),
        identity: Some((1, 2)),
    };
    journal.record(intent.clone()).unwrap();
    assert_eq!(Journal::load(&file).unwrap().intents, vec![intent]);
    journal.commit().unwrap();
    assert_eq!(Journal::load(&file).unwrap().decision, Decision::Commit);
    let late = journal
        .record(Intent::Move {
            from: dir.join("a"),
            to: dir.join("b"),
            identity: None,
        })
        .unwrap_err();
    assert_eq!(late.kind(), io::ErrorKind::InvalidInput);
    assert!(late.to_string().contains("already committed"), "{late}");
    // The refused record left the journal as committed.
    assert_eq!(Journal::load(&file).unwrap().intents.len(), 1);
    assert!(Journal::begin(&file).is_err());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn malformed_or_unknown_journal_fails_closed() {
    let dir = dir();
    let file = dir.join("journal.json");
    fs::write(
        &file,
        b"{\"version\":2,\"decision\":\"Preparing\",\"intents\":[]}",
    )
    .unwrap();
    assert_eq!(
        Journal::load(&file).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    fs::write(&file, b"{").unwrap();
    assert_eq!(
        Journal::load(&file).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    fs::remove_dir_all(dir).unwrap();
}

/// The version is reported even though nothing else in the file has the shape
/// this mind expects.
// spec: STO-94
#[test]
fn a_journal_of_a_newer_schema_names_its_version() {
    let dir = dir();
    let file = dir.join("journal.json");
    for newer in [
        r#"{"version":3,"phase":"x","steps":{}}"#,
        "{\n  \"version\": 3\n}",
        "{\"version\":3,\"id\":\"x\"}\n{\"Begin\":1}\n",
    ] {
        fs::write(&file, newer).unwrap();
        let err = Journal::load(&file).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        let msg = err.to_string();
        assert!(
            msg.contains("schema version 3") && msg.contains("mind evolve"),
            "{newer}: {msg}"
        );
    }
    fs::remove_dir_all(dir).unwrap();
}

fn hook(label: &str) -> Intent {
    Intent::Hook {
        label: label.into(),
    }
}

// spec: LIFE-59
#[test]
fn each_change_is_one_appended_line() {
    let dir = dir();
    let file = dir.join("journal.json");
    let mut journal = Journal::begin(&file).unwrap();
    let mut before = fs::read(&file).unwrap();
    assert_eq!(before, b"{\"version\":2}\n");
    let mut grew_by_one_line = || {
        let now = fs::read(&file).unwrap();
        assert!(
            now.starts_with(&before),
            "what was written is not rewritten"
        );
        let added = now[before.len()..].iter().filter(|b| **b == b'\n').count();
        assert_eq!(added, 1);
        assert_eq!(now.last(), Some(&b'\n'));
        before = now;
    };
    journal.record(hook("a")).unwrap();
    grew_by_one_line();
    journal.record(hook("b")).unwrap();
    grew_by_one_line();
    journal.pop().unwrap();
    grew_by_one_line();
    assert_eq!(Journal::load(&file).unwrap(), journal);
    journal.commit().unwrap();
    grew_by_one_line();
    assert_eq!(Journal::load(&file).unwrap(), journal);
    assert_eq!(journal.intents, vec![hook("a")]);
    fs::remove_dir_all(dir).unwrap();
}

/// A crash during an append leaves part of a line. What it announced never
/// began, so the entries before it are the journal.
// spec: LIFE-59
#[test]
fn a_cut_short_last_line_is_dropped() {
    let dir = dir();
    let file = dir.join("journal.json");
    let mut journal = Journal::begin(&file).unwrap();
    journal.record(hook("kept")).unwrap();
    let whole = fs::read(&file).unwrap();
    journal.record(hook("cut")).unwrap();
    let full = fs::read(&file).unwrap();
    for end in whole.len()..full.len() {
        fs::write(&file, &full[..end]).unwrap();
        let mut journal = Journal::load(&file).unwrap();
        assert_eq!(journal.intents, vec![hook("kept")], "cut at {end}");
        // The next entry replaces the partial line instead of joining it.
        journal.record(hook("next")).unwrap();
        assert_eq!(
            Journal::load(&file).unwrap().intents,
            vec![hook("kept"), hook("next")],
            "cut at {end}"
        );
    }
    // A commit decision cut short is not a decision.
    fs::write(&file, [&whole[..], b"\"Commit\""].concat()).unwrap();
    assert_eq!(Journal::load(&file).unwrap().decision, Decision::Preparing);
    fs::remove_dir_all(dir).unwrap();
}

// spec: LIFE-61
#[test]
fn a_log_that_no_transaction_writes_fails_closed() {
    let dir = dir();
    let file = dir.join("journal.json");
    let header = "{\"version\":2}\n";
    for (body, reason) in [
        ("\"Undo\"\n", "no intent before it"),
        ("\"Commit\"\n\"Undo\"\n", "follows the commit"),
        ("\"Commit\"\n\"Commit\"\n", "follows the commit"),
        ("\"Rewind\"\n", "unknown variant"),
        ("\n\"Commit\"\n", "EOF"),
        ("{\"Add\":\"HookDone\"} trailing\n", "trailing characters"),
    ] {
        fs::write(&file, format!("{header}{body}")).unwrap();
        let err = Journal::load(&file).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData, "{body:?}");
        assert!(err.to_string().contains(reason), "{body:?}: {err}");
    }
    fs::remove_dir_all(dir).unwrap();
}

/// A mind of schema version 1 kept one JSON document. Recovery reads it, and
/// writes the log form once it changes anything.
// spec: LIFE-61
#[test]
fn a_whole_file_journal_is_read_and_continued_as_a_log() {
    let dir = dir();
    let file = dir.join("journal.json");
    let doc = |decision: &str| {
        serde_json::json!({
            "version": 1, "decision": decision, "intents": [hook("a"), hook("b")]
        })
        .to_string()
    };
    fs::write(&file, doc("Commit")).unwrap();
    assert_eq!(Journal::load(&file).unwrap().decision, Decision::Commit);
    fs::write(&file, doc("Preparing")).unwrap();
    let mut journal = Journal::load(&file).unwrap();
    assert_eq!(journal.intents, vec![hook("a"), hook("b")]);
    journal.pop().unwrap();
    assert!(fs::read(&file).unwrap().starts_with(b"{\"version\":2}\n"));
    assert_eq!(Journal::load(&file).unwrap(), journal);
    assert_eq!(journal.intents, vec![hook("a")]);
    fs::remove_dir_all(dir).unwrap();
}

/// The commit syncs every directory a step changed; one that is gone by then
/// (a staging directory) is not an error.
// spec: LIFE-59
#[test]
fn a_commit_tolerates_a_changed_directory_that_is_gone() {
    let dir = dir();
    let file = dir.join("journal.json");
    let staging = dir.join("staging");
    fs::create_dir(&staging).unwrap();
    fs::write(staging.join("x"), b"new").unwrap();
    let mut journal = Journal::begin(&file).unwrap();
    moved(&mut journal, &staging.join("x"), &dir.join("store"));
    fs::remove_dir(&staging).unwrap();
    journal.commit().unwrap();
    assert_eq!(Journal::load(&file).unwrap().decision, Decision::Commit);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn oversized_intent_is_not_published_or_committed() {
    let dir = dir();
    let file = dir.join("journal.json");
    let mut journal = Journal::begin(&file).unwrap();
    let before = fs::read(&file).unwrap();
    let result = journal.record(Intent::Manifest {
        staged: dir.join("stage"),
        destination: dir.join("manifest"),
        contents: vec![b'0'; MAX_JOURNAL_BYTES / 3 + 1],
        prior: None,
    });
    let err = result.unwrap_err();
    assert!(err.to_string().contains("exceeds size limit"), "{err}");
    assert_eq!(fs::read(&file).unwrap(), before);
    assert_eq!(Journal::load(&file).unwrap().decision, Decision::Preparing);
    fs::remove_dir_all(dir).unwrap();
}

fn moved(journal: &mut Journal, from: &Path, to: &Path) {
    journal
        .record(Intent::Move {
            from: from.to_path_buf(),
            to: to.to_path_buf(),
            identity: identity_of(from),
        })
        .unwrap();
    fs::rename(from, to).unwrap();
}

// spec: LIFE-59
#[test]
fn move_intent_can_be_undone_repeatedly() {
    let dir = dir();
    let file = dir.join("journal.json");
    let original = dir.join("original");
    let backup = dir.join("backup");
    fs::write(&original, b"original content").unwrap();
    let mut journal = Journal::begin(&file).unwrap();
    moved(&mut journal, &original, &backup);
    // Simulate a crash after the undo ran but before the journal shrank.
    undo(&journal.intents[0]).unwrap();
    let mut journal = Journal::load(&file).unwrap();
    journal.undo_to(0).unwrap();
    assert!(Journal::load(&file).unwrap().intents.is_empty());
    assert_eq!(fs::read(&original).unwrap(), b"original content");
    assert!(!backup.exists());
    fs::remove_dir_all(dir).unwrap();
}

// spec: LIFE-59
#[test]
fn rollback_handles_overlapping_moves_after_restart() {
    let dir = dir();
    let file = dir.join("journal.json");
    let original = dir.join("original");
    let backup = dir.join("backup");
    let staging = dir.join("staging");
    fs::write(&original, b"old").unwrap();
    fs::write(&staging, b"new").unwrap();
    let mut journal = Journal::begin(&file).unwrap();
    moved(&mut journal, &original, &backup);
    moved(&mut journal, &staging, &original);
    // Crash after undoing the second move, before recording progress:
    // replay must infer that move was already reversed.
    fs::rename(&original, &staging).unwrap();
    Journal::load(&file).unwrap().undo_to(0).unwrap();
    assert_eq!(fs::read(&original).unwrap(), b"old");
    assert_eq!(fs::read(&staging).unwrap(), b"new");
    fs::remove_dir_all(dir).unwrap();
}

/// An item installed twice in one transaction: undoing the second install must
/// not leave its staged copy where the first one's goes back to.
// spec: LIFE-76
#[test]
fn undoing_an_install_deletes_its_staged_copy() {
    let dir = dir();
    let file = dir.join("journal.json");
    let staged = dir.join(".tmp/staging/skill/a");
    let store = dir.join("store");
    let trash = dir.join(".tmp/tx/1-2");
    fs::create_dir_all(staged.parent().unwrap()).unwrap();
    fs::create_dir_all(&trash).unwrap();
    fs::write(&store, b"old").unwrap();
    let mut journal = Journal::begin(&file).unwrap();
    for (n, body) in ["first", "second"].into_iter().enumerate() {
        fs::write(&staged, body).unwrap();
        moved(&mut journal, &store, &trash.join(n.to_string()));
        moved(&mut journal, &staged, &store);
    }
    // Interrupted after the last step was undone, before the journal shrank.
    undo(&journal.intents[3]).unwrap();
    assert!(!staged.exists());
    Journal::load(&file).unwrap().undo_to(0).unwrap();
    assert_eq!(fs::read(&store).unwrap(), b"old");
    assert!(!staged.exists());
    assert!(fs::read_dir(&trash).unwrap().next().is_none());
    fs::remove_dir_all(dir).unwrap();
}

/// `sed -i` in an item's own hook renames a new file over the store copy.
// spec: LIFE-78 LIFE-64
#[test]
fn a_store_copy_its_hook_replaced_can_still_be_undone() {
    let dir = dir();
    let file = dir.join("journal.json");
    let staged = dir.join(".tmp/staging/agent/a");
    let store = dir.join("store");
    let trash = dir.join(".tmp/tx/1-2");
    fs::create_dir_all(staged.parent().unwrap()).unwrap();
    fs::create_dir_all(&trash).unwrap();
    fs::write(&store, b"old").unwrap();
    let replace = |body: &[u8]| {
        fs::write(dir.join("new"), body).unwrap();
        fs::rename(dir.join("new"), &store).unwrap();
    };
    let mut journal = Journal::begin(&file).unwrap();
    // Twice in one transaction: the store path holds the second copy only.
    for (n, body) in ["first", "second"].into_iter().enumerate() {
        fs::write(&staged, body).unwrap();
        moved(&mut journal, &store, &trash.join(n.to_string()));
        moved(&mut journal, &staged, &store);
        replace(b"by the hook");
        journal.adopt_changes();
        journal.record(Intent::HookDone).unwrap();
        assert_eq!(Journal::load(&file).unwrap(), journal);
    }
    // Anything that replaces it later is not the hook's.
    let read = Journal::load(&file).unwrap();
    replace(b"by another mind");
    assert!(read.check_undo(0).is_err());
    journal.adopt_changes();
    journal.undo_to(0).unwrap();
    assert_eq!(fs::read(&store).unwrap(), b"old");
    fs::remove_dir_all(dir).unwrap();
}

// spec: LIFE-78
#[test]
fn what_a_hook_put_in_place_of_a_link_stays_and_the_rest_is_undone() {
    let dir = dir();
    let file = dir.join("journal.json");
    let (old, new) = (dir.join("old-store"), dir.join("new-store"));
    let links = [dir.join("replaced"), dir.join("deleted"), dir.join("kept")];
    let mut journal = Journal::begin(&file).unwrap();
    for link in &links {
        make_symlink(&old, link).unwrap();
        let (path, target) = (link.clone(), old.clone());
        journal.record(Intent::RemoveLink { path, target }).unwrap();
        fs::remove_file(link).unwrap();
        let (path, target) = (link.clone(), new.clone());
        journal.record(Intent::CreateLink { path, target }).unwrap();
        make_symlink(&new, link).unwrap();
    }
    fs::remove_file(&links[0]).unwrap();
    fs::write(&links[0], b"by the hook").unwrap();
    fs::remove_file(&links[1]).unwrap();
    let count = journal.intents.len();
    journal.adopt_changes();
    assert_eq!(journal.intents.len(), count, "a scope counts them");
    journal.record(Intent::HookDone).unwrap();
    let mut read = Journal::load(&file).unwrap();
    assert_eq!(read, journal);
    read.undo_to(0).unwrap();
    assert_eq!(fs::read(&links[0]).unwrap(), b"by the hook");
    assert_eq!(fs::read_link(&links[1]).unwrap(), old);
    assert_eq!(fs::read_link(&links[2]).unwrap(), old);
    fs::remove_dir_all(dir).unwrap();
}

/// A forced install put its link in place of the user's entry, and its hook put
/// something else there. Twice in one transaction.
// spec: LIFE-78 LIFE-43
#[test]
fn what_a_hook_put_where_the_users_entry_was_makes_way_for_it() {
    let dir = dir();
    let file = dir.join("journal.json");
    let store = dir.join("store");
    let link = dir.join("lobe/x");
    let trash = dir.join(".tmp/tx/1-2");
    fs::create_dir_all(link.parent().unwrap()).unwrap();
    fs::create_dir_all(&trash).unwrap();
    // The first of the two finds a link of mind's there, which it leaves as is.
    make_symlink(&store, &link).unwrap();
    let linked = |journal: &mut Journal| {
        let (path, target) = (link.clone(), store.clone());
        journal.record(Intent::CreateLink { path, target }).unwrap();
    };
    let mut journal = Journal::begin(&file).unwrap();
    linked(&mut journal);
    fs::remove_file(&link).unwrap();
    fs::write(&link, b"the user's").unwrap();
    for n in ["1", "2"] {
        moved(&mut journal, &link, &trash.join(n));
        linked(&mut journal);
        make_symlink(&store, &link).unwrap();
        fs::remove_file(&link).unwrap();
        fs::create_dir(&link).unwrap();
        fs::write(link.join("by-the-hook"), n).unwrap();
        journal.adopt_changes();
        journal.record(Intent::HookDone).unwrap();
    }
    assert!(matches!(journal.intents[0], Intent::CreateLink { .. }));
    // A journal read back does not say who put it there, so it is not touched.
    let mut read = Journal::load(&file).unwrap();
    assert_eq!(read.intents, journal.intents);
    assert!(read.undo_to(1).is_err());
    assert_eq!(fs::read(link.join("by-the-hook")).unwrap(), b"2");

    journal.undo_to(4).unwrap();
    assert_eq!(fs::read(link.join("by-the-hook")).unwrap(), b"1");
    journal.undo_to(1).unwrap();
    assert_eq!(fs::read(&link).unwrap(), b"the user's");
    assert!(fs::read_dir(&trash).unwrap().next().is_none());
    let staging = dir.join(".tmp/staging/1-2");
    assert!(fs::read_dir(staging).unwrap().next().is_none());
    fs::remove_dir_all(dir).unwrap();
}

/// A lobe may be anywhere, also in a directory named like the staging one.
// spec: LIFE-76
#[test]
fn a_foreign_target_is_restored_wherever_its_lobe_is() {
    let dir = dir();
    let target = dir.join(".tmp/staging/skills/a");
    let trash = dir.join("home/.tmp/tx/1-2/1");
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    fs::create_dir_all(trash.parent().unwrap()).unwrap();
    fs::write(&target, b"the user's").unwrap();
    let mut journal = Journal::begin(&dir.join("journal.json")).unwrap();
    moved(&mut journal, &target, &trash);
    journal.undo_to(0).unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"the user's");
    fs::remove_dir_all(dir).unwrap();
}

// spec: LIFE-59
#[test]
fn link_intents_undo_to_the_prior_link() {
    let dir = dir();
    let file = dir.join("journal.json");
    let old = dir.join("old-store");
    let new = dir.join("new-store");
    fs::create_dir(&old).unwrap();
    fs::create_dir(&new).unwrap();
    let link = dir.join("link");
    make_symlink(&old, &link).unwrap();
    let mut journal = Journal::begin(&file).unwrap();
    journal
        .record(Intent::RemoveLink {
            path: link.clone(),
            target: old.clone(),
        })
        .unwrap();
    fs::remove_file(&link).unwrap();
    journal
        .record(Intent::CreateLink {
            path: link.clone(),
            target: new.clone(),
        })
        .unwrap();
    make_symlink(&new, &link).unwrap();
    Journal::load(&file).unwrap().undo_to(0).unwrap();
    assert_eq!(fs::read_link(&link).unwrap(), old);
    // An occupied path is not the transaction's to clobber.
    fs::remove_file(&link).unwrap();
    fs::write(&link, b"user file").unwrap();
    let mut journal = Journal::begin(&dir.join("second.json")).unwrap();
    journal
        .record(Intent::RemoveLink {
            path: link.clone(),
            target: old.clone(),
        })
        .unwrap();
    assert!(journal.undo_to(0).is_err());
    assert_eq!(fs::read(&link).unwrap(), b"user file");
    fs::remove_dir_all(dir).unwrap();
}

// spec: LIFE-60
#[test]
fn committed_manifests_replay_after_partial_publication() {
    let dir = dir();
    let file = dir.join("journal.json");
    let first = dir.join("manifest-one");
    let second = dir.join("manifest-two");
    let mut journal = Journal::begin(&file).unwrap();
    for destination in [&first, &second] {
        journal
            .record(Intent::Manifest {
                staged: destination.with_extension("stage"),
                destination: destination.to_path_buf(),
                contents: b"committed manifest".to_vec(),
                prior: Some(Prior::Contents(crate::hash::fingerprint_bytes(
                    b"old manifest",
                ))),
            })
            .unwrap();
    }
    journal.commit().unwrap();
    fs::write(&first, b"committed manifest").unwrap();
    fs::write(&second, b"old manifest").unwrap();
    let mut journal = Journal::load(&file).unwrap();
    journal.finish_prevalidated_manifests().unwrap();
    journal.finish_prevalidated_manifests().unwrap();
    assert_eq!(fs::read(first).unwrap(), b"committed manifest");
    assert_eq!(fs::read(second).unwrap(), b"committed manifest");
    let undo_err = journal.undo_to(0).unwrap_err();
    assert_eq!(undo_err.kind(), io::ErrorKind::InvalidInput);
    assert!(
        undo_err.to_string().contains("cannot be undone"),
        "a commit is never undone: {undo_err}"
    );
    fs::remove_dir_all(dir).unwrap();
}

// spec: LIFE-64
#[test]
fn a_manifest_changed_since_the_commit_is_not_overwritten() {
    let dir = dir();
    let file = dir.join("journal.json");
    let first = dir.join("manifest-one");
    let second = dir.join("manifest-two");
    fs::write(&first, b"old one").unwrap();
    fs::write(&second, b"old two").unwrap();
    let mut journal = Journal::begin(&file).unwrap();
    for destination in [&first, &second] {
        journal
            .record(Intent::Manifest {
                staged: destination.clone(),
                destination: destination.clone(),
                contents: b"new".to_vec(),
                prior: Some(Prior::of(destination).unwrap()),
            })
            .unwrap();
    }
    journal.commit().unwrap();
    // Another mind writes the second manifest before recovery.
    fs::write(&second, b"written by another mind").unwrap();
    let err = journal.finish_prevalidated_manifests().unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    assert!(err.to_string().contains("changed after"), "{err}");
    // Checked before publishing any: the first is untouched too.
    assert_eq!(fs::read(&first).unwrap(), b"old one");
    assert_eq!(fs::read(&second).unwrap(), b"written by another mind");
    // A destination missing when it had contents is a change as well.
    fs::write(&second, b"old two").unwrap();
    fs::remove_file(&first).unwrap();
    let gone = journal.finish_prevalidated_manifests().unwrap_err();
    assert_eq!(gone.kind(), io::ErrorKind::InvalidData);
    assert!(gone.to_string().contains("changed after"), "{gone}");
    fs::remove_dir_all(dir).unwrap();
}

// spec: LIFE-64
#[test]
fn a_rollback_stops_before_moving_an_entry_it_did_not_put_there() {
    let dir = dir();
    let file = dir.join("journal.json");
    let store = dir.join("store");
    let trash = dir.join("trash");
    let staging = dir.join("staging");
    let link = dir.join("link");
    fs::write(&store, b"old copy").unwrap();
    fs::write(&staging, b"new copy").unwrap();
    let mut journal = Journal::begin(&file).unwrap();
    moved(&mut journal, &store, &trash);
    moved(&mut journal, &staging, &store);
    journal
        .record(Intent::CreateLink {
            path: link.clone(),
            target: store.clone(),
        })
        .unwrap();
    make_symlink(&store, &link).unwrap();
    // Another mind reinstalls the store copy: a different entry.
    let theirs = dir.join("theirs");
    fs::write(&theirs, b"their copy").unwrap();
    fs::rename(&theirs, &store).unwrap();
    let mut journal = Journal::load(&file).unwrap();
    let err = journal.undo_to(0).unwrap_err();
    assert!(err.to_string().contains("no longer what"), "{err}");
    // Nothing was undone, not even the link undone first.
    assert_eq!(fs::read_link(&link).unwrap(), store);
    assert_eq!(fs::read(&store).unwrap(), b"their copy");
    assert_eq!(fs::read(&trash).unwrap(), b"old copy");
    assert_eq!(Journal::load(&file).unwrap().intents.len(), 3);
    fs::remove_dir_all(dir).unwrap();
}

// spec: LIFE-62
#[test]
fn unfinished_hooks_are_reported() {
    let mut journal = Journal::volatile();
    for intent in [
        Intent::Hook { label: "a".into() },
        Intent::HookDone,
        Intent::Hook { label: "b".into() },
    ] {
        journal.record(intent).unwrap();
    }
    assert_eq!(journal.interrupted_hooks(), vec!["b".to_string()]);
}

#[test]
fn trash_entries_are_recognized_by_location() {
    assert!(is_trash(Path::new("/h/.tmp/tx/123-4/1")));
    assert!(!is_trash(Path::new("/h/store/skill/x")));
    assert!(!is_trash(Path::new("/h/.tmp/staging/skill/x")));
}

#[test]
fn lexical_guard_rejects_escape_and_root_itself() {
    assert!(lexically_contained(
        Path::new("/home/a/store/item"),
        Path::new("/home/a/store")
    ));
    for path in [
        "/home/a/store",
        "/home/a/store/../secret",
        "/home/a/storehouse/item",
        "store/item",
    ] {
        assert!(!lexically_contained(
            Path::new(path),
            Path::new("/home/a/store")
        ));
    }
}

#[test]
fn a_symlinked_ancestor_escapes_its_root() {
    let dir = dir();
    let root = dir.join("root");
    let outside = dir.join("outside");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&outside).unwrap();
    make_symlink(&outside, &root.join("hop")).unwrap();
    assert!(!ancestors_confined(&root.join("hop/x"), &root));
    // A missing directory below the symlink does not hide it.
    assert!(!ancestors_confined(&root.join("hop/missing/x"), &root));
    assert!(ancestors_confined(&root.join("x"), &root));
    assert!(ancestors_confined(&root.join("missing/x"), &root));
    fs::remove_dir_all(dir).unwrap();
}

fn roots(dir: &Path) -> Roots {
    Roots {
        homes: vec![dir.join("home")],
        stores: vec![dir.join("home/store")],
        tmps: vec![dir.join("home/.tmp")],
        lobes: vec![dir.join("lobe")],
    }
}

// spec: LIFE-61
#[test]
fn recovery_admits_only_the_moves_a_transaction_makes() {
    let dir = dir();
    let roots = roots(&dir);
    let mv = |from: &str, to: &str| Intent::Move {
        from: dir.join(from),
        to: dir.join(to),
        identity: None,
    };
    for (from, to) in [
        ("home/.tmp/staging/skill/a", "home/store/skill/a"),
        ("home/store/skill/a", "home/.tmp/tx/1-2/1"),
        ("lobe/skills/a", "home/.tmp/tx/1-2/2"),
    ] {
        assert!(roots.check(&mv(from, to)).is_ok(), "{from} -> {to}");
    }
    for (from, to) in [
        // Undo would move a mind-controlled file into a lobe.
        ("home/store/skill/a", "lobe/skills/a"),
        ("lobe/skills/a", "lobe/skills/b"),
        // A lobe entry outside the trash would not be restored by undo.
        ("lobe/skills/a", "home/store/skill/a"),
        // A commit deletes trash: never in a store or a lobe.
        ("home/store/skill/a", "home/store/.tmp/tx/1-2/1"),
        ("home/store/skill/a", "outside/x"),
    ] {
        assert!(roots.check(&mv(from, to)).is_err(), "{from} -> {to}");
    }
    fs::remove_dir_all(dir).unwrap();
}

// spec: LIFE-59
#[test]
fn a_failed_rename_is_forgotten_and_rolls_back_cleanly() {
    let dir = dir();
    let (from, to) = (dir.join("from"), dir.join("to"));
    fs::create_dir(&from).unwrap();
    fs::create_dir(&to).unwrap();
    fs::write(to.join("occupied"), b"x").unwrap();
    let scope = scope();
    // Renaming a directory onto a non-empty one fails, changing nothing.
    assert!(move_path(&from, &to).is_err());
    assert_eq!(active().as_ref().unwrap().len(), 0);
    drop(scope);
    assert!(active().is_none());
    assert!(from.exists() && to.join("occupied").exists());
    fs::remove_dir_all(dir).unwrap();
}

// spec: LIFE-59
#[test]
fn the_journal_size_limit_is_exact() {
    let dir = dir();
    let file = dir.join("journal.json");
    let mut journal = Journal::begin(&file).unwrap();
    let header = fs::metadata(&file).unwrap().len() as usize;
    journal.record(hook("")).unwrap();
    let empty = fs::metadata(&file).unwrap().len() as usize - header;
    journal.pop().unwrap();
    assert_eq!(MAX_JOURNAL_BYTES, 16 * 1024 * 1024);
    // Room for the intent's own undo and for the commit is held back.
    let used = fs::metadata(&file).unwrap().len() as usize;
    let largest = MAX_JOURNAL_BYTES - used - empty - 2 * SETTLE_BYTES;
    let err = journal.record(hook(&"x".repeat(largest + 1))).unwrap_err();
    assert!(err.to_string().contains("exceeds size limit"), "{err}");
    assert_eq!(
        fs::metadata(&file).unwrap().len() as usize,
        used,
        "a refused intent writes nothing"
    );
    journal.record(hook(&"x".repeat(largest))).unwrap();
    assert_eq!(Journal::load(&file).unwrap(), journal);
    // A full journal takes no more intents, and still settles either way.
    assert!(journal.record(Intent::HookDone).is_err());
    journal.pop().unwrap();
    journal.commit().unwrap();
    assert_eq!(Journal::load(&file).unwrap(), journal);
    assert!(fs::metadata(&file).unwrap().len() as usize <= MAX_JOURNAL_BYTES);
    // A file one byte over is refused on load, not parsed.
    fs::write(&file, vec![b' '; MAX_JOURNAL_BYTES + 1]).unwrap();
    let err = Journal::load(&file).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    assert!(err.to_string().contains("exceeds size limit"), "{err}");
    fs::remove_dir_all(dir).unwrap();
}

// spec: LIFE-64
#[test]
fn load_refuses_a_symlinked_or_non_regular_journal() {
    let dir = dir();
    let file = dir.join("journal.json");
    Journal::begin(&file).unwrap();
    let link = dir.join("link.json");
    make_symlink(&file, &link).unwrap();
    let err = Journal::load(&link).unwrap_err();
    assert_eq!(err.raw_os_error(), Some(libc::ELOOP), "{err}");
    let fifo = dir.join("fifo.json");
    let c_path = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
    // SAFETY: `c_path` is a valid NUL-terminated path.
    assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
    let err = Journal::load(&fifo).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    assert!(err.to_string().contains("must be a regular file"), "{err}");
    fs::remove_dir_all(dir).unwrap();
}

fn journal_of(dir: &Path, name: &str, intents: Vec<Intent>) -> Journal {
    let mut journal = Journal::begin(&dir.join(name)).unwrap();
    for intent in intents {
        journal.record(intent).unwrap();
    }
    journal
}

// spec: LIFE-64
#[test]
fn a_rollback_checks_every_link_before_changing_any() {
    let dir = dir();
    let target = dir.join("target");
    let other = dir.join("other");
    let good = dir.join("good");
    make_symlink(&target, &good).unwrap();
    let create = |path: &Path| Intent::CreateLink {
        path: path.to_path_buf(),
        target: target.clone(),
    };
    let remove = |path: &Path| Intent::RemoveLink {
        path: path.to_path_buf(),
        target: target.clone(),
    };
    let file = dir.join("file");
    fs::write(&file, b"user").unwrap();
    let below_file = file.join("child");
    let foreign = dir.join("foreign");
    make_symlink(&other, &foreign).unwrap();
    // The failing step is the oldest, so it is undone last: the newer
    // link must survive the refusal.
    let cases: [(Intent, &str); 4] = [
        (create(&foreign), "no longer the link"),
        (remove(&foreign), "is occupied"),
        (create(&file), "no longer the link"),
        (remove(&file), "is occupied"),
    ];
    for (i, (bad, message)) in cases.into_iter().enumerate() {
        let mut journal = journal_of(&dir, &format!("bad-{i}.json"), vec![bad, create(&good)]);
        let err = journal.undo_to(0).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData, "{i}: {err}");
        assert!(err.to_string().contains(message), "{i}: {err}");
        assert_eq!(fs::read_link(&good).unwrap(), target, "{i}");
        assert_eq!(journal.intents.len(), 2, "{i}");
    }
    assert_eq!(fs::read_link(&foreign).unwrap(), other);
    assert_eq!(fs::read(&file).unwrap(), b"user");
    // An unreadable path is an error too, not an absent one.
    for (i, bad) in [create(&below_file), remove(&below_file)]
        .into_iter()
        .enumerate()
    {
        let mut journal = journal_of(&dir, &format!("below-{i}.json"), vec![bad, create(&good)]);
        assert!(journal.undo_to(0).is_err(), "{i}");
        assert_eq!(fs::read_link(&good).unwrap(), target, "{i}");
    }
    fs::remove_dir_all(dir).unwrap();
}

// spec: LIFE-64
#[test]
fn a_rollback_undoes_the_links_it_created_and_removed() {
    let dir = dir();
    let target = dir.join("target");
    let created = dir.join("created");
    make_symlink(&target, &created).unwrap();
    let kept = dir.join("kept");
    make_symlink(&target, &kept).unwrap();
    let restored = dir.join("restored");
    let mut journal = journal_of(
        &dir,
        "ok.json",
        vec![
            Intent::CreateLink {
                path: created.clone(),
                target: target.clone(),
            },
            Intent::RemoveLink {
                path: kept.clone(),
                target: target.clone(),
            },
            Intent::RemoveLink {
                path: restored.clone(),
                target: target.clone(),
            },
        ],
    );
    journal.undo_to(0).unwrap();
    assert!(
        fs::symlink_metadata(&created).is_err(),
        "created link removed"
    );
    assert_eq!(fs::read_link(&kept).unwrap(), target);
    assert_eq!(fs::read_link(&restored).unwrap(), target, "link recreated");
    assert!(
        Journal::load(&dir.join("ok.json"))
            .unwrap()
            .intents
            .is_empty()
    );
    fs::remove_dir_all(dir).unwrap();
}

// spec: LIFE-64
#[test]
fn undo_leaves_an_entry_that_is_not_its_own() {
    let dir = dir();
    let target = dir.join("target");
    let other = dir.join("other");
    let file = dir.join("file");
    fs::write(&file, b"user").unwrap();
    let foreign = dir.join("foreign");
    make_symlink(&other, &foreign).unwrap();
    for path in [&file, &foreign] {
        for intent in [
            Intent::CreateLink {
                path: path.clone(),
                target: target.clone(),
            },
            Intent::RemoveLink {
                path: path.clone(),
                target: target.clone(),
            },
        ] {
            let err = undo(&intent).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidData, "{intent:?}: {err}");
        }
    }
    assert_eq!(fs::read(&file).unwrap(), b"user");
    assert_eq!(fs::read_link(&foreign).unwrap(), other);
    // A path that is already gone is undone; a link of ours is removed.
    let missing = dir.join("missing");
    undo(&Intent::CreateLink {
        path: missing.clone(),
        target: target.clone(),
    })
    .unwrap();
    assert!(!missing.exists());
    let ours = dir.join("ours");
    make_symlink(&target, &ours).unwrap();
    undo(&Intent::CreateLink {
        path: ours.clone(),
        target: target.clone(),
    })
    .unwrap();
    assert!(fs::symlink_metadata(&ours).is_err());
    make_symlink(&target, &ours).unwrap();
    undo(&Intent::RemoveLink {
        path: ours.clone(),
        target: target.clone(),
    })
    .unwrap();
    assert_eq!(fs::read_link(&ours).unwrap(), target, "already restored");
    for intent in [
        Intent::CreateLink {
            path: file.join("child"),
            target: target.clone(),
        },
        Intent::RemoveLink {
            path: file.join("child"),
            target: target.clone(),
        },
    ] {
        let err = undo(&intent).unwrap_err();
        assert_ne!(err.kind(), io::ErrorKind::NotFound, "{intent:?}: {err}");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn remove_any_removes_files_trees_and_links_only() {
    let dir = dir();
    remove_any(&dir.join("missing")).unwrap();
    let file = dir.join("file");
    fs::write(&file, b"x").unwrap();
    remove_any(&file).unwrap();
    assert!(!file.exists());
    let tree = dir.join("tree");
    fs::create_dir_all(tree.join("sub")).unwrap();
    fs::write(tree.join("sub/f"), b"x").unwrap();
    remove_any(&tree).unwrap();
    assert!(!tree.exists());
    {
        let real = dir.join("real");
        fs::create_dir(&real).unwrap();
        fs::write(real.join("f"), b"keep").unwrap();
        let link = dir.join("link");
        make_symlink(&real, &link).unwrap();
        remove_any(&link).unwrap();
        assert!(fs::symlink_metadata(&link).is_err());
        assert_eq!(fs::read(real.join("f")).unwrap(), b"keep");
        // An error that is not "missing" is reported.
        fs::write(&file, b"x").unwrap();
        assert!(remove_any(&file.join("child")).is_err());
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn empty_trash_deletes_trash_entries_and_their_directory_only() {
    let dir = dir();
    let trash = dir.join(".tmp/tx/1-2");
    fs::create_dir_all(trash.join("2")).unwrap();
    fs::write(trash.join("1"), b"x").unwrap();
    fs::write(trash.join("2/f"), b"x").unwrap();
    let keep = dir.join("store-entry");
    fs::write(&keep, b"keep").unwrap();
    let mv = |to: PathBuf| Intent::Move {
        from: dir.join("from"),
        to,
        identity: None,
    };
    empty_trash(&[
        mv(trash.join("1")),
        mv(trash.join("2")),
        mv(keep.clone()),
        Intent::HookDone,
    ]);
    assert!(!trash.join("1").exists());
    assert!(!trash.join("2").exists());
    assert!(!trash.exists(), "the emptied trash directory is removed");
    assert_eq!(fs::read(&keep).unwrap(), b"keep");
    fs::remove_dir_all(dir).unwrap();
}

fn test_paths(dir: &Path) -> Paths {
    fs::create_dir_all(dir.join("mind")).unwrap();
    fs::create_dir_all(dir.join("claude")).unwrap();
    Paths::new(dir.join("mind"), dir.join("claude"))
}

// spec: LIFE-61
#[test]
fn a_link_or_manifest_intent_must_stay_inside_mind_s_trees() {
    let dir = dir();
    let roots = roots(&dir);
    let link = |path: &str, target: &str| Intent::CreateLink {
        path: dir.join(path),
        target: dir.join(target),
    };
    assert!(
        roots
            .check(&link("lobe/skills/a", "home/store/skill/a"))
            .is_ok()
    );
    let err = roots
        .check(&link("elsewhere/a", "home/store/skill/a"))
        .unwrap_err();
    assert!(err.contains("outside every lobe"), "{err}");
    let err = roots
        .check(&link("lobe/skills/a", "elsewhere/a"))
        .unwrap_err();
    assert!(err.contains("outside every store"), "{err}");
    let manifest = |destination: PathBuf| Intent::Manifest {
        staged: destination.clone(),
        destination,
        contents: b"not a manifest".to_vec(),
        prior: None,
    };
    let err = roots
        .check(&manifest(dir.join("home/other.json")))
        .unwrap_err();
    assert!(err.contains("not a configured home's manifest"), "{err}");
    // The configured manifest passes the destination check; the bad
    // payload is what stops it.
    let err = roots
        .check(&manifest(dir.join("home/manifest.json")))
        .unwrap_err();
    assert!(!err.contains("not a configured home's manifest"), "{err}");
    fs::remove_dir_all(dir).unwrap();
}

// spec: LIFE-61
#[test]
fn pending_and_recovery_see_a_journal_and_report_unreadable_homes() {
    let dir = dir();
    let paths = test_paths(&dir);
    assert!(!pending(&paths).unwrap());
    refuse_pending(&paths).unwrap();
    recover(&paths).unwrap();
    let file = dir.join("mind").join(TX_JOURNAL);
    Journal::begin(&file).unwrap();
    assert!(pending(&paths).unwrap());
    assert!(matches!(
        refuse_pending(&paths),
        Err(MindError::RecoveryPending { .. })
    ));
    recover(&paths).unwrap();
    assert!(!file.exists(), "recovery settles and removes the journal");
    assert!(!pending(&paths).unwrap());
    // A journal that is a symlink is refused, not followed.
    {
        let real = dir.join("real.json");
        Journal::begin(&real).unwrap();
        make_symlink(&real, &file).unwrap();
        let err = recover(&paths).unwrap_err();
        assert!(err.to_string().contains("must not be a symlink"), "{err}");
        assert!(pending(&paths).unwrap());
        fs::remove_file(&file).unwrap();
        // A home that is a file cannot hold a journal: an error, not "none".
        let broken = Paths::new(dir.join("real.json"), dir.join("claude"));
        assert!(pending(&broken).is_err());
        assert!(refuse_pending(&broken).is_err());
        assert!(recover(&broken).is_err());
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_active_journal_path_is_the_first_homes_unless_one_is_open() {
    let dir = dir();
    let home = dir.join("home");
    let durable = Active::new(Some(vec![home.clone(), dir.join("second")]));
    assert_eq!(durable.journal_path(), home.join(TX_JOURNAL));
    assert_eq!(Active::new(None).journal_path(), PathBuf::new());
    assert_eq!(
        Active::home_for(
            &[home.clone(), dir.join("second")],
            Some(&dir.join("second/store"))
        ),
        dir.join("second")
    );
    assert_eq!(Active::home_for(std::slice::from_ref(&home), None), home);
    assert_eq!(Active::home_for(&[], None), PathBuf::new());
    fs::remove_dir_all(dir).unwrap();
}

// spec: LIFE-59
#[test]
fn a_guard_commits_on_success_rolls_back_on_failure_and_joins_an_open_one() {
    let dir = dir();
    let paths = test_paths(&dir);
    let target = dir.join("mind/store/skill/x");
    let link = dir.join("claude/skills/x");
    let journal = dir.join("mind").join(TX_JOURNAL);

    let guard = begin(&paths);
    create_link(&target, &link).unwrap();
    assert!(journal.exists(), "recorded before it is settled");
    guard.settle(&Ok(())).unwrap();
    assert_eq!(
        fs::read_link(&link).unwrap(),
        target,
        "success keeps the link"
    );
    assert!(!journal.exists());
    assert!(active().is_none());

    let guard = begin(&paths);
    remove_link(&link).unwrap();
    assert!(fs::symlink_metadata(&link).is_err());
    guard
        .settle(&Err::<(), _>(MindError::NotInstalled { name: "x".into() }))
        .unwrap();
    assert_eq!(fs::read_link(&link).unwrap(), target, "failure restores it");
    assert!(!journal.exists());
    assert!(active().is_none());

    // An inner guard joins the open transaction and settles nothing.
    let outer = begin(&paths);
    let inner = begin(&paths);
    inner.finish().unwrap();
    assert!(active().is_some());
    let inner = begin(&paths);
    drop(inner);
    assert!(active().is_some(), "a joined guard does not roll back");
    outer.finish().unwrap();
    assert!(active().is_none());
    fs::remove_dir_all(dir).unwrap();
}

// spec: LIFE-62
#[test]
fn a_hook_is_journaled_while_it_runs() {
    let dir = dir();
    let paths = test_paths(&dir);
    let journal = dir.join("mind").join(TX_JOURNAL);
    let guard = begin(&paths);
    hook_started("build", &dir.join("mind/work"));
    assert_eq!(
        Journal::load(&journal).unwrap().intents,
        vec![Intent::Hook {
            label: "build".into()
        }]
    );
    hook_finished();
    assert_eq!(
        Journal::load(&journal).unwrap().intents,
        vec![
            Intent::Hook {
                label: "build".into()
            },
            Intent::HookDone
        ]
    );
    guard.finish().unwrap();
    assert!(!journal.exists());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn removing_a_journal_tolerates_only_a_missing_file() {
    let dir = dir();
    let file = dir.join("journal.json");
    let journal = Journal::begin(&file).unwrap();
    journal.remove().unwrap();
    assert!(!file.exists(), "the journal file is deleted");
    journal.remove().unwrap();
    Journal::volatile().remove().unwrap();
    // A directory in its place cannot be removed as a file.
    fs::create_dir(&file).unwrap();
    assert!(journal.remove().is_err());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_missing_destination_is_unchanged_only_if_it_was_absent() {
    let dir = dir();
    let missing = dir.join("missing");
    check_unchanged(&missing, b"new", &Prior::Absent).unwrap();
    let err = check_unchanged(
        &missing,
        b"new",
        &Prior::Contents(crate::hash::fingerprint_bytes(b"old")),
    )
    .unwrap_err();
    assert!(err.to_string().contains("changed after"), "{err}");
    publish(&missing, b"new").unwrap();
    assert_eq!(fs::read(&missing).unwrap(), b"new");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn path_checks_distinguish_absent_from_unreadable() {
    let dir = dir();
    let file = dir.join("file");
    fs::write(&file, b"x").unwrap();
    assert!(path_present(&file).unwrap());
    assert!(!path_present(&dir.join("missing")).unwrap());
    assert_eq!(Prior::of(&dir.join("missing")).unwrap(), Prior::Absent);
    assert_eq!(
        Prior::of(&file).unwrap(),
        Prior::Contents(crate::hash::fingerprint_bytes(b"x"))
    );
    {
        let dangling = dir.join("dangling");
        make_symlink(&dir.join("nowhere"), &dangling).unwrap();
        assert!(
            path_present(&dangling).unwrap(),
            "a dangling link is present"
        );
        assert!(path_present(&file.join("child")).is_err());
        assert!(Prior::of(&file.join("child")).is_err());
        assert!(check_unchanged(&file.join("child"), b"new", &Prior::Absent).is_err());
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn publish_does_not_rewrite_identical_contents() {
    use std::os::unix::fs::MetadataExt;
    let dir = dir();
    let file = dir.join("manifest");
    fs::write(&file, b"same").unwrap();
    let inode = fs::metadata(&file).unwrap().ino();
    publish(&file, b"same").unwrap();
    assert_eq!(fs::metadata(&file).unwrap().ino(), inode);
    publish(&file, b"different").unwrap();
    assert_eq!(fs::read(&file).unwrap(), b"different");
    assert_ne!(fs::metadata(&file).unwrap().ino(), inode);
    fs::remove_dir_all(dir).unwrap();
}

/// The commit syncs what the transaction moved into place: every file, at any
/// depth, then the directories that name them, all before the decision.
// spec: LIFE-72
#[test]
fn a_commit_syncs_the_contents_of_what_it_moved_into_place() {
    let dir = dir();
    let journal_file = dir.join("journal.json");
    let store = dir.join("store/skill/one");
    fs::create_dir_all(store.join("lib/deep")).unwrap();
    for name in ["SKILL.md", "lib/a.txt", "lib/deep/b.txt"] {
        fs::write(store.join(name), name).unwrap();
    }
    // A link's target is not the item's, and may lead out of the store.
    fs::write(dir.join("outside"), "x").unwrap();
    make_symlink(&dir.join("outside"), &store.join("lib/link")).unwrap();
    // What a later step moved away, and what is about to be deleted.
    let trash = dir.join(".tmp/tx/1/1");
    fs::create_dir_all(&trash).unwrap();
    fs::write(trash.join("old"), "old").unwrap();

    let mut journal = Journal::begin(&journal_file).unwrap();
    let moved = |from: &str, to: PathBuf| Intent::Move {
        from: dir.join(from),
        to,
        identity: None,
    };
    journal
        .record(moved("store/skill/old", trash.clone()))
        .unwrap();
    journal.record(moved("staging/one", store.clone())).unwrap();
    journal
        .record(moved("staging/gone", dir.join("store/skill/gone")))
        .unwrap();
    let undecided = fs::read(&journal_file).unwrap();
    take_synced();
    SYNC_CHECK.with(|c| {
        let (file, before) = (journal_file.clone(), undecided.clone());
        *c.borrow_mut() = Some(Box::new(move || fs::read(&file).unwrap() == before));
    });
    journal.commit().unwrap();
    SYNC_CHECK.with(|c| *c.borrow_mut() = None);
    assert_ne!(fs::read(&journal_file).unwrap(), undecided);

    let synced = take_synced();
    let at = |path: &Path| synced.iter().position(|p| p == path);
    for name in ["SKILL.md", "lib/a.txt", "lib/deep/b.txt"] {
        let file = store.join(name);
        let parent = file.parent().unwrap();
        assert!(at(&file).is_some(), "{name} is not synced: {synced:?}");
        assert!(
            at(&file) < at(parent),
            "{name} is synced after its directory"
        );
    }
    assert!(at(store.parent().unwrap()).is_some());
    assert!(at(&dir.join("outside")).is_none());
    assert!(at(&store.join("lib/link")).is_none());
    assert!(at(&trash.join("old")).is_none());
    fs::remove_dir_all(dir).unwrap();
}

/// An item that is one file is synced itself. A file or directory this user
/// cannot read (a hook can leave one) does not stop the commit.
// spec: LIFE-72
#[test]
fn a_commit_syncs_a_single_file_and_passes_over_what_it_cannot_read() {
    use std::os::unix::fs::PermissionsExt;
    let dir = dir();
    let store = dir.join("store/rule");
    fs::create_dir_all(&store).unwrap();
    let mut journal = Journal::begin(&dir.join("journal.json")).unwrap();
    for name in ["style.md", "locked.md"] {
        fs::write(store.join(name), name).unwrap();
        journal
            .record(Intent::Move {
                from: dir.join("staging").join(name),
                to: store.join(name),
                identity: None,
            })
            .unwrap();
    }
    let locked = store.join("tool/locked");
    fs::create_dir_all(&locked).unwrap();
    journal
        .record(Intent::Move {
            from: dir.join("staging/tool"),
            to: store.join("tool"),
            identity: None,
        })
        .unwrap();
    let mode = |path: &Path, mode| {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    };
    mode(&store.join("locked.md"), 0o000);
    mode(&locked, 0o000);
    take_synced();
    let committed = journal.commit();
    mode(&locked, 0o755);
    committed.unwrap();
    let synced = take_synced();
    assert!(synced.contains(&store.join("style.md")), "{synced:?}");
    assert!(synced.contains(&store), "{synced:?}");
    fs::remove_dir_all(dir).unwrap();
}

/// One failed sync among many is the result, whichever thread it is on.
// spec: LIFE-72
#[test]
fn a_failed_sync_is_reported() {
    let dir = dir();
    let mut files: Vec<PathBuf> = (0..100).map(|n| dir.join(format!("f{n}"))).collect();
    for file in &files {
        fs::write(file, "x").unwrap();
    }
    sync_files(&files).unwrap();
    sync_files(&[]).unwrap();
    // A link is refused when it is opened.
    let link = dir.join("link");
    make_symlink(&files[0], &link).unwrap();
    files.insert(50, link);
    assert!(sync_files(&files).is_err());
    fs::remove_dir_all(dir).unwrap();
}
