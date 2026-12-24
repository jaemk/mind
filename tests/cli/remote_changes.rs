//! Remotes that change under a melded source, and repositories with nothing to
//! read (spec/cli.md, CLI-55, CLI-90, CLI-210, CLI-285).

use super::*;

const REMOTE: &str = "https://git.example.test/acme/";

/// Run `mind` with [`REMOTE`] rewritten to `sb`'s base dir, so a clone of it is
/// a real one, off the network.
fn remote_mind(sb: &Sandbox, args: &[&str]) -> Run {
    let key = format!("url.file://{}/.insteadOf", sb.base.display());
    sb.mind_env(
        args,
        &[
            ("GIT_CONFIG_COUNT", "1"),
            ("GIT_CONFIG_KEY_0", &key),
            ("GIT_CONFIG_VALUE_0", REMOTE),
        ],
    )
}

/// `sb` with its source melded as a remote.
fn melded_remote() -> Sandbox {
    let sb = Sandbox::new();
    let r = remote_mind(&sb, &["meld", &format!("{REMOTE}agents"), "--yes"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    sb
}

fn issues(r: &Run) -> Vec<(String, String)> {
    let doc: serde_json::Value = serde_json::from_str(&r.stdout).expect("one JSON document");
    let mut found: Vec<(String, String)> = doc["issues"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| {
            (
                i["kind"].as_str().unwrap().to_string(),
                i["message"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    found.sort();
    found
}

#[test]
fn upgrade_follows_a_renamed_default_branch() {
    // spec: CLI-55
    let sb = melded_remote();
    git(&sb.source, &["branch", "-m", "main", "trunk"]);
    sb.edit_source();
    let r = remote_mind(&sb, &["upgrade", "--yes"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert!(!r.stderr.contains("warning"), "{}", r.stderr);
    let text = std::fs::read_to_string(sb.claude_home.join("skills/review/SKILL.md")).unwrap();
    assert!(text.contains("edited"), "{text}");
}

#[test]
fn a_deleted_clone_names_sync_and_is_reported_once() {
    // spec: CLI-210
    let sb = melded_remote();
    std::fs::remove_dir_all(sb.mind_home.join("sources")).unwrap();
    let r = remote_mind(&sb, &["introspect", "--json"]);
    let found = issues(&r);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].0, "no-clone");
    assert!(found[0].1.contains("run `mind sync`"), "{found:?}");

    let r = remote_mind(&sb, &["dump"]);
    assert!(!r.success, "{}", r.stdout);
    assert!(
        r.stderr.contains("has no clone on disk; run `mind sync`"),
        "{}",
        r.stderr
    );

    let r = remote_mind(&sb, &["sync"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert!(issues(&remote_mind(&sb, &["introspect", "--json"])).is_empty());
}

#[test]
fn introspect_reports_a_vanished_linked_directory_once() {
    // spec: CLI-90 CLI-210
    let sb = melded();
    std::fs::remove_dir_all(&sb.source).unwrap();
    let found = issues(&sb.mind(&["introspect", "--json"]));
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].0, "source-scan-failed");
    assert!(found[0].1.contains("mind unmeld"), "{found:?}");
}

#[test]
fn introspect_accepts_a_linked_directory_that_is_not_a_repository() {
    // spec: CLI-90 CLI-27
    let sb = Sandbox::new();
    std::fs::remove_dir_all(sb.source.join(".git")).unwrap();
    let r = sb.mind(&["meld", &sb.source_spec(), "--yes"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    let found = issues(&sb.mind(&["introspect", "--json"]));
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn a_pinned_meld_reads_the_pin_not_the_default_branch() {
    // spec: CLI-285
    let sb = Sandbox::new();
    let bare = sb.base.join("bare.git");
    let bare = bare.to_str().unwrap();
    git(&sb.source, &["clone", "-q", "--bare", ".", bare]);
    let link = format!("file://{bare}/tree/main/skills/review");
    for args in [
        &["meld", bare, "--pin", "branch=main"][..],
        &["meld", bare, "--pin", "HEAD"],
        &["meld", &link],
    ] {
        let sb = Sandbox::new();
        let args: Vec<&str> = args.iter().copied().chain(["--yes"]).collect();
        let r = sb.mind(&args);
        assert!(r.success, "{args:?}: {} {}", r.stdout, r.stderr);
        assert!(sb.claude_home.join("skills/review/SKILL.md").exists());
        let r = sb.mind(&["sync"]);
        assert!(r.success, "{args:?}: {} {}", r.stdout, r.stderr);
    }

    // A remote whose HEAD names a branch it does not have.
    git(&sb.source, &["symbolic-ref", "HEAD", "refs/heads/gone"]);
    let url = format!("{REMOTE}agents");
    let r = remote_mind(&sb, &["meld", &url, "--yes", "--json"]);
    assert!(r.stdout.contains("\"no-commits\""), "{}", r.stdout);
    let clone = sb.mind_home.join("sources/git.example.test/acme/agents");
    assert!(!clone.exists(), "the clone is removed");
    let r = remote_mind(&sb, &["meld", &url, "--pin", "branch=main", "--yes"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert!(sb.claude_home.join("skills/review/SKILL.md").exists());
}

#[test]
fn meld_refuses_a_repository_with_nothing_to_read() {
    // spec: CLI-285
    let sb = Sandbox::new();
    let run = |args: &[&str], kind: &str, text: &str| {
        let r = remote_mind(&sb, args);
        assert!(!r.success, "{}", r.stdout);
        let doc: serde_json::Value = serde_json::from_str(&r.stdout).expect("one JSON document");
        assert_eq!(doc["error"]["kind"], kind, "{doc}");
        let message = doc["error"]["message"].as_str().unwrap();
        assert!(message.contains(text), "{message}");
        let r = sb.mind(&["recall", "--json"]);
        assert!(r.stdout.contains("\"items\": []"), "{}", r.stdout);
    };

    let empty = sb.base.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    git(&empty, &["init", "-q"]);
    let url = format!("{REMOTE}empty");
    run(
        &["meld", &url, "--yes", "--json"],
        "no-commits",
        "has no commits",
    );
    let clone = sb.mind_home.join("sources/git.example.test/acme/empty");
    assert!(!clone.exists(), "the clone is removed");

    let bare = sb.base.join("bare.git");
    let bare = bare.to_str().unwrap();
    git(&sb.source, &["clone", "-q", "--bare", ".", bare]);
    run(
        &["meld", bare, "--yes", "--json"],
        "bare-repository",
        "is a bare git repository",
    );
    // An empty working tree is still linked: files may be on their way.
    let r = sb.mind(&["meld", empty.to_str().unwrap(), "--yes"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
}
