#![cfg(test)]

use super::*;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

static COUNTER: AtomicU32 = AtomicU32::new(0);

fn temp_base() -> (PathBuf, PathBuf) {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let base = std::env::temp_dir().join(format!("mind-tui-preview-{}-{n}", std::process::id()));
    let mind = base.join("mind");
    crate::paths::mkdir_p(&mind).unwrap();
    (base, mind)
}

fn cleanup(base: &std::path::Path) {
    let _ = std::fs::remove_dir_all(base);
}

fn init_git_repo(dir: &std::path::Path) {
    let run = |args: &[&str]| {
        Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .expect("git");
    };
    run(&["-c", "init.defaultBranch=main", "init", "-q"]);
    run(&["config", "user.email", "t@t"]);
    run(&["config", "user.name", "t"]);
}

fn make_source_repo(base: &std::path::Path) -> PathBuf {
    let src = base.join("source-repo");
    std::fs::create_dir_all(&src).unwrap();
    // Add a skill
    std::fs::create_dir_all(src.join("skills/meld")).unwrap();
    std::fs::write(
        src.join("skills/meld/SKILL.md"),
        "---\ndescription: meld skill\n---\n# meld\n",
    )
    .unwrap();
    init_git_repo(&src);
    Command::new("git")
        .args(["add", "-A"])
        .current_dir(&src)
        .output()
        .unwrap();
    Command::new("git")
        .args(["commit", "-qm", "initial"])
        .current_dir(&src)
        .output()
        .unwrap();
    src
}

/// `meld <repo>` with no flags.
fn plain(repo: &std::path::Path) -> MeldArgs {
    MeldArgs {
        repo: Some(repo.to_str().unwrap().to_string()),
        ..MeldArgs::default()
    }
}

/// `Paths` whose registry holds one linked source: a directory with `mind_toml`.
fn with_curator(base: &std::path::Path, mind: PathBuf, mind_toml: &str) -> Paths {
    let curator = base.join("curator");
    std::fs::create_dir_all(&curator).unwrap();
    std::fs::write(curator.join("mind.toml"), mind_toml).unwrap();
    let paths = Paths::new(mind, base.join("claude"));
    let source = parse_spec(curator.to_str().unwrap()).unwrap();
    let registry = Registry {
        sources: vec![source],
    };
    registry.save(&paths).unwrap();
    paths
}

/// The names under `dir`, or none when it does not exist.
fn entries(dir: &std::path::Path) -> Vec<PathBuf> {
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    read.map(|e| e.unwrap().path()).collect()
}

#[test]
fn preview_lists_the_items_and_leaves_nothing_behind() {
    // spec: TUI-31 - at the entry's pin and under its namespace; nothing is
    // registered, and the clone is gone.
    let (base, mind) = temp_base();
    let src = make_source_repo(&base);
    let git = |args: &[&str]| {
        let out = Command::new("git").args(args).current_dir(&src).output();
        assert!(out.unwrap().status.success(), "git {args:?}");
    };
    git(&["tag", "v1"]);
    std::fs::create_dir_all(src.join("skills/later")).unwrap();
    std::fs::write(src.join("skills/later/SKILL.md"), "# later\n").unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-qm", "later"]);
    let paths = Paths::new(mind, base.join("claude"));

    let plain = plain(&src);
    let tip = preview(&paths, &plain).unwrap();
    assert_eq!(tip.items, ["skill:later", "skill:meld"]);

    let pinned = MeldArgs {
        alias: Some("jk".to_string()),
        pin: Some("tag=v1".to_string()),
        ..plain
    };
    let at_tag = preview(&paths, &pinned).unwrap();
    assert_eq!(at_tag.items, ["skill:jk:meld"]);
    assert_eq!(at_tag.name, format!("{}@jk", tip.name));

    assert!(Registry::load(&paths).unwrap().sources.is_empty());
    assert_eq!(
        entries(&paths.scratch_dir().unwrap()),
        Vec::<PathBuf>::new()
    );
    cleanup(&base);
}

#[test]
fn preview_of_a_source_that_cannot_be_read_is_an_error() {
    // spec: TUI-31
    let (base, mind) = temp_base();
    let paths = Paths::new(mind, base.join("claude"));
    let missing = preview(&paths, &plain(&base.join("missing")));
    assert!(
        matches!(missing, Err(crate::error::MindError::NotADirectory { .. })),
        "{missing:?}"
    );
    cleanup(&base);
}

#[test]
fn suggested_registry_is_empty_when_no_sources_melded() {
    // spec: TUI-31
    let (base, mind) = temp_base();
    let paths = Paths::new(mind, base.join("claude"));
    assert_eq!(suggested_registry(&paths).unwrap(), []);
    cleanup(&base);
}

