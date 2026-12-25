//! What a link's `<ref>` segment resolves to (LNK-3), and what a link that is
//! already melded says about another one (LNK-24).

use super::*;

const V1: &str = "---\ndescription: Review\n---\n# review skill\nversion one\n";
const V2: &str = "---\ndescription: Review\n---\n# review skill\nversion two\n";

/// A repo whose `review` skill says "version one" at tag `v1.0.0` and "version
/// two" on `main`.
fn tagged() -> Sandbox {
    let sb = Sandbox::bare("agents");
    sb.write_and_commit("skills/review/SKILL.md", V1);
    git(&sb.source, &["tag", "v1.0.0"]);
    sb.write_and_commit("skills/review/SKILL.md", V2);
    sb
}

fn installed(sb: &Sandbox) -> String {
    std::fs::read_to_string(sb.claude_home.join("skills/review/SKILL.md")).unwrap()
}

/// The recorded pin of the one melded source.
fn recorded_pin(sb: &Sandbox) -> serde_json::Value {
    let text = std::fs::read_to_string(sb.mind_home.join("sources.json")).unwrap();
    let doc: serde_json::Value = serde_json::from_str(&text).unwrap();
    doc["sources"][0]["pin"].clone()
}

#[test]
fn a_link_to_a_tag_follows_that_tag() {
    // spec: LNK-3
    let sb = tagged();
    for verb in ["learn", "meld"] {
        let r = sb.mind(&[verb, &sb.link("tree/v1.0.0/skills/review"), "--yes"]);
        assert!(r.success, "{verb}: {} {}", r.stdout, r.stderr);
        assert!(installed(&sb).contains("version one"), "{verb}");
        assert!(sb.mind(&["sync"]).success);
        assert!(sb.mind(&["upgrade", "--yes"]).success);
        assert!(
            installed(&sb).contains("version one"),
            "main does not move it"
        );
        let shown = sb.mind(&["recall", "--sources"]).stdout;
        assert!(shown.contains("tag v1.0.0"), "{shown}");
        let r = sb.mind(&["unmeld", &sb.link_name("skills/review"), "--yes"]);
        assert!(r.success, "{} {}", r.stdout, r.stderr);
    }
}

