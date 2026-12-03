#![cfg(test)]

use super::*;
use crate::commands::test_support::*;

#[test]
fn a_release_whose_mind_toml_cannot_be_fetched_counts_as_fitting() {
    // spec: VER-41 -- a failed tag fetch warns and keeps the release
    // selectable rather than failing the resolution.
    // A repo with no `origin` remote: the fetch fails locally, never
    // reaching a network or an enclosing checkout's remote.
    let (_paths, base) = ns_paths();
    let not_a_repo = base.join("no-origin");
    std::fs::create_dir_all(&not_a_repo).unwrap();
    let init = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(&not_a_repo)
        .status()
        .expect("run git");
    assert!(init.success());
    let rel = crate::version::Release {
        tag: "v1.0.0".into(),
        version: crate::version::Version::parse("1.0.0").unwrap(),
        commit: "0".repeat(40),
    };
    let url = not_a_repo.to_string_lossy().into_owned();
    assert_eq!(
        release_needs_newer_mind("s", &url, &not_a_repo, true, &rel),
        None
    );
    let _ = std::fs::remove_dir_all(&base);
}