#[test]
fn a_suggestion_melds_as_its_entry_says() {
    // spec: TUI-31 - under the entry's namespace, at its pin, and as its kind.
    let (base, mind) = temp_base();
    let paths = with_curator(
        &base,
        mind,
        r#"
[[discover.sources]]
source = "o/plain"

[[discover.sources]]
source = "o/plain"
namespace = "jk"
pin-tag = "v1"

[[discover.sources]]
source = "o/ranged"
pin-version = "^1.2"

[[discover.sources]]
source = "https://github.com/o/links/blob/main/notes/x.md"
kind = "rule"

[[discover.sources]]
source = "o/two-pins"
pin-tag = "v1"
follow-branch = "dev"
"#,
    );
    let got = suggested_registry(&paths).unwrap();
    let shown: Vec<_> = got
        .iter()
        .map(|s| {
            let m = &s.meld;
            (
                s.name.as_str(),
                m.repo.as_deref().unwrap(),
                m.alias.as_deref(),
                m.pin.as_deref(),
                m.kind,
            )
        })
        .collect();
    let link = "https://github.com/o/links/blob/main/notes/x.md";
    assert_eq!(
        shown,
        [
            ("github.com/o/plain", "o/plain", None, None, None),
            (
                "github.com/o/plain@jk",
                "o/plain",
                Some("jk"),
                Some("tag=v1"),
                None
            ),
            (
                "github.com/o/ranged",
                "o/ranged",
                None,
                Some("version=^1.2"),
                None
            ),
            (
                "github.com/o/links#notes/x.md",
                link,
                None,
                None,
                Some(LinkKindArg::Rule)
            ),
        ],
        "an entry `meld` would refuse is left out"
    );
    cleanup(&base);
}

#[test]
fn a_melded_entry_is_not_suggested() {
    // spec: TUI-31 - by identity, so one melded over SSH counts, and the same
    // repo under another namespace does not.
    let (base, mind) = temp_base();
    let paths = with_curator(
        &base,
        mind,
        r#"
[[discover.sources]]
source = "o/agents"

[[discover.sources]]
source = "o/agents"
namespace = "jk"
"#,
    );
    let mut registry = Registry::load(&paths).unwrap();
    registry
        .sources
        .push(parse_spec("git@github.com:o/agents").unwrap());
    registry.save(&paths).unwrap();
    let got = suggested_registry(&paths).unwrap();
    let names: Vec<_> = got.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["github.com/o/agents@jk"]);
    cleanup(&base);
}

#[test]
fn an_entry_in_another_letter_case_is_the_same_suggestion() {
    // spec: TUI-31 STO-105
    let (base, mind) = temp_base();
    let paths = with_curator(
        &base,
        mind,
        r#"
[[discover.sources]]
source = "O/Agents"

[[discover.sources]]
source = "o/new"

[[discover.sources]]
source = "O/new"
"#,
    );
    let mut registry = Registry::load(&paths).unwrap();
    registry.sources.push(parse_spec("o/agents").unwrap());
    registry.save(&paths).unwrap();
    let got = suggested_registry(&paths).unwrap();
    let names: Vec<_> = got.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["github.com/o/new"]);
    cleanup(&base);
}

#[test]
fn a_relative_entry_of_a_cloned_curator_is_not_suggested() {
    // spec: TUI-31 DSC-93 - it names a directory in mind's own sources tree.
    let (base, mind) = temp_base();
    let paths = Paths::new(mind, base.join("claude"));
    let curator = parse_spec("o/curator").unwrap();
    let clone = curator.clone_dir(&paths);
    std::fs::create_dir_all(&clone).unwrap();
    std::fs::write(
        clone.join("mind.toml"),
        "[[discover.sources]]\nsource = \"../sibling\"\n",
    )
    .unwrap();
    let registry = Registry {
        sources: vec![curator],
    };
    registry.save(&paths).unwrap();
    assert_eq!(suggested_registry(&paths).unwrap(), []);
    cleanup(&base);
}

#[test]
fn a_suggestion_carries_no_escapes() {
    // spec: TUI-60
    let (base, mind) = temp_base();
    let paths = with_curator(
        &base,
        mind,
        "[[discover.sources]]\nsource = \"o/r\"\nnamespace = \"\\u001b[31mevil\\u001b[0m\"\n",
    );
    let got = suggested_registry(&paths).unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].meld.alias.as_deref(), Some("evil"));
    assert_eq!(got[0].name, "github.com/o/r@evil");
    cleanup(&base);
}
