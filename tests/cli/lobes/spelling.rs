//! A lobe is the directory its path names, however the path is spelled:
//! with `~`, relative, or with `.` components.

use super::*;

/// The lobe paths in `config.toml`.
fn configured(sb: &Sandbox) -> Vec<String> {
    let r = sb.mind(&["config", "lobes", "list", "--json"]);
    parse_json(&r.stdout)["lobes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| {
            l.as_str()
                .or_else(|| l["path"].as_str())
                .unwrap()
                .to_string()
        })
        .collect()
}

/// `~/.claude` is what a fresh `config.toml` holds, so `introspect` must
/// resolve it before deciding that its parent directory is gone.
#[test]
fn introspect_resolves_a_tilde_lobe() {
    // spec: HARN-13 HARN-27
    let sb = Sandbox::new();
    sb.write_config("lobes = [\"~/.claude\", \"~/gone/.agents\"]\n");
    assert!(
        sb.mind_home_sandboxed(&["meld", &sb.source_spec(), "--yes"])
            .success
    );
    assert!(sb.base.join(".claude/skills/review").exists());

    let r = sb.mind_home_sandboxed(&["introspect", "--json"]);
    let issues = parse_json(&r.stdout)["issues"].clone();
    let targets: Vec<&str> = issues
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["kind"] == "vanished-lobe")
        .map(|i| i["target"].as_str().unwrap())
        .collect();
    assert_eq!(targets, ["~/gone/.agents"], "{}", r.stdout);

    // `--fix` prunes only the one that is gone.
    let r = sb.mind_home_sandboxed(&["introspect", "--fix"]);
    assert!(r.success, "{}", r.stderr);
    assert_eq!(configured(&sb), ["~/.claude"]);
    let r = sb.mind_home_sandboxed(&["introspect"]);
    assert!(r.stdout.contains("all good"), "{}", r.stdout);
}

