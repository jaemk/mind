//! `config`, `completions`, and `man` (spec/cli.md).

use super::*;

#[test]
fn config_lobes_add_list_remove() {
    // spec: CLI-111, CLI-112, CLI-113
    let sb = Sandbox::new();
    let home_a = sb.base.join("lobeA");
    let home_b = sb.base.join("lobeB");
    let (a, b) = (home_a.display().to_string(), home_b.display().to_string());

    assert!(sb.mind(&["config", "lobes", "add", &a]).success);
    assert!(sb.mind(&["config", "lobes", "add", &b]).success);

    let list = sb.mind(&["config", "lobes", "list"]).stdout;
    assert!(list.contains(&a), "{list}");
    assert!(list.contains(&b), "{list}");

    // Configured lobes drive where learn links.
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    assert!(sb.mind(&["learn", "review"]).success);
    assert!(std::fs::symlink_metadata(home_a.join("skills/review")).is_ok());
    assert!(std::fs::symlink_metadata(home_b.join("skills/review")).is_ok());

    // Remove one; it drops from the list, removing a missing one errors.
    assert!(sb.mind(&["config", "lobes", "remove", &a]).success);
    let list2 = sb.mind(&["config", "lobes", "list"]).stdout;
    assert!(!list2.contains(&a), "{list2}");
    assert!(list2.contains(&b), "{list2}");
    let bad = sb.mind(&["config", "lobes", "remove", &a]);
    assert!(!bad.success);
    assert!(
        bad.stderr.contains("not a configured agent home"),
        "{}",
        bad.stderr
    );
}

#[test]
fn an_empty_path_is_not_the_current_directory() {
    // spec: CLI-311
    let sb = Sandbox::new();
    for args in [
        &["config", "lobes", "add", ""][..],
        &["config", "lobes", "remove", ""][..],
        &["link-project", ""][..],
        &["review", ""][..],
    ] {
        let r = sb.mind_cwd(args, &sb.source);
        assert_eq!(r.code, Some(2), "{args:?}: {} {}", r.stdout, r.stderr);
        assert!(
            r.stderr.contains("a value is required"),
            "{args:?}: {}",
            r.stderr
        );
    }
    assert!(!sb.mind_home.join("config.toml").exists());
}

#[test]
fn config_show_creates_default_and_reports_lobes() {
    // spec: CLI-110, STO-15
    let sb = Sandbox::new();
    let cfg_path = sb.mind_home.join("config.toml");
    assert!(!cfg_path.exists());

    // show creates the config with the default lobe (the claude home).
    let show = sb.mind(&["config", "show"]);
    assert!(show.success, "{}", show.stderr);
    assert!(cfg_path.exists(), "config should be created on show");
    assert!(show.stdout.contains("config.toml"), "{}", show.stdout);
    assert!(show.stdout.contains("lobes"), "{}", show.stdout);
    assert!(
        show.stdout.contains(&sb.claude_home.display().to_string()),
        "default lobe should be the claude home: {}",
        show.stdout
    );

    // After adding a lobe, show lists it too.
    let home = sb.base.join("shownLobe").display().to_string();
    assert!(sb.mind(&["config", "lobes", "add", &home]).success);
    assert!(sb.mind(&["config", "show"]).stdout.contains(&home));
}

#[test]
fn a_config_change_keeps_the_users_comments() {
    // spec: STO-99
    let sb = Sandbox::new();
    let (home, new) = (sb.claude_home.display(), sb.base.join("lobe"));
    let text =
        format!("# My lobes.\nlobes = [\n  \"{home}\", # main\n]\n\n# use keys\nssh = true\n");
    let file = sb.mind_home.join("config.toml");
    write(&file, &text);
    let new = new.display().to_string();
    assert!(sb.mind(&["config", "lobes", "add", &new]).success);
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        text.replace("# main\n", &format!("# main\n  \"{new}\",\n"))
    );
    assert!(sb.mind(&["config", "lobes", "remove", &new]).success);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
}

#[cfg(unix)]
#[test]
fn a_config_change_writes_through_a_symlink() {
    // spec: STO-100
    let sb = Sandbox::new();
    let real = sb.base.join("dotfiles/config.toml");
    write(
        &real,
        &format!("lobes = [\"{}\"]\n", sb.claude_home.display()),
    );
    std::fs::create_dir_all(&sb.mind_home).unwrap();
    let file = sb.mind_home.join("config.toml");
    std::os::unix::fs::symlink(&real, &file).unwrap();

    let new = sb.base.join("lobe").display().to_string();
    let r = sb.mind(&["config", "lobes", "add", &new]);
    assert!(r.success, "{}", r.stderr);
    assert!(file.is_symlink(), "config.toml is still the link");
    let text = std::fs::read_to_string(&real).unwrap();
    assert!(text.contains(&new), "{text}");
}

#[test]
fn completions_emit_a_shell_script() {
    // spec: CLI-120
    let sb = Sandbox::new();
    let r = sb.mind(&["completions", "bash"]);
    assert!(r.success, "{}", r.stderr);
    // A bash completion script registers a completion function for `mind`.
    assert!(r.stdout.contains("_mind"), "{}", r.stdout);
    assert!(r.stdout.contains("complete"), "{}", r.stdout);

    // An unknown shell is rejected by the arg parser.
    assert!(!sb.mind(&["completions", "tcsh"]).success);
}

#[test]
fn man_page_renders_roff() {
    // spec: CLI-121
    let sb = Sandbox::new();
    let r = sb.mind(&["man"]);
    assert!(r.success, "{}", r.stderr);
    // roff man pages open with a .TH title header.
    assert!(r.stdout.contains(".TH"), "{}", r.stdout);
    assert!(r.stdout.to_lowercase().contains("mind"), "{}", r.stdout);
    // The subcommand pages the top-level SUBCOMMANDS section references are
    // present in the same output rather than dangling.
    assert!(
        r.stdout.contains(".TH mind-meld") || r.stdout.contains(".TH MIND-MELD"),
        "mind-meld page must follow the top-level page: {}",
        &r.stdout[..r.stdout.len().min(2000)]
    );
    assert!(
        r.stdout.contains(".TH mind-learn") || r.stdout.contains(".TH MIND-LEARN"),
        "mind-learn page must follow the top-level page"
    );
}

// ---- concurrency tests -------------------------------------------------------
