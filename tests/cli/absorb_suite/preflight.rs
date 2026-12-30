//! What `absorb` refuses before it changes anything, and what it puts back when a
//! step fails.

use super::*;

/// A destination that holds a committed `skills/review`, edited since.
fn with_local_edits(sb: &Sandbox) -> PathBuf {
    let existing = sb.dest.join("skills/review/SKILL.md");
    write_file(&existing, "# committed\n");
    git(&sb.dest, &["add", "-A"]);
    git(&sb.dest, &["commit", "-qm", "add review"]);
    write_file(&existing, "# edited, not committed\n");
    write_file(&sb.dest.join("skills/review/new.md"), "# not added\n");
    existing
}

/// The destination of [`with_local_edits`] and the lobe entry are as they were.
fn assert_untouched(sb: &Sandbox, r: &Run) {
    assert!(!r.success, "{} {}", r.stdout, r.stderr);
    let read = |rel: &str| std::fs::read_to_string(sb.dest.join(rel)).unwrap_or_default();
    assert_eq!(read("skills/review/SKILL.md"), "# edited, not committed\n");
    assert_eq!(read("skills/review/new.md"), "# not added\n");
    assert_eq!(last_commit_msg(&sb.dest), "add review");
    assert_eq!(
        git_status(&sb.dest),
        " M skills/review/SKILL.md\n?? skills/review/new.md\n",
        "nothing may stay staged"
    );
    let lobe = sb.claude_home.join("skills/review");
    assert!(lobe.join("SKILL.md").is_file() && !is_symlink(&lobe));
    assert!(!sb.mind_home.join("manifest.json").exists());
}

#[test]
fn abs10_force_keeps_the_destination_when_the_item_is_refused() {
    // spec: ABS-10 ABS-14 ABS-6 -- the old content was deleted before the
    // symlink was found.
    let sb = Sandbox::new();
    let lobe = sb.place_unmanaged_skill("review");
    std::os::unix::fs::symlink("SKILL.md", lobe.join("link.md")).unwrap();
    with_local_edits(&sb);
    let r = sb.mind(&[
        "absorb",
        "review",
        "--to",
        &sb.dest_spec(),
        "--force",
        "--yes",
    ]);
    assert!(
        r.stderr.contains("must not contain symlinks"),
        "{}",
        r.stderr
    );
    assert_untouched(&sb, &r);
}

#[test]
fn abs10_force_puts_the_destination_back_when_the_commit_fails() {
    // spec: ABS-10 ABS-6
    let sb = Sandbox::new();
    sb.place_unmanaged_skill("review");
    with_local_edits(&sb);
    // No identity to commit as: `git add` works and `git commit` does not.
    git(&sb.dest, &["config", "--unset", "user.name"]);
    git(&sb.dest, &["config", "--unset", "user.email"]);
    git(&sb.dest, &["config", "user.useConfigOnly", "true"]);
    let r = sb.mind_env(
        &[
            "absorb",
            "review",
            "--to",
            &sb.dest_spec(),
            "--force",
            "--yes",
        ],
        &[
            ("GIT_CONFIG_GLOBAL", "/dev/null"),
            ("GIT_CONFIG_SYSTEM", "/dev/null"),
        ],
    );
    assert_untouched(&sb, &r);
    assert!(
        !sb.mind_home.join(".tmp/absorb-backup/replaced").exists(),
        "the copy kept aside is dropped"
    );
}