#[test]
fn a_link_ref_that_names_a_branch_and_a_tag_follows_the_branch() {
    // spec: LNK-3
    let sb = tagged();
    git(&sb.source, &["branch", "both", "v1.0.0"]);
    git(&sb.source, &["tag", "both", "main"]);
    let r = sb.mind(&["learn", &sb.link("tree/both/skills/review")]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert!(installed(&sb).contains("version one"));
    let shown = sb.mind(&["recall", "--sources"]).stdout;
    assert!(shown.contains("branch both"), "{shown}");
}

#[test]
fn learn_pin_freezes_a_tag_link_at_the_tags_commit() {
    // spec: LNK-3 CLI-200
    let sb = tagged();
    let r = sb.mind(&["learn", &sb.link("tree/v1.0.0/skills/review"), "--pin"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    git(&sb.source, &["tag", "-f", "v1.0.0", "main"]);
    assert!(sb.mind(&["sync"]).success);
    assert!(sb.mind(&["upgrade", "--yes"]).success);
    assert!(installed(&sb).contains("version one"));
}

#[test]
fn a_link_ref_that_names_nothing_is_refused_and_registers_nothing() {
    // spec: LNK-3 CLI-18
    let sb = tagged();
    let r = sb.mind(&["learn", &sb.link("tree/nope/skills/review")]);
    assert!(!r.success, "{}", r.stdout);
    assert_eq!(
        r.stderr.trim(),
        "error: invalid ref value 'nope': the remote has no branch or tag with this name"
    );
    assert_eq!(source_count(&sb), 0);

    // A pin on the command line stands in for the ref, which is then not read.
    let r = sb.mind(&[
        "meld",
        &sb.link("tree/nope/skills/review"),
        "--pin",
        "tag=v1.0.0",
        "--yes",
    ]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert!(installed(&sb).contains("version one"));
}

#[test]
fn a_tag_link_is_pinned_under_a_require_pinned_policy() {
    // spec: LNK-3 POL-20
    let sb = tagged();
    let policy = sb.base.join("policy.toml");
    write(&policy, "[sources]\npinned = true\n");
    let policy = policy.to_string_lossy().into_owned();
    let env = [("MIND_POLICY_FILE", policy.as_str())];
    let r = sb.mind_env(&["learn", &sb.link("tree/main/skills/review")], &env);
    assert!(!r.success, "a branch link floats: {}", r.stdout);
    let r = sb.mind_env(&["learn", &sb.link("tree/v1.0.0/skills/review")], &env);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
}

#[test]
fn a_melded_link_given_with_another_ref_says_the_ref_is_ignored() {
    // spec: LNK-24
    let sb = tagged();
    let main = sb.link("tree/main/skills/review");
    assert!(sb.mind(&["learn", &main]).success);
    let sha = sb.head_sha();
    for tail in ["v1.0.0", sha.as_str()] {
        let url = sb.link(&format!("tree/{tail}/skills/review"));
        for args in [
            &["learn", url.as_str()][..],
            &["meld", url.as_str(), "--yes"][..],
            &["meld", url.as_str(), "--register-only"][..],
        ] {
            let r = sb.mind(args);
            assert!(r.success, "{args:?}: {} {}", r.stdout, r.stderr);
            let note = r
                .stdout
                .lines()
                .find(|l| l.starts_with("note: ") && l.contains("ignored"))
                .unwrap_or_else(|| panic!("{args:?} prints no note: {}", r.stdout));
            assert!(note.contains(tail), "{note}");
            assert!(note.contains("at branch main"), "{note}");
        }
        // Under --json the result document is all there is.
        let r = sb.mind(&["learn", &url, "--json"]);
        assert!(!r.stdout.contains("note:"), "{}", r.stdout);
        assert_eq!(recorded_pin(&sb)["value"], "main", "nothing moved");
    }
}

#[test]
fn the_command_the_ignored_ref_note_prints_moves_the_link() {
    // spec: LNK-24 CLI-209
    let sb = tagged();
    git(&sb.source, &["branch", "old", "v1.0.0"]);
    let main = sb.link("tree/main/skills/review");
    let r = sb.mind(&["meld", &main, "--namespace", "x", "--yes"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    let r = sb.mind(&[
        "meld",
        &sb.link("tree/old/skills/review"),
        "--namespace",
        "x",
        "--yes",
    ]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    let note = r.stdout.lines().find(|l| l.contains("ignored")).unwrap();
    let runs = run_remedy(&sb, &extract_remedy(note));
    assert!(runs[0].success, "{} {}", runs[0].stdout, runs[0].stderr);
    assert_eq!(source_count(&sb), 1, "the same instance");
    let shown = sb.mind(&["recall", "--sources"]).stdout;
    assert!(shown.contains("branch old"), "{shown}");
}

#[test]
fn a_melded_link_given_with_its_own_ref_prints_no_ref_note() {
    // spec: LNK-24
    let sb = tagged();
    let sha = sb.head_sha();
    for r in ["main", "v1.0.0", sha.as_str()] {
        let url = sb.link(&format!("tree/{r}/skills/review"));
        assert!(sb.mind(&["learn", &url]).success, "{r}");
        for args in [
            &["learn", url.as_str()][..],
            &["meld", url.as_str(), "--register-only"][..],
        ] {
            let out = sb.mind(args).stdout;
            assert!(!out.contains("ignored"), "{args:?}: {out}");
        }
        // `--pin` moves it, so there is nothing to say about the URL's ref.
        let other = sb.link("tree/other/skills/review");
        let out = sb.mind(&["meld", &other, "--pin", "HEAD", "--yes"]).stdout;
        assert!(!out.contains("ignored"), "{out}");
        assert!(
            sb.mind(&["unmeld", &sb.link_name("skills/review"), "--yes"])
                .success
        );
    }
}
