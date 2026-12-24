//! Integration tests for a source's own lobe (spec/source-lobes.md): the
//! `[source] lobe` a source's `mind.toml` declares under a mind home, which
//! replaces the default lobe for its items, and the skip of a lobe that cannot
//! be written.
//!
//! Each test drives the real `mind` binary against a hermetic, network-free
//! fixture: a local git repo melded by path into an extra mind home, with
//! `MIND_HOME`/`MIND_HOMES`/`CLAUDE_HOME` pointed at temp dirs.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;

use serde_json::Value;

use crate::common;
use common::{git, write};

use crate::COUNTER;

struct Sandbox {
    base: PathBuf,
    source: PathBuf,
    default_home: PathBuf,
    extra: PathBuf,
    /// The default lobe (`CLAUDE_HOME`).
    claude_home: PathBuf,
    /// Whether `MIND_HOMES` lists `extra` (no extra homes otherwise).
    extra_homes: bool,
}

struct Run {
    stdout: String,
    stderr: String,
    code: Option<i32>,
}

impl Run {
    fn ok(&self) -> bool {
        self.code == Some(0)
    }
}

impl Sandbox {
    fn new(mind_toml: Option<&str>) -> Sandbox {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let base = std::env::temp_dir().join(format!("mind-lobes-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let sb = Sandbox {
            source: base.join("src"),
            default_home: base.join("default"),
            extra: base.join("extra"),
            claude_home: base.join("claude"),
            extra_homes: true,
            base,
        };
        std::fs::create_dir_all(&sb.claude_home).unwrap();
        write(
            &sb.source.join("skills/alpha/SKILL.md"),
            "---\ndescription: alpha\n---\nbody\n",
        );
        if let Some(toml) = mind_toml {
            write(&sb.source.join("mind.toml"), toml);
        }
        git(&sb.source, &["-c", "init.defaultBranch=main", "init", "-q"]);
        git(&sb.source, &["config", "user.email", "t@t"]);
        git(&sb.source, &["config", "user.name", "t"]);
        sb.commit("initial");
        sb
    }

    fn commit(&self, msg: &str) {
        git(&self.source, &["add", "-A"]);
        git(&self.source, &["commit", "-qm", msg]);
    }

    fn mind(&self, args: &[&str]) -> Run {
        self.mind_in(&std::env::current_dir().unwrap(), args)
    }

    fn mind_in(&self, cwd: &Path, args: &[&str]) -> Run {
        self.mind_env(cwd, &[], args)
    }

    fn mind_env(&self, cwd: &Path, env: &[(&str, &Path)], args: &[&str]) -> Run {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_mind"));
        cmd.args(args)
            .current_dir(cwd)
            .env("MIND_HOME", &self.default_home)
            .env("CLAUDE_HOME", &self.claude_home)
            .env_remove("MIND_HOMES")
            .env_remove("MIND_AGENT_HOMES")
            .env_remove("MIND_DEFAULT_LOBE")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(Stdio::null());
        if self.extra_homes {
            cmd.env("MIND_HOMES", &self.extra);
        }
        cmd.envs(env.iter().copied());
        let out = cmd.output().expect("run mind");
        Run {
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
            code: out.status.code(),
        }
    }

    fn meld(&self) -> Run {
        let extra = self.extra.to_string_lossy().into_owned();
        let spec = self.source.to_string_lossy().into_owned();
        self.mind(&["--yes", "meld", &spec, "--home", &extra])
    }

    /// The source's own lobe for `lobe = "claude"`.
    fn own_lobe(&self) -> PathBuf {
        self.extra.join("claude")
    }

    fn links_of(&self, key: &str) -> Vec<String> {
        let text = std::fs::read_to_string(self.extra.join("manifest.json")).unwrap();
        let v: Value = serde_json::from_str(&text).unwrap();
        v["items"][key]["links"]
            .as_array()
            .map(|a| a.iter().map(|l| l.as_str().unwrap().to_string()).collect())
            .unwrap_or_default()
    }

    fn sources_in(&self, home: &Path) -> usize {
        std::fs::read_to_string(home.join("sources.json"))
            .ok()
            .map(|t| {
                let v: Value = serde_json::from_str(&t).unwrap();
                v["sources"].as_array().unwrap().len()
            })
            .unwrap_or(0)
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = Command::new("chmod")
            .args(["-R", "u+w"])
            .arg(&self.base)
            .status();
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

fn chmod(mode: &str, path: &Path) {
    let status = Command::new("chmod")
        .arg(mode)
        .arg(path)
        .status()
        .expect("run chmod");
    assert!(status.success());
}

/// Whether permissions are enforced here (not when running as root).
fn enforced(dir: &Path) -> bool {
    std::fs::write(dir.join(".probe"), "").is_err()
}

fn is_link_into(link: &Path, root: &Path) -> bool {
    std::fs::read_link(link).is_ok_and(|t| t.starts_with(root))
}

/// A source's `lobe` takes the default lobe's place for its items while every
/// other configured lobe still gets a link; `introspect` sees no drift, and
/// `forget` removes the link from the source's lobe.
#[test]
fn source_lobe_replaces_the_default_lobe() {
    // spec: LOBE-1 LOBE-2 LOBE-3
    let sb = Sandbox::new(Some("[source]\nlobe = \"claude\"\n"));
    let project = sb.base.join("project/.devin");
    std::fs::create_dir_all(project.parent().unwrap()).unwrap();
    let r = sb.mind(&["config", "lobes", "add", &project.to_string_lossy()]);
    assert!(r.ok(), "lobes add: {}", r.stderr);

    let r = sb.meld();
    assert!(r.ok(), "meld: {}\n{}", r.stdout, r.stderr);
    let store = sb.extra.join("store");
    assert!(is_link_into(&sb.own_lobe().join("skills/alpha"), &store));
    assert!(is_link_into(&project.join("skills/alpha"), &store));
    assert!(
        std::fs::symlink_metadata(sb.claude_home.join("skills/alpha")).is_err(),
        "the default lobe is not linked"
    );

    let r = sb.mind(&["introspect", "--json"]);
    assert!(r.ok(), "introspect: {}\n{}", r.stdout, r.stderr);
    let v: Value = serde_json::from_str(&r.stdout).unwrap();
    assert_eq!(
        v["issues"].as_array().map(Vec::len),
        Some(0),
        "{}",
        r.stdout
    );

    let r = sb.mind(&["--yes", "forget", "alpha"]);
    assert!(r.ok(), "forget: {}\n{}", r.stdout, r.stderr);
    assert!(std::fs::symlink_metadata(sb.own_lobe().join("skills/alpha")).is_err());
    assert!(std::fs::symlink_metadata(project.join("skills/alpha")).is_err());
}

/// A `lobe` outside every allowed home, or inside a home's store, refuses the
/// meld before the source is registered.
#[test]
fn lobe_outside_the_allowed_homes_is_refused() {
    // spec: LOBE-2
    let outside = std::env::temp_dir().join("mind-lobes-outside");
    for lobe in [
        outside.to_string_lossy().into_owned(),
        "store/x".to_string(),
    ] {
        let sb = Sandbox::new(Some(&format!("[source]\nlobe = {lobe:?}\n")));
        let extra = sb.extra.to_string_lossy().into_owned();
        let spec = sb.source.to_string_lossy().into_owned();
        let r = sb.mind(&["--json", "--yes", "meld", &spec, "--home", &extra]);
        assert!(!r.ok(), "meld with lobe {lobe}: {}", r.stdout);
        let doc: serde_json::Value = serde_json::from_str(&r.stdout).unwrap_or_else(|e| {
            panic!("--json error must be one JSON document ({e}): {}", r.stdout)
        });
        assert_eq!(
            doc["error"]["kind"], "lobe-not-allowed",
            "{}\n{}",
            r.stdout, r.stderr
        );
        assert_eq!(sb.sources_in(&sb.extra), 0);
        assert_eq!(sb.sources_in(&sb.default_home), 0);
    }
}

/// Adding a `lobe` in a new commit moves the installed item's links there on
/// `upgrade` with no content change, and dropping it moves them back.
#[test]
fn upgrade_relinks_when_the_lobe_changes() {
    // spec: LOBE-1 LOBE-5
    let sb = Sandbox::new(None);
    let r = sb.meld();
    assert!(r.ok(), "meld: {}\n{}", r.stdout, r.stderr);
    let default_link = sb.claude_home.join("skills/alpha");
    let own_link = sb.own_lobe().join("skills/alpha");
    assert!(is_link_into(&default_link, &sb.extra.join("store")));

    write(
        &sb.source.join("mind.toml"),
        "[source]\nlobe = \"claude\"\n",
    );
    sb.commit("add lobe");
    let r = sb.mind(&["--yes", "upgrade"]);
    assert!(r.ok(), "upgrade: {}\n{}", r.stdout, r.stderr);
    assert!(r.stdout.contains("1 item to relink"), "{}", r.stdout);
    assert!(r.stdout.contains("lobe"), "{}", r.stdout);
    assert!(is_link_into(&own_link, &sb.extra.join("store")));
    assert!(std::fs::symlink_metadata(&default_link).is_err());
    assert_eq!(
        sb.links_of("skill:alpha"),
        [own_link.to_string_lossy().into_owned()]
    );

    // A second pass has nothing to do.
    let r = sb.mind(&["--yes", "upgrade"]);
    assert!(r.ok(), "upgrade: {}\n{}", r.stdout, r.stderr);
    assert!(!r.stdout.contains("relink"), "{}", r.stdout);

    std::fs::remove_file(sb.source.join("mind.toml")).unwrap();
    sb.commit("drop lobe");
    let r = sb.mind(&["--yes", "upgrade"]);
    assert!(r.ok(), "upgrade: {}\n{}", r.stdout, r.stderr);
    assert!(r.stdout.contains("the configured lobes"), "{}", r.stdout);
    assert!(is_link_into(&default_link, &sb.extra.join("store")));
    assert!(std::fs::symlink_metadata(&own_link).is_err());
}

/// `--local` links into exactly the project lobe, not the source's lobe.
#[test]
fn local_install_ignores_the_source_lobe() {
    // spec: LOBE-4
    let sb = Sandbox::new(Some("[source]\nlobe = \"claude\"\n"));
    let project = sb.base.join("project/.devin");
    std::fs::create_dir_all(project.parent().unwrap()).unwrap();
    let r = sb.mind(&["config", "lobes", "add", &project.to_string_lossy()]);
    assert!(r.ok(), "lobes add: {}", r.stderr);
    let r = sb.meld();
    assert!(r.ok(), "meld: {}\n{}", r.stdout, r.stderr);
    let r = sb.mind(&["--yes", "forget", "alpha"]);
    assert!(r.ok(), "forget: {}\n{}", r.stdout, r.stderr);

    let r = sb.mind_in(
        &sb.base.join("project"),
        &["--yes", "learn", "alpha", "--local"],
    );
    assert!(r.ok(), "learn --local: {}\n{}", r.stdout, r.stderr);
    assert!(project.join("skills/alpha").exists());
    assert!(std::fs::symlink_metadata(sb.own_lobe().join("skills/alpha")).is_err());
}

/// With the default lobe read-only (a sandbox), an upgrade still succeeds: a
/// link already pointing at the store copy is left alone, a new item's link
/// there is skipped with a note and made by a later `introspect --fix` once it
/// can be written.
#[test]
fn unwritable_lobe_is_skipped_with_a_note() {
    // spec: LOBE-6
    let sb = Sandbox::new(None);
    let r = sb.meld();
    assert!(r.ok(), "meld: {}\n{}", r.stdout, r.stderr);
    let skills = sb.claude_home.join("skills");

    write(
        &sb.source.join("skills/alpha/SKILL.md"),
        "---\ndescription: alpha\n---\nchanged\n",
    );
    write(
        &sb.source.join("skills/beta/SKILL.md"),
        "---\ndescription: beta\n---\nbody\n",
    );
    sb.commit("change alpha, add beta");
    chmod("a-w", &skills);
    if !enforced(&skills) {
        return;
    }
    let r = sb.mind(&["--yes", "upgrade"]);
    chmod("u+w", &skills);
    assert!(r.ok(), "upgrade: {}\n{}", r.stdout, r.stderr);
    assert!(r.stdout.contains("cannot be written"), "{}", r.stdout);
    assert_eq!(
        r.stdout.matches("cannot be written").count(),
        1,
        "{}",
        r.stdout
    );
    assert!(r.stdout.contains("mind introspect --fix"), "{}", r.stdout);
    assert!(is_link_into(&skills.join("alpha"), &sb.extra.join("store")));
    assert_eq!(sb.links_of("skill:alpha").len(), 1);
    assert!(sb.links_of("skill:beta").is_empty());
    assert!(std::fs::symlink_metadata(skills.join("beta")).is_err());

    let r = sb.mind(&["introspect", "--fix"]);
    assert!(r.ok(), "introspect --fix: {}\n{}", r.stdout, r.stderr);
    assert!(is_link_into(&skills.join("beta"), &sb.extra.join("store")));
}

/// `forget` with the lobe read-only leaves the link behind, and names the
/// command that removes it later. That one leaves an installed item's links,
/// and a link of the user's that leads nowhere, alone.
#[test]
fn a_link_forget_could_not_remove_is_reported_and_removed_later() {
    // spec: LIFE-71 LOBE-6
    let sb = Sandbox::new(None);
    write(
        &sb.source.join("skills/beta/SKILL.md"),
        "---\ndescription: beta\n---\nbody\n",
    );
    sb.commit("add beta");
    let r = sb.meld();
    assert!(r.ok(), "meld: {}\n{}", r.stdout, r.stderr);
    let skills = sb.claude_home.join("skills");
    std::os::unix::fs::symlink("/nonexistent/mine", skills.join("mine")).unwrap();
    chmod("a-w", &skills);
    if !enforced(&skills) {
        return;
    }
    let r = sb.mind(&["--yes", "forget", "alpha"]);
    assert!(r.ok(), "forget: {}\n{}", r.stdout, r.stderr);
    assert!(r.stdout.contains("cannot be written"), "{}", r.stdout);
    assert!(r.stdout.contains("mind introspect --fix"), "{}", r.stdout);
    let r = sb.mind(&["introspect", "--fix"]);
    assert!(r.stdout.contains("cannot be written"), "{}", r.stdout);
    chmod("u+w", &skills);

    let r = sb.mind(&["introspect", "--json"]);
    let v: Value = serde_json::from_str(&r.stdout).unwrap();
    let issues = v["issues"].as_array().unwrap();
    assert_eq!(issues.len(), 1, "{}", r.stdout);
    assert_eq!(issues[0]["kind"], "leftover-link");
    let link = skills.join("alpha");
    assert_eq!(issues[0]["target"], link.to_string_lossy().as_ref());
    // A lobe reached through a symlink is named as it is configured.
    let alias = sb.base.join("alias");
    std::os::unix::fs::symlink(&sb.claude_home, &alias).unwrap();
    let env = [("MIND_DEFAULT_LOBE", alias.as_path())];
    let r = sb.mind_env(&sb.base, &env, &["introspect", "--json"]);
    let shown = alias.join("skills/alpha").display().to_string();
    assert!(r.stdout.contains(&shown), "{}", r.stdout);

    let r = sb.mind(&["introspect", "--fix"]);
    assert!(r.ok(), "introspect --fix: {}\n{}", r.stdout, r.stderr);
    assert!(std::fs::symlink_metadata(&link).is_err());
    assert!(is_link_into(&skills.join("beta"), &sb.extra.join("store")));
    assert!(std::fs::symlink_metadata(skills.join("mine")).is_ok());
    let r = sb.mind(&["introspect", "--json"]);
    assert!(r.stdout.contains("\"issues\": []"), "{}", r.stdout);
}

/// The links of a mind home that is not there now (a volume not mounted) are
/// not leftovers.
#[test]
fn links_into_an_absent_mind_home_are_not_leftovers() {
    // spec: LIFE-71
    let sb = Sandbox::new(None);
    let r = sb.meld();
    assert!(r.ok(), "meld: {}\n{}", r.stdout, r.stderr);
    let away = sb.base.join("unmounted");
    std::fs::rename(&sb.extra, &away).unwrap();
    std::fs::create_dir_all(&sb.extra).unwrap();
    let r = sb.mind(&["introspect", "--fix"]);
    assert!(!r.stdout.contains("leftover"), "{}", r.stdout);
    std::fs::remove_dir_all(&sb.extra).unwrap();
    std::fs::rename(&away, &sb.extra).unwrap();
    assert!(is_link_into(
        &sb.claude_home.join("skills/alpha"),
        &sb.extra.join("store")
    ));
}

/// Moving to a `lobe` while the default lobe is read-only links the new lobe
/// and leaves the old link recorded; the next run that can write there
/// removes it.
#[test]
fn stale_link_in_an_unwritable_lobe_stays_recorded() {
    // spec: LOBE-5 LOBE-6
    let sb = Sandbox::new(None);
    let r = sb.meld();
    assert!(r.ok(), "meld: {}\n{}", r.stdout, r.stderr);
    let skills = sb.claude_home.join("skills");
    let default_link = skills.join("alpha");
    let own_link = sb.own_lobe().join("skills/alpha");

    write(
        &sb.source.join("mind.toml"),
        "[source]\nlobe = \"claude\"\n",
    );
    sb.commit("add lobe");
    chmod("a-w", &skills);
    if !enforced(&skills) {
        return;
    }
    let r = sb.mind(&["--yes", "upgrade"]);
    chmod("u+w", &skills);
    assert!(r.ok(), "upgrade: {}\n{}", r.stdout, r.stderr);
    assert!(r.stdout.contains("cannot be written"), "{}", r.stdout);
    assert!(r.stdout.contains("Run the command again"), "{}", r.stdout);
    assert!(is_link_into(&own_link, &sb.extra.join("store")));
    assert!(std::fs::symlink_metadata(&default_link).is_ok());
    assert_eq!(sb.links_of("skill:alpha").len(), 2);

    let r = sb.mind(&["--yes", "upgrade"]);
    assert!(r.ok(), "upgrade: {}\n{}", r.stdout, r.stderr);
    assert!(std::fs::symlink_metadata(&default_link).is_err());
    assert_eq!(
        sb.links_of("skill:alpha"),
        [own_link.to_string_lossy().into_owned()]
    );
}

/// The consumer's `meld --lobe` outranks the source's own `lobe`, is recorded
/// on the source, moves the links of a melded source when given again, and
/// `--lobe ''` clears it back to the source's own lobe. Each run is
/// idempotent.
#[test]
fn consumer_lobe_outranks_and_moves_the_links() {
    // spec: LOBE-7 LOBE-5
    let sb = Sandbox::new(Some("[source]\nlobe = \"claude\"\n"));
    let extra = sb.extra.to_string_lossy().into_owned();
    let spec = sb.source.to_string_lossy().into_owned();
    let mine = sb.extra.join("mine/skills/alpha");
    let r = sb.mind(&["--yes", "meld", &spec, "--home", &extra, "--lobe", "mine"]);
    assert!(r.ok(), "meld: {}\n{}", r.stdout, r.stderr);
    assert!(is_link_into(&mine, &sb.extra.join("store")));
    assert!(std::fs::symlink_metadata(sb.own_lobe().join("skills/alpha")).is_err());
    let text = std::fs::read_to_string(sb.extra.join("sources.json")).unwrap();
    let v: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["sources"][0]["lobe"], "mine");

    // Again, with another lobe: the links move.
    let other = sb.extra.join("other/skills/alpha");
    let r = sb.mind(&["--yes", "meld", &spec, "--lobe", "other"]);
    assert!(r.ok(), "re-meld: {}\n{}", r.stdout, r.stderr);
    assert!(r.stdout.contains("1 item to relink"), "{}", r.stdout);
    assert!(is_link_into(&other, &sb.extra.join("store")));
    assert!(std::fs::symlink_metadata(&mine).is_err());

    // The same lobe again changes nothing.
    let r = sb.mind(&["--yes", "meld", &spec, "--lobe", "other"]);
    assert!(r.ok(), "re-meld: {}\n{}", r.stdout, r.stderr);
    assert!(!r.stdout.contains("relink"), "{}", r.stdout);

    // Cleared: back to the source's own lobe.
    let r = sb.mind(&["--yes", "meld", &spec, "--lobe", ""]);
    assert!(r.ok(), "re-meld: {}\n{}", r.stdout, r.stderr);
    assert!(is_link_into(
        &sb.own_lobe().join("skills/alpha"),
        &sb.extra.join("store")
    ));
    assert!(std::fs::symlink_metadata(&other).is_err());
    let text = std::fs::read_to_string(sb.extra.join("sources.json")).unwrap();
    let v: Value = serde_json::from_str(&text).unwrap();
    assert!(v["sources"][0].get("lobe").is_none(), "{text}");
}

/// `learn <url> --lobe` places an item link's item like `meld --lobe`, and
/// moves it when given again; for a plain item ref it is ignored with a note.
#[test]
fn learn_link_takes_lobe() {
    // spec: LOBE-7
    let sb = Sandbox::new(None);
    let extra = sb.extra.to_string_lossy().into_owned();
    let url = format!(
        "file://{}/tree/main/skills/alpha",
        sb.source.to_string_lossy()
    );
    let r = sb.mind(&["--yes", "learn", &url, "--home", &extra, "--lobe", "mine"]);
    assert!(r.ok(), "learn: {}\n{}", r.stdout, r.stderr);
    let mine = sb.extra.join("mine/skills/alpha");
    assert!(is_link_into(&mine, &sb.extra.join("store")));
    assert!(std::fs::symlink_metadata(sb.claude_home.join("skills/alpha")).is_err());

    let r = sb.mind(&["--yes", "learn", &url, "--lobe", "other"]);
    assert!(r.ok(), "learn again: {}\n{}", r.stdout, r.stderr);
    assert!(is_link_into(
        &sb.extra.join("other/skills/alpha"),
        &sb.extra.join("store")
    ));
    assert!(std::fs::symlink_metadata(&mine).is_err());

    let r = sb.mind(&["--yes", "learn", "alpha", "--lobe", "x"]);
    assert!(r.stderr.contains("--lobe is ignored"), "{}", r.stderr);
}

/// With extra mind homes set, `--lobe` outside every home is refused before
/// the clone. With none set, any directory is allowed, and the install calls
/// it out as outside every mind home.
#[test]
fn lobe_outside_the_homes_is_allowed_only_without_extra_homes() {
    // spec: LOBE-2 LOBE-8
    let mut sb = Sandbox::new(None);
    let spec = sb.source.to_string_lossy().into_owned();
    let outside = sb.base.join("anywhere");
    let outside_str = outside.to_string_lossy().into_owned();
    let r = sb.mind(&["--yes", "meld", &spec, "--lobe", &outside_str]);
    assert!(!r.ok(), "meld: {}", r.stdout);
    assert!(
        r.stderr.contains("must lie under an allowed mind home"),
        "{}",
        r.stderr
    );
    assert_eq!(sb.sources_in(&sb.default_home), 0);

    sb.extra_homes = false;
    let r = sb.mind(&["--yes", "meld", &spec, "--lobe", &outside_str]);
    assert!(r.ok(), "meld: {}\n{}", r.stdout, r.stderr);
    assert!(
        r.stdout.contains("outside every mind home"),
        "the install calls the lobe out: {}",
        r.stdout
    );
    assert!(is_link_into(
        &outside.join("skills/alpha"),
        &sb.default_home.join("store")
    ));
    assert!(std::fs::symlink_metadata(sb.claude_home.join("skills/alpha")).is_err());
}

/// A relative lobe is taken against the source's home, so moving the source
/// to another home with `meld --home` moves its links into that home's lobe.
#[test]
fn home_move_carries_a_relative_lobe() {
    // spec: LOBE-2 HOME-8
    let sb = Sandbox::new(Some("[source]\nlobe = \"claude\"\n"));
    let r = sb.meld();
    assert!(r.ok(), "meld: {}\n{}", r.stdout, r.stderr);
    let spec = sb.source.to_string_lossy().into_owned();
    let default = sb.default_home.to_string_lossy().into_owned();
    let r = sb.mind(&["--yes", "meld", &spec, "--home", &default]);
    assert!(r.ok(), "move: {}\n{}", r.stdout, r.stderr);
    assert!(is_link_into(
        &sb.default_home.join("claude/skills/alpha"),
        &sb.default_home.join("store")
    ));
    assert!(std::fs::symlink_metadata(sb.own_lobe().join("skills/alpha")).is_err());
}

/// A source lobe under a mind home is called out too, once per source, with
/// the install preview ahead of the confirmation.
#[test]
fn source_lobe_is_called_out_once() {
    // spec: LOBE-8
    let sb = Sandbox::new(Some("[source]\nlobe = \"claude\"\n"));
    write(
        &sb.source.join("skills/beta/SKILL.md"),
        "---\ndescription: beta\n---\nbody\n",
    );
    sb.commit("add beta");
    let r = sb.meld();
    assert!(r.ok(), "meld: {}\n{}", r.stdout, r.stderr);
    assert_eq!(
        r.stdout.matches("links its items into").count(),
        1,
        "{}",
        r.stdout
    );
    assert!(
        !r.stdout.contains("outside every mind home"),
        "{}",
        r.stdout
    );
}

/// The sandbox case end to end: with the default home and the default lobe
/// both read-only, `upgrade <source>` updates a source in an extra home that
/// links into its own lobe there, writing nothing in either.
#[test]
fn sandboxed_upgrade_of_a_source_with_its_own_lobe() {
    // spec: LOBE-3 LOBE-6 HOME-1 HOME-3
    let sb = Sandbox::new(Some("[source]\nlobe = \"claude\"\n"));
    let r = sb.meld();
    assert!(r.ok(), "meld: {}\n{}", r.stdout, r.stderr);
    // A second source in the default home, linked into the default lobe.
    let other_src = sb.base.join("other-src");
    write(
        &other_src.join("skills/gamma/SKILL.md"),
        "---\ndescription: gamma\n---\nbody\n",
    );
    git(&other_src, &["-c", "init.defaultBranch=main", "init", "-q"]);
    git(&other_src, &["config", "user.email", "t@t"]);
    git(&other_src, &["config", "user.name", "t"]);
    git(&other_src, &["add", "-A"]);
    git(&other_src, &["commit", "-qm", "initial"]);
    let r = sb.mind(&["--yes", "meld", &other_src.to_string_lossy()]);
    assert!(r.ok(), "meld other: {}\n{}", r.stdout, r.stderr);

    write(
        &sb.source.join("skills/alpha/SKILL.md"),
        "---\ndescription: alpha\n---\nsandboxed\n",
    );
    sb.commit("change alpha");
    std::fs::write(sb.default_home.join(".lock"), "").ok();
    let lock_ro = Command::new("chmod")
        .args(["-R", "a-w"])
        .arg(&sb.default_home)
        .arg(&sb.claude_home)
        .status()
        .expect("chmod");
    assert!(lock_ro.success());
    if !enforced(&sb.claude_home) {
        return;
    }
    let owner = sb.base.file_name().unwrap().to_string_lossy().into_owned();
    let ident = format!("local/{owner}/src");
    let r = sb.mind(&["--yes", "upgrade", &ident]);
    let _ = Command::new("chmod")
        .args(["-R", "u+w"])
        .arg(&sb.default_home)
        .arg(&sb.claude_home)
        .status();
    assert!(r.ok(), "upgrade: {}\n{}", r.stdout, r.stderr);
    let alpha = sb.own_lobe().join("skills/alpha/SKILL.md");
    assert!(
        std::fs::read_to_string(&alpha)
            .unwrap()
            .contains("sandboxed"),
        "the upgraded copy is linked from the source's own lobe"
    );
    assert!(sb.claude_home.join("skills/gamma").exists());
}

/// `recall --sources` names the lobe in effect, the source's own or the
/// consumer's, and `--json` gives it as `lobe_path`.
#[test]
fn recall_sources_shows_the_lobe() {
    // spec: LOBE-9
    let sb = Sandbox::new(Some("[source]\nlobe = \"claude\"\n"));
    let r = sb.meld();
    assert!(r.ok(), "meld: {}\n{}", r.stdout, r.stderr);
    let own = sb.own_lobe().to_string_lossy().into_owned();
    let r = sb.mind(&["recall", "--sources"]);
    assert!(r.ok(), "{}", r.stderr);
    assert!(r.stdout.contains(&format!("lobe:{own}")), "{}", r.stdout);
    let r = sb.mind(&["--json", "recall", "--sources"]);
    let v: Value = serde_json::from_str(&r.stdout).unwrap();
    assert_eq!(v["items"][0]["lobe_path"], serde_json::json!(own), "{v}");
    assert!(v["items"][0].get("lobe").is_none(), "{v}");

    let spec = sb.source.to_string_lossy().into_owned();
    let r = sb.mind(&["--yes", "meld", &spec, "--lobe", "mine"]);
    assert!(r.ok(), "re-meld: {}\n{}", r.stdout, r.stderr);
    let mine = sb.extra.join("mine").to_string_lossy().into_owned();
    let r = sb.mind(&["--json", "recall", "--sources"]);
    let v: Value = serde_json::from_str(&r.stdout).unwrap();
    assert_eq!(v["items"][0]["lobe_path"], serde_json::json!(mine), "{v}");
    assert_eq!(v["items"][0]["lobe"], "mine", "{v}");

    // No lobe: no token, a null path.
    let plain = Sandbox::new(None);
    let r = plain.meld();
    assert!(r.ok(), "meld: {}\n{}", r.stdout, r.stderr);
    let r = plain.mind(&["recall", "--sources"]);
    assert!(!r.stdout.contains("lobe:"), "{}", r.stdout);
    let r = plain.mind(&["--json", "recall", "--sources"]);
    let v: Value = serde_json::from_str(&r.stdout).unwrap();
    assert!(v["items"][0]["lobe_path"].is_null(), "{v}");
}

/// `meld --json --lobe` on a melded source relinks and still prints exactly
/// one JSON document, with the callout and notes on stderr.
#[test]
fn meld_lobe_under_json_is_one_document() {
    // spec: LOBE-7 LOBE-8
    let sb = Sandbox::new(None);
    let r = sb.meld();
    assert!(r.ok(), "meld: {}\n{}", r.stdout, r.stderr);
    let spec = sb.source.to_string_lossy().into_owned();
    let r = sb.mind(&["--json", "--yes", "meld", &spec, "--lobe", "mine"]);
    assert!(r.ok(), "meld --lobe: {}\n{}", r.stdout, r.stderr);
    let v: Result<Value, _> = serde_json::from_str(&r.stdout);
    assert!(v.is_ok(), "stdout is one JSON document: {}", r.stdout);
    assert!(
        is_link_into(&sb.extra.join("mine/skills/alpha"), &sb.extra.join("store")),
        "relinked under --json:\n{}\n{}",
        r.stdout,
        r.stderr
    );

    // A fresh meld under --json: the callout goes to stderr.
    let fresh = Sandbox::new(Some("[source]\nlobe = \"claude\"\n"));
    let extra = fresh.extra.to_string_lossy().into_owned();
    let spec = fresh.source.to_string_lossy().into_owned();
    let r = fresh.mind(&["--json", "--yes", "meld", &spec, "--home", &extra]);
    assert!(r.ok(), "meld: {}\n{}", r.stdout, r.stderr);
    let v: Result<Value, _> = serde_json::from_str(&r.stdout);
    assert!(v.is_ok(), "stdout is one JSON document: {}", r.stdout);
    assert!(r.stderr.contains("links its items into"), "{}", r.stderr);
}

/// A lobe inside the default lobe (allowed with no extra homes) is not
/// mistaken for a link left in the default lobe: once linked, `upgrade` has
/// nothing to relink.
#[test]
fn a_lobe_inside_the_default_lobe_settles() {
    // spec: LOBE-5
    let mut sb = Sandbox::new(None);
    sb.extra_homes = false;
    let spec = sb.source.to_string_lossy().into_owned();
    let inner = sb.claude_home.join("sandbox");
    let inner_str = inner.to_string_lossy().into_owned();
    let r = sb.mind(&["--yes", "meld", &spec, "--lobe", &inner_str]);
    assert!(r.ok(), "meld: {}\n{}", r.stdout, r.stderr);
    assert!(is_link_into(
        &inner.join("skills/alpha"),
        &sb.default_home.join("store")
    ));
    let r = sb.mind(&["--yes", "upgrade"]);
    assert!(r.ok(), "upgrade: {}\n{}", r.stdout, r.stderr);
    assert!(!r.stdout.contains("relink"), "{}", r.stdout);
}

/// Without a source lobe, where the configured lobes point does not move
/// links: an `upgrade` run with `$MIND_AGENT_HOMES` naming another lobe
/// leaves the installed links alone.
#[test]
fn upgrade_does_not_move_links_of_a_source_without_a_lobe() {
    // spec: LOBE-5
    let sb = Sandbox::new(None);
    let project = sb.base.join("project/.devin");
    std::fs::create_dir_all(project.parent().unwrap()).unwrap();
    let r = sb.mind(&["config", "lobes", "add", &project.to_string_lossy()]);
    assert!(r.ok(), "lobes add: {}", r.stderr);
    let r = sb.meld();
    assert!(r.ok(), "meld: {}\n{}", r.stdout, r.stderr);
    let project_link = project.join("skills/alpha");
    assert!(is_link_into(&project_link, &sb.extra.join("store")));
    let other = sb.base.join("other");
    let cwd = std::env::current_dir().unwrap();
    let r = sb.mind_env(&cwd, &[("MIND_AGENT_HOMES", &other)], &["--yes", "upgrade"]);
    assert!(r.ok(), "upgrade: {}\n{}", r.stdout, r.stderr);
    assert!(!r.stdout.contains("relink"), "{}", r.stdout);
    assert!(is_link_into(&project_link, &sb.extra.join("store")));
}

/// An upgrade that fails linking into a later lobe rolls back without
/// removing a link in an earlier lobe that already pointed at the store copy:
/// the item is left as it was, still linked.
#[test]
fn a_failed_reinstall_keeps_the_links_it_did_not_make() {
    // spec: LOBE-6
    let sb = Sandbox::new(None);
    let project = sb.base.join("project/.devin");
    std::fs::create_dir_all(project.parent().unwrap()).unwrap();
    let r = sb.mind(&["config", "lobes", "add", &project.to_string_lossy()]);
    assert!(r.ok(), "lobes add: {}", r.stderr);
    let r = sb.meld();
    assert!(r.ok(), "meld: {}\n{}", r.stdout, r.stderr);
    let claude_link = sb.claude_home.join("skills/alpha");
    assert!(is_link_into(&claude_link, &sb.extra.join("store")));

    // The project lobe's `skills` becomes a dangling symlink, so linking
    // there fails (not as an unwritable lobe) and the upgrade rolls back.
    std::fs::remove_dir_all(project.join("skills")).unwrap();
    std::os::unix::fs::symlink(sb.base.join("gone"), project.join("skills")).unwrap();
    write(
        &sb.source.join("skills/alpha/SKILL.md"),
        "---\ndescription: alpha\n---\nchanged\n",
    );
    sb.commit("change alpha");
    let r = sb.mind(&["--yes", "upgrade"]);
    assert!(!r.ok(), "upgrade should fail: {}", r.stdout);
    assert!(
        is_link_into(&claude_link, &sb.extra.join("store")),
        "the earlier lobe's link survives the rollback"
    );
    assert!(claude_link.join("SKILL.md").exists());
}

/// A new commit naming a lobe that is refused holds back only its own
/// source: `upgrade` names it as unchecked and upgrades the other source, and
/// `introspect` reports it as an issue instead of failing.
#[test]
fn a_refused_lobe_holds_back_only_its_source() {
    // spec: LOBE-2
    let sb = Sandbox::new(None);
    let r = sb.meld();
    assert!(r.ok(), "meld: {}\n{}", r.stdout, r.stderr);
    let other = sb.base.join("other");
    write(
        &other.join("skills/beta/SKILL.md"),
        "---\ndescription: beta\n---\nbody\n",
    );
    git(&other, &["-c", "init.defaultBranch=main", "init", "-q"]);
    git(&other, &["config", "user.email", "t@t"]);
    git(&other, &["config", "user.name", "t"]);
    git(&other, &["add", "-A"]);
    git(&other, &["commit", "-qm", "initial"]);
    let extra = sb.extra.to_string_lossy().into_owned();
    let r = sb.mind(&["--yes", "meld", &other.to_string_lossy(), "--home", &extra]);
    assert!(r.ok(), "meld other: {}\n{}", r.stdout, r.stderr);

    let outside = sb.base.join("outside");
    write(
        &sb.source.join("mind.toml"),
        &format!("[source]\nlobe = {:?}\n", outside.to_string_lossy()),
    );
    write(
        &sb.source.join("skills/alpha/SKILL.md"),
        "---\ndescription: alpha\n---\nchanged\n",
    );
    sb.commit("refused lobe");
    write(
        &other.join("skills/beta/SKILL.md"),
        "---\ndescription: beta\n---\nchanged\n",
    );
    git(&other, &["add", "-A"]);
    git(&other, &["commit", "-qm", "change beta"]);

    let r = sb.mind(&["--yes", "upgrade"]);
    assert!(r.ok(), "upgrade: {}\n{}", r.stdout, r.stderr);
    assert!(r.stderr.contains("could not check"), "{}", r.stderr);
    assert!(r.stderr.contains("lobe"), "{}", r.stderr);
    let store = sb.extra.join("store/skill");
    let beta = std::fs::read_to_string(store.join("beta/SKILL.md")).unwrap();
    assert!(beta.contains("changed"), "the other source upgrades");
    let alpha = std::fs::read_to_string(store.join("alpha/SKILL.md")).unwrap();
    assert!(!alpha.contains("changed"), "the held source does not");
    assert!(is_link_into(
        &sb.claude_home.join("skills/alpha"),
        &sb.extra.join("store")
    ));
    assert!(!outside.exists());

    let r = sb.mind(&["introspect", "--json"]);
    let v: Value = serde_json::from_str(&r.stdout)
        .unwrap_or_else(|e| panic!("introspect json: {e}\n{}\n{}", r.stdout, r.stderr));
    let refused: Vec<&Value> = v["issues"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["kind"] == "lobe-not-allowed")
        .collect();
    assert_eq!(refused.len(), 1, "{}", r.stdout);
}

/// `introspect --fix` leaves a missing link in a lobe it cannot write
/// missing, with a note, and still reports it.
#[test]
fn introspect_fix_skips_an_unwritable_lobe() {
    // spec: LOBE-6
    let sb = Sandbox::new(None);
    let r = sb.meld();
    assert!(r.ok(), "meld: {}\n{}", r.stdout, r.stderr);
    let skills = sb.claude_home.join("skills");
    std::fs::remove_file(skills.join("alpha")).unwrap();
    chmod("a-w", &skills);
    if !enforced(&skills) {
        return;
    }
    let r = sb.mind(&["introspect", "--fix", "--json"]);
    chmod("u+w", &skills);
    assert!(r.stderr.contains("cannot be written"), "{}", r.stderr);
    let v: Value = serde_json::from_str(&r.stdout)
        .unwrap_or_else(|e| panic!("introspect json: {e}\n{}\n{}", r.stdout, r.stderr));
    assert!(
        v["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["kind"] == "missing-link"),
        "{}",
        r.stdout
    );

    let r = sb.mind(&["introspect", "--fix"]);
    assert!(r.ok(), "introspect --fix: {}\n{}", r.stdout, r.stderr);
    assert!(is_link_into(&skills.join("alpha"), &sb.extra.join("store")));
}

/// An item kept after its source is unmelded stays checked against the lobe
/// it recorded: `introspect` finds no missing link in the default lobe, and
/// `--fix` does not make one.
#[test]
fn kept_item_is_checked_against_its_recorded_lobe() {
    // spec: LOBE-3
    let sb = Sandbox::new(Some("[source]\nlobe = \"claude\"\n"));
    let r = sb.meld();
    assert!(r.ok(), "meld: {}\n{}", r.stdout, r.stderr);
    let owner = sb.base.file_name().unwrap().to_string_lossy().into_owned();
    let identity = format!("local/{owner}/src");
    let r = sb.mind(&["--yes", "unmeld", &identity, "--keep-items"]);
    assert!(r.ok(), "unmeld: {}\n{}", r.stdout, r.stderr);
    assert!(is_link_into(
        &sb.own_lobe().join("skills/alpha"),
        &sb.extra.join("store")
    ));

    let r = sb.mind(&["introspect", "--fix", "--json"]);
    let v: Value = serde_json::from_str(&r.stdout)
        .unwrap_or_else(|e| panic!("introspect json: {e}\n{}\n{}", r.stdout, r.stderr));
    assert!(
        !v["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["kind"] == "missing-lobe-link"),
        "{}",
        r.stdout
    );
    assert!(
        std::fs::symlink_metadata(sb.claude_home.join("skills/alpha")).is_err(),
        "the default lobe stays unlinked"
    );
}

/// A relative `--lobe` is taken against the `--home` given with it, whether
/// the source is new or already melded elsewhere; an empty `lobe` in a
/// source's `mind.toml` declares none.
#[test]
fn lobe_is_checked_against_the_home_given_with_it() {
    // spec: LOBE-2 LOBE-7
    let sb = Sandbox::new(None);
    // Deeper than the default home, so `../../default/lobe` lies under the
    // default home from here and outside every home from the default home.
    let deep = sb.base.join("deep/extra");
    let deep_str = deep.to_string_lossy().into_owned();
    let spec = sb.source.to_string_lossy().into_owned();
    let cwd = std::env::current_dir().unwrap();
    let env = [("MIND_HOMES", deep.as_path())];
    let lobe = sb.default_home.join("lobe");
    for already_melded in [false, true] {
        if already_melded {
            let r = sb.mind_env(&cwd, &env, &["--yes", "meld", &spec]);
            assert!(r.ok(), "meld: {}\n{}", r.stdout, r.stderr);
        }
        let r = sb.mind_env(
            &cwd,
            &env,
            &[
                "--yes",
                "meld",
                &spec,
                "--home",
                &deep_str,
                "--lobe",
                "../../default/lobe",
            ],
        );
        assert!(r.ok(), "meld: {}\n{}", r.stdout, r.stderr);
        assert!(
            is_link_into(&lobe.join("skills/alpha"), &deep.join("store")),
            "already melded: {already_melded}"
        );
        let r = sb.mind_env(
            &cwd,
            &env,
            &[
                "--yes",
                "unmeld",
                &format!(
                    "local/{}/src",
                    sb.base.file_name().unwrap().to_string_lossy()
                ),
            ],
        );
        assert!(r.ok(), "unmeld: {}\n{}", r.stdout, r.stderr);
    }

    let sb = Sandbox::new(Some("[source]\nlobe = \"\"\n"));
    let r = sb.meld();
    assert!(r.ok(), "meld: {}\n{}", r.stdout, r.stderr);
    assert!(is_link_into(
        &sb.claude_home.join("skills/alpha"),
        &sb.extra.join("store")
    ));
}

/// A `--lobe` that passed the check against the default home is checked again
/// once the source's own `mind-home` has placed it, and refused before
/// anything is registered when it is not allowed from there.
#[test]
fn lobe_is_rechecked_after_the_source_picks_its_home() {
    // spec: LOBE-2 LOBE-7
    let sb = Sandbox::new(None);
    let deep = sb.base.join("deep/extra");
    write(
        &sb.source.join("mind.toml"),
        &format!("[source]\nmind-home = {:?}\n", deep.to_string_lossy()),
    );
    sb.commit("own home");
    let spec = sb.source.to_string_lossy().into_owned();
    let cwd = std::env::current_dir().unwrap();
    let env = [("MIND_HOMES", deep.as_path())];
    let r = sb.mind_env(
        &cwd,
        &env,
        &["--yes", "meld", &spec, "--lobe", "../default/lobe"],
    );
    assert!(!r.ok(), "meld: {}", r.stdout);
    assert!(r.stderr.contains("is not allowed"), "{}", r.stderr);
    assert_eq!(sb.sources_in(&deep), 0);
    assert_eq!(sb.sources_in(&sb.default_home), 0);
}

/// The full sandbox path: a source melded into the default home gains a
/// `mind-home` and a `lobe` in a new commit, and one `upgrade` moves it to
/// that home and its item's store copy and links with it.
#[test]
fn upgrade_follows_a_new_mind_home_and_lobe() {
    // spec: HOME-15 LOBE-5
    let sb = Sandbox::new(None);
    let spec = sb.source.to_string_lossy().into_owned();
    let r = sb.mind(&["--yes", "meld", &spec]);
    assert!(r.ok(), "meld: {}\n{}", r.stdout, r.stderr);
    assert_eq!(sb.sources_in(&sb.default_home), 1);
    write(
        &sb.source.join("mind.toml"),
        &format!(
            "[source]\nmind-home = {:?}\nlobe = \"claude\"\n",
            sb.extra.to_string_lossy()
        ),
    );
    sb.commit("own home and lobe");

    let r = sb.mind(&["--yes", "upgrade"]);
    assert!(r.ok(), "upgrade: {}\n{}", r.stdout, r.stderr);
    assert!(r.stdout.contains("moved"), "{}", r.stdout);
    assert_eq!(sb.sources_in(&sb.default_home), 0);
    assert_eq!(sb.sources_in(&sb.extra), 1);
    assert!(is_link_into(
        &sb.own_lobe().join("skills/alpha"),
        &sb.extra.join("store")
    ));
    assert!(std::fs::symlink_metadata(sb.claude_home.join("skills/alpha")).is_err());
    assert!(!sb.default_home.join("store/skill/alpha").exists());

    let r = sb.mind(&["--yes", "upgrade"]);
    assert!(r.ok(), "upgrade: {}\n{}", r.stdout, r.stderr);
    assert!(!r.stdout.contains("moved"), "{}", r.stdout);
}

/// A home the consumer chose with `--home` is kept when the source later
/// names another; a declared home that is not allowed leaves the source in
/// place with a warning.
#[test]
fn upgrade_keeps_a_chosen_or_refused_home() {
    // spec: HOME-15
    let sb = Sandbox::new(None);
    let r = sb.meld();
    assert!(r.ok(), "meld: {}\n{}", r.stdout, r.stderr);
    let entry = std::fs::read_to_string(sb.extra.join("sources.json")).unwrap();
    assert!(entry.contains("\"chosen_home\": true"), "{entry}");
    write(
        &sb.source.join("mind.toml"),
        &format!(
            "[source]\nmind-home = {:?}\n",
            sb.default_home.to_string_lossy()
        ),
    );
    sb.commit("own home");
    let r = sb.mind(&["--yes", "upgrade"]);
    assert!(r.ok(), "upgrade: {}\n{}", r.stdout, r.stderr);
    assert_eq!(sb.sources_in(&sb.extra), 1);

    let sb = Sandbox::new(None);
    let spec = sb.source.to_string_lossy().into_owned();
    let r = sb.mind(&["--yes", "meld", &spec]);
    assert!(r.ok(), "meld: {}\n{}", r.stdout, r.stderr);
    write(
        &sb.source.join("mind.toml"),
        &format!(
            "[source]\nmind-home = {:?}\n",
            sb.base.join("nowhere").to_string_lossy()
        ),
    );
    sb.commit("bad home");
    let r = sb.mind(&["--yes", "upgrade"]);
    assert!(r.ok(), "upgrade: {}\n{}", r.stdout, r.stderr);
    assert!(r.stderr.contains("stays in"), "{}", r.stderr);
    assert_eq!(sb.sources_in(&sb.default_home), 1);
}