/// The setup of a user who sets no variable: `~/.mind`, and the default lobe
/// written to `config.toml` as `~/.claude`.
fn only_home_set(home: &str) {
    let sb = Sandbox::new();
    let home = sb.base.join(home);
    if home.ends_with("linked") {
        std::fs::create_dir_all(sb.base.join("real")).unwrap();
        std::os::unix::fs::symlink(sb.base.join("real"), &home).unwrap();
    } else {
        std::fs::create_dir_all(&home).unwrap();
    }
    let mind = |args: &[&str]| -> String {
        let out = Command::new(env!("CARGO_BIN_EXE_mind"))
            .args(args)
            .env("HOME", &home)
            .current_dir(&home)
            .env_remove("MIND_HOME")
            .env_remove("CLAUDE_HOME")
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("MIND_DEFAULT_LOBE")
            .env_remove("MIND_AGENT_HOMES")
            .env_remove("MIND_POLICY_FILE")
            .output()
            .expect("run mind");
        assert!(out.status.success(), "{args:?}: {out:?}");
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let config = || std::fs::read_to_string(home.join(".mind/config.toml")).unwrap();
    let skill = home.join(".claude/skills/review/SKILL.md");

    mind(&["meld", &sb.source_spec(), "--yes"]);
    assert!(config().contains("\"~/.claude\""), "{}", config());
    assert!(mind(&["introspect"]).contains("all good"));

    write(&sb.source.join("skills/review/SKILL.md"), "# edited\n");
    git(&sb.source, &["commit", "-qam", "edit"]);
    mind(&["upgrade", "--yes"]);
    assert_eq!(std::fs::read_to_string(&skill).unwrap(), "# edited\n");
    std::fs::remove_file(home.join(".claude/skills/review")).unwrap();
    assert!(mind(&["introspect", "--fix"]).contains("relinked"));
    assert!(skill.is_file());

    mind(&["config", "lobes", "add", "--preset", "codex"]);
    assert!(mind(&["introspect", "--fix"]).contains("all good"));
    assert!(config().contains("\"~/.claude\""), "{}", config());
    for lobe in [".claude", ".agents"] {
        assert!(home.join(lobe).join("skills/review/SKILL.md").is_file());
    }

    // As a shell passes `~/.claude`.
    let default = home.join(".claude").display().to_string();
    mind(&["config", "lobes", "remove", &default]);
    assert!(!config().contains(".claude"), "{}", config());
    mind(&["unmeld", "agents", "--yes"]);
    assert!(!home.join(".agents/skills/review").exists());
    assert!(!home.join(".claude/skills/review").exists());
}

#[test]
fn a_setup_with_only_home_set_stays_clean() {
    // spec: STO-15 HARN-9 HARN-13 HARN-27
    only_home_set("home");
}

#[test]
fn a_home_with_spaces_or_behind_a_symlink_works() {
    // spec: STO-15 HARN-27
    only_home_set("my home's \u{e9}");
    only_home_set("linked");
}

/// A vanished `~` lobe's recorded links go with it.
#[test]
fn introspect_fix_drops_the_links_of_a_vanished_tilde_lobe() {
    // spec: HARN-13 HARN-27
    let sb = Sandbox::new();
    std::fs::create_dir_all(sb.base.join("proj")).unwrap();
    sb.write_config("lobes = [\"~/.claude\", \"~/proj/.agents\"]\n");
    assert!(
        sb.mind_home_sandboxed(&["meld", &sb.source_spec(), "--yes"])
            .success
    );
    let recorded = || std::fs::read_to_string(sb.mind_home.join("manifest.json")).unwrap();
    assert!(recorded().contains("/proj/.agents/"), "{}", recorded());
    std::fs::remove_dir_all(sb.base.join("proj")).unwrap();

    assert!(sb.mind_home_sandboxed(&["introspect", "--fix"]).success);
    assert!(!recorded().contains("/proj/.agents/"), "{}", recorded());
    let r = sb.mind_home_sandboxed(&["introspect"]);
    assert!(r.stdout.contains("all good"), "{}", r.stdout);
}

/// A relative entry names a different directory from each cwd, so running
/// `introspect --fix` elsewhere must not drop it.
#[test]
fn introspect_leaves_a_relative_lobe_alone() {
    // spec: HARN-27
    let sb = Sandbox::new();
    sb.write_config("lobes = [\"~/.claude\", \"./proj/.claude\"]\n");
    let r = sb.mind_home_sandboxed(&["introspect", "--fix"]);
    assert!(r.success, "{}", r.stderr);
    assert!(!r.stdout.contains("proj"), "{}", r.stdout);
    assert_eq!(configured(&sb), ["~/.claude", "./proj/.claude"]);
}

#[test]
fn lobes_remove_matches_any_spelling() {
    // spec: CLI-113 HARN-27
    let sb = Sandbox::new();
    let home = sb.base.display().to_string();
    let remove = |path: &str| {
        sb.run_cwd(
            &["config", "lobes", "remove", path],
            &[("HOME", &home)],
            Some(&sb.base),
        )
    };

    // A shell expands `~`, so the argument is absolute and the entry is not.
    sb.write_config("lobes = [\"~/.claude\", \"~/.agents\"]\n");
    let r = remove(&format!("{home}/.agents"));
    assert!(r.success, "{}", r.stderr);
    assert_eq!(configured(&sb), ["~/.claude"]);

    // The other way around.
    sb.write_config(&format!("lobes = [\"~/.claude\", \"{home}/.agents/\"]\n"));
    let r = remove("~/.agents");
    assert!(r.success, "{}", r.stderr);
    assert_eq!(configured(&sb), ["~/.claude"]);

    // A relative argument, for an entry `add` recorded as absolute.
    for (added, removed) in [("lobe", "./lobe"), ("./lobe", "lobe"), ("./lobe/", "lobe")] {
        let r = sb.mind_cwd_sandboxed(&["config", "lobes", "add", added]);
        assert!(r.success, "{}", r.stderr);
        assert_eq!(configured(&sb).len(), 2);
        let r = remove(removed);
        assert!(r.success, "{added} {removed}: {}", r.stderr);
        assert_eq!(configured(&sb), ["~/.claude"], "{added} {removed}");
    }

    let r = remove("./other");
    assert!(!r.success);
    assert!(
        r.stderr.contains("not a configured agent home"),
        "{}",
        r.stderr
    );
}

/// `--snapshot` freezes the links of the entry it removes, whatever spelling
/// named it.
#[test]
fn lobes_remove_snapshot_matches_any_spelling() {
    // spec: HARN-12 HARN-27
    let sb = Sandbox::new();
    sb.write_config("lobes = [\"~/.claude\", \"~/.agents\"]\n");
    assert!(
        sb.mind_home_sandboxed(&["meld", &sb.source_spec(), "--yes"])
            .success
    );
    let link = sb.base.join(".agents/skills/review");
    let is_link = || std::fs::symlink_metadata(&link).unwrap().is_symlink();
    assert!(is_link());
    let r = sb.mind_home_sandboxed(&["config", "lobes", "remove", "~/.agents", "--snapshot"]);
    assert!(r.success, "{}", r.stderr);
    assert!(!is_link(), "{}", r.stdout);
    assert!(link.join("SKILL.md").is_file());
}

#[test]
fn lobes_add_recognizes_a_configured_lobe_and_records_a_plain_path() {
    // spec: CLI-112 HARN-5 HARN-27
    let sb = Sandbox::new();
    let home = sb.base.display().to_string();
    sb.write_config("lobes = [\"~/.claude\", \"~/.agents\"]\n");
    let r = sb.mind_home_sandboxed(&["config", "lobes", "add", &format!("{home}/.agents")]);
    assert!(r.stdout.contains("already configured"), "{}", r.stdout);
    let r = sb.mind_home_sandboxed(&["config", "lobes", "add", "--preset", "universal"]);
    assert!(r.stdout.contains("already configured"), "{}", r.stdout);
    assert_eq!(configured(&sb), ["~/.claude", "~/.agents"]);

    // `detect` does not offer it again.
    std::fs::create_dir_all(sb.base.join(".agents")).unwrap();
    std::fs::create_dir_all(sb.base.join(".codex")).unwrap();
    let r = sb.mind_env(
        &["config", "lobes", "detect", "--yes"],
        &[("HOME", &home), ("MIND_DETECT_HOME", &home)],
    );
    assert!(r.success, "{}", r.stderr);
    assert_eq!(configured(&sb), ["~/.claude", "~/.agents"]);

    for spelling in ["./proj", "proj", "proj/.", "././proj/"] {
        let r = sb.mind_cwd_sandboxed(&["config", "lobes", "add", spelling]);
        assert!(r.success, "{}", r.stderr);
        let lobes = configured(&sb);
        assert_eq!(lobes.len(), 3, "{spelling}: {lobes:?}");
        assert!(
            lobes[2].ends_with("/proj") && !lobes[2].contains("/./"),
            "{lobes:?}"
        );
    }
}