#[test]
fn abs5_content_the_destination_already_holds_needs_no_commit() {
    // spec: ABS-5 ABS-6 -- `git commit` with nothing to commit failed the absorb.
    let sb = Sandbox::new();
    let lobe = sb.place_unmanaged_skill("review");
    let content = std::fs::read_to_string(lobe.join("SKILL.md")).unwrap();
    write_file(&sb.dest.join("skills/review/SKILL.md"), &content);
    git(&sb.dest, &["add", "-A"]);
    git(&sb.dest, &["commit", "-qm", "copied by hand"]);
    let r = sb.mind(&[
        "absorb",
        "review",
        "--to",
        &sb.dest_spec(),
        "--force",
        "--yes",
    ]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert!(is_symlink(&lobe));
    assert_eq!(last_commit_msg(&sb.dest), "copied by hand");
}

#[test]
fn abs17_a_source_the_policy_does_not_allow_is_refused_up_front() {
    // spec: ABS-17 POL-12 -- `learn` skips such a source, so the lobe entry was
    // removed, nothing was installed, and absorb reported success.
    for registered in [true, false] {
        let sb = Sandbox::new();
        let lobe = sb.place_unmanaged_skill("review");
        if registered {
            let r = sb.mind(&["meld", &sb.dest_spec(), "--register-only"]);
            assert!(r.success, "{} {}", r.stdout, r.stderr);
        }
        let policy = sb.base.join("policy.toml");
        write_file(
            &policy,
            "[sources]\nlock = true\nallow = [\"local/*/never-match\"]\n",
        );
        let policy = policy.to_string_lossy().into_owned();
        let r = sb.mind_env(
            &["absorb", "review", "--to", &sb.dest_spec(), "--yes"],
            &[("MIND_POLICY_FILE", policy.as_str())],
        );
        assert!(!r.success, "{registered}: {} {}", r.stdout, r.stderr);
        assert!(
            r.stderr.contains("not permitted by the managed policy")
                && r.stderr.contains("hint: managed policy at"),
            "{registered}: {}",
            r.stderr
        );
        assert!(lobe.join("SKILL.md").is_file() && !is_symlink(&lobe));
        assert!(!sb.dest.join("skills").exists(), "{registered}");
        assert_eq!(last_commit_msg(&sb.dest), "init", "{registered}");
    }
}

#[test]
fn abs17_a_name_installed_from_another_source_is_refused_up_front() {
    // spec: ABS-17 CLI-275 -- `learn` leaves the installed item alone, so the
    // lobe entry was removed and nothing took its place.
    let sb = Sandbox::new();
    let other = sb.base.join("other");
    git_init(&other);
    write_file(
        &other.join("skills/review/SKILL.md"),
        "---\ndescription: The other one\n---\n# other review\n",
    );
    git(&other, &["add", "-A"]);
    git(&other, &["commit", "-qm", "add review"]);
    let r = sb.mind(&["meld", &other.to_string_lossy(), "--yes"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);

    // A second lobe holds a skill of that name.
    let lobe2 = sb.base.join("lobe2");
    let mine = lobe2.join("skills/review/SKILL.md");
    write_file(&mine, "# mine\n");
    write_file(
        &sb.mind_home.join("config.toml"),
        &format!("lobes = [{:?}, {lobe2:?}]\n", sb.claude_home),
    );

    let args = ["absorb", "review", "--to", &sb.dest_spec(), "--yes"];
    let r = sb.mind(&args);
    assert!(!r.success, "{} {}", r.stdout, r.stderr);
    assert!(
        r.stderr.contains("installed from 'local/") && r.stderr.contains("/other'"),
        "{}",
        r.stderr
    );
    assert_eq!(std::fs::read_to_string(&mine).unwrap(), "# mine\n");
    assert_eq!(last_commit_msg(&sb.dest), "init");

    // The command it names clears the way.
    assert!(
        r.stderr.contains("`mind forget 'skill:review'`"),
        "{}",
        r.stderr
    );
    let r = sb.mind(&["forget", "skill:review", "--yes"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    let r = sb.mind(&args);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert_eq!(std::fs::read_to_string(&mine).unwrap(), "# mine\n");
    assert!(is_symlink(&lobe2.join("skills/review")));
}

#[test]
fn abs17_an_item_the_destination_has_under_an_older_name_is_refused_up_front() {
    // spec: ABS-17 CLI-321 -- `learn` leaves it alone until `upgrade` renames it.
    let sb = Sandbox::new();
    write_file(&sb.dest.join("skills/review/SKILL.md"), "# older\n");
    write_file(
        &sb.dest.join("mind.toml"),
        "[source]\nnamespace = \"old\"\n",
    );
    git(&sb.dest, &["add", "-A"]);
    git(&sb.dest, &["commit", "-qm", "add review"]);
    let r = sb.mind(&["meld", &sb.dest_spec(), "--yes"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    write_file(&sb.dest.join("mind.toml"), "");
    git(&sb.dest, &["commit", "-qam", "drop the namespace"]);

    let lobe = sb.place_unmanaged_skill("review");
    let args = [
        "absorb",
        "review",
        "--to",
        &sb.dest_spec(),
        "--force",
        "--yes",
    ];
    let r = sb.mind(&args);
    assert!(!r.success, "{} {}", r.stdout, r.stderr);
    assert!(
        r.stderr.contains("skill:old:review is installed from")
            && r.stderr.contains("`mind forget 'skill:old:review'`"),
        "{}",
        r.stderr
    );
    assert!(lobe.join("SKILL.md").is_file() && !is_symlink(&lobe));
    assert_eq!(last_commit_msg(&sb.dest), "drop the namespace");

    let r = sb.mind(&["forget", "skill:old:review", "--yes"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    let r = sb.mind(&args);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert!(is_symlink(&lobe));
}
