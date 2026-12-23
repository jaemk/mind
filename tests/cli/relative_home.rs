//! `MIND_HOME` and the default-lobe variables name the same directory however
//! they are written: relative, with `~`, or blank (the default).
use crate::common;

use common::{fixture_dir, git, write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

/// `<root>/source`: a repo with the skill `one`.
fn skill_source(root: &Path) -> PathBuf {
    let source = root.join("source");
    write(
        &source.join("skills/one/SKILL.md"),
        "---\ndescription: one\n---\n# one\n",
    );
    for args in [
        &["-c", "init.defaultBranch=main", "init", "-q"][..],
        &["config", "user.email", "t@t"],
        &["config", "user.name", "t"],
        &["add", "-A"],
        &["commit", "-qm", "initial"],
    ] {
        git(&source, args);
    }
    source
}

/// Run `mind` in `cwd` with `HOME` at `<root>/home` and only `envs` set of the
/// variables that name a directory.
fn mind(root: &Path, cwd: &Path, envs: &[(&str, &str)], args: &[&str]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_mind"));
    cmd.current_dir(cwd).env("HOME", root.join("home"));
    for var in [
        "MIND_HOME",
        "MIND_HOMES",
        "MIND_DEFAULT_LOBE",
        "CLAUDE_HOME",
        "MIND_AGENT_HOMES",
        "MIND_ABSORB_TO",
        "MIND_DETECT_HOME",
        "MIND_TTY",
    ] {
        cmd.env_remove(var);
    }
    cmd.envs(envs.iter().copied())
        .stdin(Stdio::null())
        .args(args)
        .output()
        .unwrap()
}

fn succeeds(out: Output) -> String {
    assert!(out.status.success(), "{out:?}");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// A fixture root holding `home/` and `work/`, and its source repo.
fn setup(name: &str) -> (PathBuf, PathBuf, String) {
    let root = fixture_dir(name);
    let work = root.join("work");
    std::fs::create_dir_all(root.join("home")).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    let source = skill_source(&root).to_str().unwrap().to_string();
    (root, work, source)
}

fn is_empty(dir: &Path) -> bool {
    std::fs::read_dir(dir).unwrap().next().is_none()
}

// spec: STO-87
#[test]
fn relative_home_installs_and_recovers_manifest() {
    let root = fixture_dir("relative-home");
    let source = skill_source(&root);
    let run = |args: &[&str]| {
        let claude = root.join("claude");
        let envs = [
            ("MIND_HOME", "./state"),
            ("CLAUDE_HOME", claude.to_str().unwrap()),
        ];
        mind(&root, &root, &envs, args)
    };
    succeeds(run(&["meld", source.to_str().unwrap(), "--yes", "--json"]));

    let manifest = root.join("state/manifest.json");
    let journal = root.join("state/.manifest-journal.json");
    assert!(manifest.exists());
    assert!(!journal.exists());
    let contents = std::fs::read(&manifest).unwrap();
    let doc = serde_json::json!({"version": 1, "decision": "Commit", "intents": [{
        "Manifest": {"staged": "./state/manifest.json", "destination": "./state/manifest.json", "contents": contents}
    }]});
    std::fs::write(&journal, serde_json::to_vec(&doc).unwrap()).unwrap();
    succeeds(run(&["recall", "--json"]));
    assert!(!journal.exists());
    succeeds(run(&["forget", "one", "--yes", "--json"]));
    assert!(!journal.exists());
    std::fs::remove_dir_all(root).unwrap();
}

/// The links lead to the store from any directory, not only from the one the
/// install ran in.
// spec: STO-98
#[test]
fn a_relative_home_and_lobe_install_working_links() {
    let (root, work, source) = setup("relative-home-links");
    let envs = [("MIND_HOME", "./state"), ("MIND_DEFAULT_LOBE", "lobe")];
    succeeds(mind(&root, &work, &envs, &["meld", &source, "--yes"]));

    let link = work.join("lobe/skills/one");
    let target = std::fs::read_link(&link).unwrap();
    assert!(target.is_absolute(), "{}", target.display());
    assert!(link.join("SKILL.md").is_file(), "{}", target.display());

    // The same home, named absolutely from another directory.
    let state = work.join("state").display().to_string();
    let lobe = work.join("lobe").display().to_string();
    let envs = [("MIND_HOME", &*state), ("MIND_DEFAULT_LOBE", &*lobe)];
    let out = succeeds(mind(&root, &root, &envs, &["introspect"]));
    assert!(out.contains("all good"), "{out}");
    std::fs::remove_dir_all(root).unwrap();
}

/// A blank variable, as `MIND_HOME= mind ...` or an empty line in an env file
/// sets it, is unset: nothing is written to the working directory.
// spec: STO-98
#[test]
fn blank_home_variables_mean_the_defaults() {
    for blank in ["", "  "] {
        let (root, work, source) = setup("blank-home");
        let envs = [
            ("MIND_HOME", blank),
            ("MIND_DEFAULT_LOBE", blank),
            ("CLAUDE_HOME", blank),
            ("MIND_AGENT_HOMES", blank),
            ("MIND_DETECT_HOME", blank),
        ];
        succeeds(mind(&root, &work, &envs, &["meld", &source, "--yes"]));
        assert!(root.join("home/.mind/manifest.json").is_file());
        assert!(root.join("home/.claude/skills/one/SKILL.md").is_file());

        // `detect` scans the home directory, not the working directory.
        std::fs::create_dir_all(root.join("home/.codex")).unwrap();
        let args = ["config", "lobes", "detect", "--yes"];
        succeeds(mind(&root, &work, &envs, &args));
        let lobes = succeeds(mind(&root, &work, &envs, &["config", "lobes", "list"]));
        assert!(lobes.contains(".agents"), "{lobes}");

        // No override is in effect, so `config show` mentions none.
        let shown = succeeds(mind(&root, &work, &envs, &["config", "show"]));
        assert!(!shown.contains("MIND_AGENT_HOMES"), "{shown}");
        assert!(is_empty(&work), "wrote to the working directory");
        std::fs::remove_dir_all(root).unwrap();
    }
}

/// A blank `MIND_DEFAULT_LOBE` does not hide `CLAUDE_HOME`.
// spec: STO-98 CLI-170
#[test]
fn a_blank_default_lobe_falls_back_to_claude_home() {
    let (root, work, source) = setup("blank-default-lobe");
    let claude = root.join("claude").display().to_string();
    let envs = [("MIND_DEFAULT_LOBE", ""), ("CLAUDE_HOME", &*claude)];
    succeeds(mind(&root, &work, &envs, &["meld", &source, "--yes"]));
    assert!(root.join("claude/skills/one/SKILL.md").is_file());
    std::fs::remove_dir_all(root).unwrap();
}

/// An env file or a quoted value reaches `mind` with the `~` in place.
// spec: STO-98
#[test]
fn a_tilde_in_the_home_variables_is_expanded() {
    let (root, work, source) = setup("tilde-home");
    let envs = [("MIND_HOME", "~/state"), ("MIND_DEFAULT_LOBE", "~/lobe")];
    succeeds(mind(&root, &work, &envs, &["meld", &source, "--yes"]));
    assert!(root.join("home/state/manifest.json").is_file());
    assert!(root.join("home/lobe/skills/one/SKILL.md").is_file());
    assert!(is_empty(&work), "wrote to the working directory");
    std::fs::remove_dir_all(root).unwrap();
}

/// A blank `MIND_ABSORB_TO` leaves the destination to the config key.
// spec: STO-98 ABS-2
#[test]
fn a_blank_absorb_destination_falls_back_to_the_config() {
    let (root, work, source) = setup("blank-absorb-to");
    let home = root.join("home");
    write(
        &home.join(".mind/config.toml"),
        &format!("lobes = [\"~/.claude\"]\nabsorb-to = \"{source}\"\n"),
    );
    write(&home.join(".claude/skills/mine/SKILL.md"), "# mine\n");
    let envs = [("MIND_ABSORB_TO", "")];
    let args = ["absorb", "skill:mine", "--yes"];
    succeeds(mind(&root, &work, &envs, &args));
    assert!(Path::new(&source).join("skills/mine/SKILL.md").is_file());
    std::fs::remove_dir_all(root).unwrap();
}
