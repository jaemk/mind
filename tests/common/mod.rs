//! Shared helpers for isolated CLI integration fixtures.
//!
//! `tests/cli` and the standalone test crates include this with `mod common;`
//! and use only some of it.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

pub mod src_scan;

/// The per-process fixture counter. `tests/cli` names every temp dir from it,
/// so two modules' fixtures never share a path.
pub static COUNTER: AtomicU32 = AtomicU32::new(0);

/// Reserve a per-process path for a fixture. The owning sandbox removes it on drop.
pub fn fixture_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let base = std::env::temp_dir().join(format!("mind-{label}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    base
}

pub fn write(path: &Path, contents: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, contents).unwrap();
}

pub fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(args)
        .current_dir(dir)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .expect("run git");
    assert!(status.success(), "git {args:?} failed in {dir:?}");
}

/// What a git command prints, trimmed.
pub fn git_out(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "git {args:?} failed in {dir:?}: {out:?}"
    );
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}
