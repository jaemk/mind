//! A symlink inside an item: refused before anything is installed, and
//! reported by `review`.

use super::*;

/// A source whose `aaa` and `zzz` skills install and whose `mid` skill holds a
/// symlink.
fn with_symlink(tag: &str) -> Sandbox {
    let sb = Sandbox::bare(tag);
    for name in ["aaa", "mid", "zzz"] {
        sb.write_and_commit(
            &format!("skills/{name}/SKILL.md"),
            &format!("---\nname: {name}\ndescription: The {name} skill\n---\n# {name}\n"),
        );
    }
    link(&sb, "skills/mid/shared.md");
    sb
}

fn link(sb: &Sandbox, at: &str) {
    std::os::unix::fs::symlink("../aaa/SKILL.md", sb.source.join(at)).unwrap();
}

#[test]
fn a_symlink_in_one_item_refuses_the_batch_before_any_install() {
    // spec: LIFE-68 LIFE-42
    let sb = with_symlink("life68-batch");
    let r = sb.mind(&["meld", &sb.source_spec(), "--yes"]);
    assert!(!r.success, "{} {}", r.stdout, r.stderr);
    assert_eq!(
        r.stderr.matches("must not contain symlinks").count(),
        1,
        "{}",
        r.stderr
    );
    assert!(r.stderr.contains("skills/mid/shared.md"), "{}", r.stderr);
    for name in ["aaa", "mid", "zzz"] {
        assert!(
            !sb.claude_home.join("skills").join(name).exists(),
            "{name} must not be installed: {} {}",
            r.stdout,
            r.stderr
        );
    }

    // The others install by name.
    let r = sb.mind(&["learn", "aaa"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
}

#[test]
fn json_reports_an_item_symlink_by_kind() {
    // spec: LIFE-68 CLI-182
    let sb = with_symlink("life68-json");
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    for args in [
        &["learn", "*", "--yes", "--json"][..],
        &["learn", "*", "--dry-run", "--json"][..],
    ] {
        let r = sb.mind(args);
        assert!(!r.success, "{args:?}: {} {}", r.stdout, r.stderr);
        assert!(
            format!("{}{}", r.stdout, r.stderr).contains("\"item-symlink\""),
            "{args:?}: {} {}",
            r.stdout,
            r.stderr
        );
    }
    assert!(!sb.claude_home.join("skills/aaa").exists());
}

#[test]
fn an_ignored_symlink_does_not_refuse_the_batch() {
    // spec: LIFE-68 IGN-10 CLI-286
    let sb = with_symlink("life68-ignored");
    sb.write_and_commit("mind.toml", "[source]\nignore = [\"shared.md\"]\n");
    let r = sb.mind(&["review", &sb.source_spec()]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    let r = sb.mind(&["meld", &sb.source_spec(), "--yes"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert!(sb.claude_home.join("skills/mid/SKILL.md").exists());
    assert!(!sb.claude_home.join("skills/mid/shared.md").exists());
}

#[test]
fn upgrade_refuses_a_new_symlink_before_upgrading_anything() {
    // spec: LIFE-68
    let sb = Sandbox::bare("life68-upgrade");
    for name in ["aaa", "mid"] {
        sb.write_and_commit(
            &format!("skills/{name}/SKILL.md"),
            &format!("---\nname: {name}\ndescription: v1\n---\n# {name} v1\n"),
        );
    }
    let r = sb.mind(&["meld", &sb.source_spec(), "--yes"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);

    link(&sb, "skills/mid/shared.md");
    sb.write_and_commit(
        "skills/aaa/SKILL.md",
        "---\nname: aaa\ndescription: v2\n---\n# aaa v2\n",
    );
    for args in [&["upgrade", "--dry-run"][..], &["upgrade", "--yes"][..]] {
        let r = sb.mind(args);
        assert!(!r.success, "{args:?}: {} {}", r.stdout, r.stderr);
        assert!(
            r.stderr.contains("must not contain symlinks"),
            "{args:?}: {}",
            r.stderr
        );
    }
    let installed = std::fs::read_to_string(sb.claude_home.join("skills/aaa/SKILL.md")).unwrap();
    assert!(installed.contains("aaa v1"), "{installed}");
}

#[test]
fn review_reports_a_symlink_in_an_item() {
    // spec: CLI-286
    let sb = with_symlink("cli286");
    let r = sb.mind(&["review", &sb.source_spec()]);
    assert!(!r.success, "{} {}", r.stdout, r.stderr);
    let all = format!("{}{}", r.stdout, r.stderr);
    assert!(all.contains("[item-symlink]"), "{all}");
    assert!(
        all.contains("skill:mid: 'skills/mid/shared.md' is a symlink"),
        "{all}"
    );
}
