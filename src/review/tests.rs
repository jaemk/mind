#![cfg(test)]

use super::*;
use crate::discovery::catalog::{collect_files, item_files};
use crate::paths::Paths;
use crate::source::Pin;
use std::sync::atomic::{AtomicU32, Ordering};

static UNIT_COUNTER: AtomicU32 = AtomicU32::new(0);

struct TmpDir(PathBuf);
impl TmpDir {
    fn new() -> Self {
        let n = UNIT_COUNTER.fetch_add(1, Ordering::SeqCst);
        let p = std::env::temp_dir().join(format!("mind-review-unit-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        TmpDir(p)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for TmpDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn write_file(path: &Path, contents: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, contents).unwrap();
}

/// The findings for a directory that is not melded.
fn run_checks(
    _: &Paths,
    dir: &Path,
    alias: Option<String>,
    fix: bool,
    is_local: bool,
) -> Result<ReviewResult> {
    let url = dir.display().to_string();
    checks::run_checks(&Target::new(dir.to_path_buf(), url, is_local), alias, fix)
}

fn paths_for(base: &Path) -> Paths {
    Paths::new(base.to_path_buf(), base.join("claude"))
}

/// Build a registry Source pointing at `clone_dir` and a Paths that sees it.
fn make_source(name: &str, clone_dir: &Path) -> Source {
    Source {
        name: name.to_string(),
        url: clone_dir.to_string_lossy().into_owned(),
        host: "local".to_string(),
        owner: "test".to_string(),
        repo: name.rsplit('/').next().unwrap_or(name).to_string(),
        commit: None,
        description: None,
        alias: None,
        as_alias: None,
        pin: Pin::default(),
        roots: None,
        flat_skills: false,
        full_history: false,
        add_roots: None,
        item_path: None,
        plugin_path: None,
        plugin_components: None,
        item_kind: None,
        curated_by: None,
        origin: None,
        plugin_version: None,
        install_hooks: Vec::new(),
        items_hooks: Vec::new(),
        install_hook: None,
        install_hook_commit: None,
        profiles: None,
        profile_snapshot: None,
        whole_snapshot: None,
        auto_update: None,
        lobe: None,
        chosen_home: false,
    }
}

// --- review_item_files: the over-cap workflow exclusion is review-only ---

fn file_item(kind: crate::kind::ItemKind, path: PathBuf) -> CatalogItem {
    CatalogItem {
        kind,
        name: "x".to_string(),
        source: "local/test/repo".to_string(),
        plugin: None,
        prefix: None,
        path,
        description: None,
        when_to_use: None,
        link_rel: None,
        bin: None,
        build: None,
        requires: Vec::new(),
        expand: Vec::new(),
        hooks: Vec::new(),
        ignore: None,
    }
}

/// A sparse file `len` bytes long (no real allocation).
fn sparse(path: &Path, len: u64) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let f = std::fs::File::create(path).unwrap();
    f.set_len(len).unwrap();
}

/// `item_files` is the full list (hashing callers rely on it); only
/// `review_item_files` drops a workflow strictly past the cap.
/// spec: WF-55
#[test]
fn review_item_files_drops_only_a_workflow_strictly_over_the_cap() {
    use crate::kind::ItemKind;
    use crate::limits::METADATA_SIZE_LIMIT;
    let tmp = TmpDir::new();
    let over = tmp.path().join("over.js");
    sparse(&over, METADATA_SIZE_LIMIT + 1);
    let at = tmp.path().join("at.js");
    sparse(&at, METADATA_SIZE_LIMIT);
    let rule = tmp.path().join("rule.md");
    sparse(&rule, METADATA_SIZE_LIMIT + 1);

    let wf_over = file_item(ItemKind::Workflow, over.clone());
    assert_eq!(item_files(&wf_over), vec![over]);
    assert!(review_item_files(&wf_over).is_empty());

    let wf_at = file_item(ItemKind::Workflow, at.clone());
    assert_eq!(review_item_files(&wf_at), vec![at]);

    // The cap is a workflow rule: another kind's file is still listed.
    let r = file_item(ItemKind::Rule, rule.clone());
    assert_eq!(review_item_files(&r), vec![rule]);

    // A missing workflow file is not "over the cap".
    let gone = file_item(ItemKind::Workflow, tmp.path().join("gone.js"));
    assert_eq!(review_item_files(&gone).len(), 1);
}

/// spec: DSC-124
#[cfg(unix)]
#[test]
fn item_files_does_not_follow_symlinks_inside_the_item() {
    use crate::kind::ItemKind;
    let tmp = TmpDir::new();
    let item_dir = tmp.path().join("skills/s");
    let outside = tmp.path().join("outside");
    std::fs::create_dir_all(item_dir.join("sub")).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(item_dir.join("SKILL.md"), "x").unwrap();
    std::fs::write(item_dir.join("sub/real.md"), "x").unwrap();
    std::fs::write(outside.join("secret.md"), "x").unwrap();
    std::os::unix::fs::symlink(&outside, item_dir.join("out")).unwrap();
    std::os::unix::fs::symlink(outside.join("secret.md"), item_dir.join("f.md")).unwrap();
    std::os::unix::fs::symlink(".", item_dir.join("loop")).unwrap();

    let item = file_item(ItemKind::Skill, item_dir.clone());
    assert_eq!(
        item_files(&item),
        vec![item_dir.join("SKILL.md"), item_dir.join("sub/real.md")]
    );
}

/// spec: CLI-266
#[test]
fn referenced_source_files_stays_inside_the_owning_item() {
    use crate::kind::ItemKind;
    let tmp = TmpDir::new();
    let item = file_item(ItemKind::Skill, tmp.path().join("skills/s"));
    let content = "run {{self}}/scripts/ok.sh, \
                       {{self}}/../../../etc/passwd, \
                       {{self}}//etc/passwd, \
                       {{self}}/a/../../x, \
                       {{self}}/scripts/*.sh, \
                       {{self}}/scripts/<name>.sh, \
                       {{self}}/scripts/run-{a,b}.sh, \
                       {{self}}/scripts/$NAME";
    let got: Vec<PathBuf> = referenced_source_files(content, &item, &[])
        .into_iter()
        .map(|(_, p, _)| p)
        .collect();
    assert_eq!(got, vec![item.path.join("scripts/ok.sh")]);
}

/// `{{path:[kind:]name}}` resolves to the same-source sibling with that
/// name (and kind, when given), and to nothing when none matches.
/// spec: CLI-191
#[test]
fn referenced_source_files_resolves_path_tokens_by_name_and_kind() {
    use crate::kind::ItemKind;
    let named = |kind, name: &str, path: &str| {
        let mut it = file_item(kind, PathBuf::from(path));
        it.name = name.to_string();
        it
    };
    let me = named(ItemKind::Skill, "me", "/s/me");
    let a = named(ItemKind::Skill, "a", "/s/a");
    let b_agent = named(ItemKind::Agent, "b", "/s/b-agent");
    let b_skill = named(ItemKind::Skill, "b", "/s/b-skill");
    let siblings = [&a, &b_agent, &b_skill];
    let resolve = |content: &str| -> Vec<PathBuf> {
        referenced_source_files(content, &me, &siblings)
            .into_iter()
            .map(|(_, p, _)| p)
            .collect()
    };

    assert_eq!(resolve("{{path:a}}/f.sh"), vec![PathBuf::from("/s/a/f.sh")]);
    // An unqualified name takes the first sibling holding it.
    assert_eq!(
        resolve("{{path:b}}/f.sh"),
        vec![PathBuf::from("/s/b-agent/f.sh")]
    );
    assert_eq!(
        resolve("{{path:skill:b}}/f.sh"),
        vec![PathBuf::from("/s/b-skill/f.sh")]
    );
    assert_eq!(
        resolve("{{path:agent:b}}/f.sh"),
        vec![PathBuf::from("/s/b-agent/f.sh")]
    );
    // Right name, wrong kind; and an unknown name, resolve to nothing.
    assert!(resolve("{{path:agent:a}}/f.sh").is_empty());
    assert!(resolve("{{path:zzz}}/f.sh").is_empty());
    assert!(resolve("{{other}}/f.sh").is_empty());
    // A resource is named by its own token too (RES-10).
    let data = named(ItemKind::Resource, "data.d", "/s/data.d");
    let got = referenced_source_files("{{resources:data.d}}/f.md#top", &me, &[&a, &data]);
    let got: Vec<PathBuf> = got.into_iter().map(|(_, p, _)| p).collect();
    assert_eq!(got, vec![PathBuf::from("/s/data.d/f.md")]);
}

/// The `missing-file` messages of a review of `files`.
fn missing_files(files: &[(&str, &str)]) -> Vec<String> {
    let tmp = TmpDir::new();
    let source_dir = tmp.path().join("src");
    for (path, text) in files {
        write_file(&source_dir.join(path), text);
    }
    let paths = paths_for(tmp.path());
    let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
    assert!(result.hard.is_empty(), "{:?}", result.hard);
    result
        .advisory
        .into_iter()
        .filter(|f| f.kind == "missing-file")
        .map(|f| f.message)
        .collect()
}

const DETECT: (&str, &str) = ("tools/detect/detect", "#!/bin/sh\n");

/// spec: CLI-304
#[test]
fn a_path_after_a_token_that_names_no_file_is_reported() {
    let skill = "---\ndescription: s\n---\n\
        Run `{{self}}/scripts/gone.sh`, then {{self}}/scripts/gone.sh again,\n\
        . {{path:tool:detect}}/lib/none.sh, and {{resources:data}}/no.json.\n\
        Fine: {{self}}/scripts/here.sh, {{self}}/scripts/, {{self}}/scripts/*.py,\n\
        {{path:tool:detect}}/detect, {{resources:data}}/a.json, {{tools:detect}}.\n";
    let got = missing_files(&[
        ("skills/s/SKILL.md", skill),
        ("skills/s/scripts/here.sh", "x\n"),
        DETECT,
        ("resources/data/a.json", "{}\n"),
    ]);
    assert_eq!(
        got,
        [
            "skill:s: {{self}}/scripts/gone.sh names nothing: skill:s has no 'scripts/gone.sh'. \
             Correct the path or add the file.",
            "skill:s: {{path:tool:detect}}/lib/none.sh names nothing: tool:detect has no \
             'lib/none.sh'. Correct the path or add the file.",
            "skill:s: {{resources:data}}/no.json names nothing: resource:data has no 'no.json'. \
             Correct the path or add the file.",
        ]
    );
}

/// spec: CLI-304
#[test]
fn a_declared_bin_the_tool_does_not_have_is_reported() {
    let tool_md = |bin: &str| format!("---\ndescription: d\nbin: {bin}\n---\n");
    let got = missing_files(&[
        ("tools/detect/TOOL.md", &tool_md("detcet.sh")),
        ("tools/detect/detect.sh", "x\n"),
        ("tools/ok/TOOL.md", &tool_md("bin/ok.sh")),
        ("tools/ok/bin/ok.sh", "x\n"),
        ("tools/away/TOOL.md", &tool_md("../ok/bin/ok.sh")),
    ]);
    assert_eq!(got.len(), 2, "{got:?}");
    assert!(
        got[0].starts_with("tool:away: its `bin` '../ok/bin/ok.sh' is not a file of the tool"),
        "{got:?}"
    );
    assert!(
        got[1].starts_with("tool:detect: its `bin` 'detcet.sh' is not a file of the tool")
            && got[1].contains("{{tools:detect}} names nothing"),
        "{got:?}"
    );
}

/// spec: CLI-304
#[test]
fn a_file_an_install_step_can_make_is_not_reported_missing() {
    let skill = (
        "skills/s/SKILL.md",
        "---\ndescription: s\n---\nRun {{path:tool:detect}}/out/run.\n",
    );
    let built = "---\ndescription: d\nbin: out/run\nbuild: make\n---\n";
    assert_eq!(
        missing_files(&[skill, ("tools/detect/TOOL.md", built)]),
        Vec::<String>::new(),
        "a build hook makes it in staging"
    );
    let installs = "---\ndescription: d\nbin: out/run\ninstall: make\n---\n";
    assert_eq!(
        missing_files(&[skill, ("tools/detect/TOOL.md", installs)]),
        Vec::<String>::new(),
        "an install hook makes it in the store"
    );
    let plain = (
        "tools/detect/TOOL.md",
        "---\ndescription: d\nbin: out/run\n---\n",
    );
    assert_eq!(missing_files(&[skill, plain]).len(), 2);
    assert_eq!(
        missing_files(&[skill, plain, ("mind.toml", "[[hooks]]\nrun = \"make\"\n")]),
        Vec::<String>::new(),
        "the source's install hook makes it in the clone"
    );
    let removes = "[[hooks]]\nrun = \"make clean\"\nevent = \"uninstall\"\n";
    assert_eq!(
        missing_files(&[skill, plain, ("mind.toml", removes)]).len(),
        2
    );
}

/// spec: CLI-304 IGN-11
#[test]
fn an_ignored_path_or_a_token_that_stays_as_written_is_not_reported_missing() {
    let got = missing_files(&[
        ("mind.toml", "[source]\nignore = [\"state/\"]\n"),
        (
            "skills/s/SKILL.md",
            "---\ndescription: s\n---\nKeeps notes in {{self}}/state/notes.md.\n",
        ),
        ("skills/s/run.sh", "cat {{self}}/gone.md\n"),
    ]);
    assert_eq!(got, Vec::<String>::new());
}

/// spec: CLI-266
#[cfg(unix)]
#[test]
fn the_missing_file_check_does_not_follow_a_symlink() {
    let tmp = TmpDir::new();
    let source_dir = tmp.path().join("src");
    write_file(
        &source_dir.join("skills/s/SKILL.md"),
        "---\ndescription: s\n---\nRead {{self}}/out/there and {{self}}/out/gone.\n",
    );
    write_file(&tmp.path().join("outside/there"), "x");
    std::os::unix::fs::symlink(tmp.path().join("outside"), source_dir.join("skills/s/out"))
        .unwrap();
    let result = run_checks(&paths_for(tmp.path()), &source_dir, None, false, true).unwrap();
    assert!(result.hard.iter().any(|f| f.kind == "item-symlink"));
    assert!(
        result.advisory.iter().all(|f| f.kind != "missing-file"),
        "neither is told apart: {:?}",
        result.advisory
    );
}

// --- build_source identity ---

/// The synthetic source name is `local/<owner>/<repo>` from the last two
/// path components; an empty, `.`, or `..` owner falls back to `local`.
/// spec: CLI-130
#[test]
fn build_source_derives_owner_and_repo_from_the_path() {
    let name = |p: &str| build_source(Path::new(p), &None, None).name;
    assert_eq!(name("/x/owner/repo"), "local/owner/repo");
    assert_eq!(name("/x/owner/repo/"), "local/owner/repo");
    assert_eq!(name("/x/./repo"), "local/local/repo");
    assert_eq!(name("/x/../repo"), "local/local/repo");
    assert_eq!(name("/repo"), "local/local/repo");
    assert_eq!(name(""), "local/local/repo");
    assert_eq!(name("/"), "local/local/repo");
}

// --- duplicate-tooling detection ---

fn skill_with(tmp: &Path, name: &str, files: &[(&str, &str)]) -> CatalogItem {
    let dir = tmp.join("skills").join(name);
    write_file(&dir.join("SKILL.md"), "# s\n");
    for (rel, body) in files {
        write_file(&dir.join(rel), body);
    }
    let mut it = file_item(crate::kind::ItemKind::Skill, dir);
    it.name = name.to_string();
    it
}

/// A non-markdown, non-empty file byte-identical across two items is one
/// advisory naming both; unique, empty, markdown, and same-item copies are
/// not.
/// spec: CLI-144
#[test]
fn duplicate_tooling_flags_only_shared_non_empty_non_markdown_files() {
    let tmp = TmpDir::new();
    let t = tmp.path();
    let a = skill_with(
        t,
        "a",
        &[
            ("run.sh", "echo hi\n"),
            ("only-a.sh", "echo a\n"),
            ("empty.txt", ""),
            ("notes.md", "shared prose\n"),
            ("one.txt", "twice\n"),
            ("two.txt", "twice\n"),
        ],
    );
    let b = skill_with(
        t,
        "b",
        &[
            ("run.sh", "echo hi\n"),
            ("only-b.sh", "echo b\n"),
            ("empty.txt", ""),
            ("notes.md", "shared prose\n"),
        ],
    );
    let found = duplicate_tooling_findings(&[a, b]);
    assert_eq!(found.len(), 1, "only run.sh is shared tooling: {found:?}");
    assert!(found[0].message.contains("run.sh"), "{:?}", found[0]);
    assert!(
        found[0].message.contains("skill:a") && found[0].message.contains("skill:b"),
        "names both owners: {:?}",
        found[0]
    );

    // A single item has nothing to share with.
    let solo = skill_with(t, "solo", &[("run.sh", "echo hi\n")]);
    assert!(duplicate_tooling_findings(&[solo]).is_empty());
}

// --- collect_files depth cap ---

/// A file in a directory at the depth cap is listed; one a level deeper is
/// not.
/// spec: DSC-124
#[test]
fn collect_files_stops_one_level_past_the_depth_cap() {
    let tmp = TmpDir::new();
    let mut dir = tmp.path().to_path_buf();
    let mut at_cap = None;
    let mut past_cap = None;
    for depth in 0..=crate::install::MAX_ITEM_TREE_DEPTH + 1 {
        if depth > 0 {
            dir = dir.join("d");
        }
        std::fs::create_dir_all(&dir).unwrap();
        if depth == crate::install::MAX_ITEM_TREE_DEPTH {
            at_cap = Some(dir.join("at.txt"));
        }
        if depth == crate::install::MAX_ITEM_TREE_DEPTH + 1 {
            past_cap = Some(dir.join("past.txt"));
        }
    }
    let (at_cap, past_cap) = (at_cap.unwrap(), past_cap.unwrap());
    std::fs::write(&at_cap, "x").unwrap();
    std::fs::write(&past_cap, "x").unwrap();

    let mut out = Vec::new();
    collect_files(tmp.path(), &mut out);
    assert_eq!(out, vec![at_cap]);
}

// --- local target that is not a directory ---

/// A local-path target that does not exist is `NotADirectory`, as for `meld`,
/// not a remote clone attempt.
/// spec: CLI-130
#[test]
fn resolve_target_refuses_a_missing_local_path() {
    let tmp = TmpDir::new();
    let paths = paths_for(tmp.path());
    let missing = tmp.path().join("nope").join("nothing");
    let err = resolve_target(&paths, &missing.to_string_lossy())
        .err()
        .expect("a missing directory must be refused");
    assert!(
        matches!(&err, MindError::NotADirectory { path } if Path::new(path) == missing),
        "{err:?}"
    );
}

// --- target resolution precedence (CLI-130) ---

/// When a bare `owner/repo`-style string matches a registry entry, it must
/// resolve via the registry (not be re-parsed as a spec).
/// spec: CLI-130
#[test]
fn registry_match_beats_spec_for_ambiguous_target() {
    let tmp = TmpDir::new();
    let base = tmp.path();

    // Build a minimal registry with one source whose name ends in "agents".
    let source_dir = base.join("sources/local/test/agents");
    write_file(
        &source_dir.join("skills/review/SKILL.md"),
        "---\ndescription: review\n---\n# review\n",
    );

    // Write a sources.json pointing at the source dir.
    let registry = crate::source::Registry {
        sources: vec![make_source("local/test/agents", &source_dir)],
    };
    let paths = paths_for(base);
    std::fs::create_dir_all(base.join("sources")).unwrap();
    registry.save(&paths).unwrap();

    // "agents" is a suffix match on "local/test/agents" in the registry.
    let result = try_registry_match(&paths, "agents").unwrap();
    assert!(
        result.is_some(),
        "suffix match in registry must return the clone dir"
    );
    let dir = result.unwrap().clone_dir(&paths);
    assert!(
        dir.ends_with("agents"),
        "should resolve to the registered clone dir: {dir:?}"
    );
}

/// A target that matches no registry entry is returned as None, so the
/// caller can fall through to spec/path parsing.
/// spec: CLI-130
#[test]
fn unknown_target_returns_none_from_registry_match() {
    let tmp = TmpDir::new();
    let base = tmp.path();
    let paths = paths_for(base);

    let result = try_registry_match(&paths, "owner/nonexistent").unwrap();
    assert!(result.is_none(), "no match should give None");
}

// --- CLI-214: an existing directory wins over owner/repo parsing --------

/// `resolve_target` reads an existing directory as a local path even when
/// the same string would otherwise parse as `owner/repo` (a two-segment
/// relative path). This exercises the wiring end to end for an existing
/// directory; the ambiguity-detection helper is verified in isolation by
/// `shadow_note_*` below so a test never has to drive the actual remote
/// (clone) branch to prove the local reading is correct.
/// spec: CLI-214
#[test]
fn resolve_target_prefers_an_existing_absolute_directory() {
    let tmp = TmpDir::new();
    let base = tmp.path();
    let dir = base.join("owner").join("repo");
    std::fs::create_dir_all(&dir).unwrap();
    let paths = paths_for(base);

    let target = resolve_target(&paths, &dir.to_string_lossy()).unwrap();
    assert_eq!(target.dir, dir);
    assert!(
        target.is_local,
        "an existing directory must resolve as local"
    );
    assert!(
        target._clone.is_none(),
        "a local directory carries no temp-dir guard"
    );
}

/// The pure ambiguity-note helper: fires when the target ALSO parses as a
/// valid remote repo spec, naming both the target and the escape to force
/// the remote reading.
/// spec: CLI-214
#[test]
fn shadow_note_fires_when_target_also_parses_as_owner_repo() {
    let note = shadow_note("skills/greet").expect("must note the ambiguity");
    assert!(
        note.contains("skills/greet"),
        "must name the target: {note}"
    );
    assert!(
        note.contains("mind review 'github:skills/greet'"),
        "must name the escape to force the remote reading, shell-quoted: {note}"
    );
}

/// CLI-225 regression: the `mind review github:<target>` remedy is a
/// pasteable command, and `target` (the user's own argument) can carry
/// shell metacharacters -- the owner/repo validators reject only `/`,
/// `\`, control chars, and per-part `@`/`#`, so `owner/repo;payload`
/// parses as a valid remote spec (owner `owner`, repo `repo;payload`) and
/// also resolves as a local directory, reaching this note. The identity
/// MUST be shell-quoted so a verbatim paste cannot break out of the frame
/// and run the trailing payload.
/// spec: CLI-225
#[test]
fn shadow_note_shell_quotes_a_metacharacter_target() {
    let evil = "owner/repo;touch pwned";
    let note = shadow_note(evil).expect("owner/repo;... still parses as a remote spec");
    // The dangerous unquoted command must NOT appear...
    assert!(
        !note.contains("`mind review github:owner/repo;touch pwned`")
            && !note.contains("'mind review github:owner/repo;touch pwned'"),
        "the payload must not sit unquoted in the runnable command: {note}"
    );
    // ...and the shell-quoted argument must.
    assert!(
        note.contains("mind review 'github:owner/repo;touch pwned'"),
        "the whole github:<target> argument must be shell-quoted: {note}"
    );
}

/// CLI-225: a target carrying a single quote must still be neutralized --
/// `shell_quote` closes and reopens the quote (`'\''`), so the pasteable
/// command cannot break out. A repo segment may legitimately carry a `'`
/// (the identity validators do not reject it).
/// spec: CLI-225
#[test]
fn shadow_note_neutralizes_an_embedded_single_quote_target() {
    let evil = "owner/repo';id;'x";
    let note = shadow_note(evil).expect("still a remote spec");
    assert!(
        note.contains(r#"mind review 'github:owner/repo'\'';id;'\''x'"#),
        "an embedded single quote must be escaped via the '\\'' idiom: {note}"
    );
}

/// No note when the target does not also parse as a remote spec: an
/// explicit local-path form (`./`, `../`, `/`, `file://`) already means
/// "this local path" unambiguously, so there is nothing to disambiguate.
/// spec: CLI-214
#[test]
fn shadow_note_absent_for_an_explicit_local_path_form() {
    assert_eq!(shadow_note("./skills/greet"), None);
    assert_eq!(shadow_note("/abs/path"), None);
    assert_eq!(shadow_note("../skills/greet"), None);
}

/// The `file://` form is the fourth explicit local-path spelling the doc
/// comment names, and it is the one that goes through a DIFFERENT
/// `parse_spec` branch than `./`, `../`, and `/` (the `strip_prefix` leg).
/// It must also produce no note.
/// spec: CLI-214
#[test]
fn shadow_note_absent_for_the_file_url_local_form() {
    assert_eq!(shadow_note("file:///abs/path"), None);
    assert_eq!(
        shadow_note("file:///abs/path/tree/main/skills/greet"),
        None,
        "a local item-link URL is still a local reading, so there is no ambiguity to report"
    );
}

/// A target that does not parse as a repo spec at all yields no note: the
/// helper must not fabricate an ambiguity (nor panic) for a string that has
/// no remote reading to be ambiguous WITH. `shadow_note` is reached only
/// after the directory already exists, so this is the "a directory with an
/// unusual name" case, e.g. `mind review 'my notes'`.
/// spec: CLI-214
#[test]
fn shadow_note_absent_when_the_target_has_no_remote_reading() {
    assert_eq!(shadow_note("my notes"), None);
    assert_eq!(shadow_note(""), None);
    assert_eq!(
        shadow_note("a/b/c/d"),
        None,
        "too many segments to be an owner/repo spec"
    );
}

/// The ambiguity is not limited to the bare `owner/repo` shape: any target
/// that parses to a non-local host shadows a remote reading, including the
/// explicit `github:` and `git@host:owner/repo` spellings.
/// spec: CLI-214
#[test]
fn shadow_note_fires_for_other_remote_spellings_too() {
    for target in ["github:owner/repo", "git@host:owner/repo"] {
        let note = shadow_note(target)
            .unwrap_or_else(|| panic!("{target} has a remote reading and must be noted"));
        assert!(note.contains(target), "must name the target: {note}");
        assert!(
            note.contains("reviewed as that local path"),
            "must say which reading it took: {note}"
        );
    }
}

// --- hard vs advisory classification (CLI-132) ---

/// A source with all valid items and descriptions has no findings at all.
/// spec: CLI-130, CLI-131
#[test]
fn clean_source_has_no_findings() {
    let tmp = TmpDir::new();
    let base = tmp.path();
    let source_dir = base.join("src");
    write_file(
        &source_dir.join("skills/review/SKILL.md"),
        "---\ndescription: Review the diff\n---\n# review\n",
    );
    let paths = paths_for(base);

    let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
    assert!(
        result.hard.is_empty(),
        "expected no hard findings: {:?}",
        result.hard
    );
    assert!(
        result.advisory.is_empty(),
        "expected no advisory findings: {:?}",
        result.advisory
    );
}

/// Missing description is advisory, not hard.
/// spec: CLI-132
#[test]
fn missing_description_is_advisory() {
    let tmp = TmpDir::new();
    let base = tmp.path();
    let source_dir = base.join("src");
    write_file(
        &source_dir.join("agents/dev.md"),
        "# dev agent\nno frontmatter here\n",
    );
    let paths = paths_for(base);

    let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
    assert!(
        result.hard.is_empty(),
        "missing description must not be hard"
    );
    assert!(
        result
            .advisory
            .iter()
            .any(|f| f.kind == "missing-description"),
        "expected missing-description advisory: {:?}",
        result.advisory
    );
}

/// An item declaring a `[[items]] link` override gets a `custom-link`
/// advisory disclosing the target, so a consumer sees where the item will
/// symlink into their agent home before melding.
/// spec: DSC-97
#[test]
fn custom_link_target_is_disclosed() {
    let tmp = TmpDir::new();
    let base = tmp.path();
    let source_dir = base.join("src");
    write_file(
        &source_dir.join("rules/house-style.md"),
        "---\ndescription: House style\n---\n# house style\n",
    );
    write_file(
        &source_dir.join("mind.toml"),
        "[[items]]\nkind = \"rule\"\nname = \"house-style\"\npath = \"rules/house-style.md\"\n\
             link = \"rules/style.md\"\n",
    );
    let paths = paths_for(base);

    let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
    assert!(
        result.hard.is_empty(),
        "a confined link must not be a hard finding: {:?}",
        result.hard
    );
    let finding = result
        .advisory
        .iter()
        .find(|f| f.kind == "custom-link")
        .unwrap_or_else(|| panic!("expected a custom-link advisory: {:?}", result.advisory));
    assert!(
        finding.message.contains("rules/style.md"),
        "must name the link target: {}",
        finding.message
    );
}

/// An item with no `link` override gets no `custom-link` advisory.
/// spec: DSC-97
#[test]
fn no_custom_link_target_yields_no_disclosure() {
    let tmp = TmpDir::new();
    let base = tmp.path();
    let source_dir = base.join("src");
    write_file(
        &source_dir.join("rules/x.md"),
        "---\ndescription: x\n---\n# x\n",
    );
    let paths = paths_for(base);

    let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
    assert!(
        result.advisory.iter().all(|f| f.kind != "custom-link"),
        "no link override => no custom-link advisory: {:?}",
        result.advisory
    );
}

/// A `[[items]] link` outside a kind directory is a hard scan error (DSC-97
/// is enforced by the catalog scan, so `review` surfaces it via the
/// existing `scan-error` path rather than emitting a `custom-link`
/// advisory for a link that was never admitted).
/// spec: DSC-97
#[test]
fn link_outside_kind_directory_is_a_hard_finding() {
    let tmp = TmpDir::new();
    let base = tmp.path();
    let source_dir = base.join("src");
    write_file(
        &source_dir.join("rules/x.md"),
        "---\ndescription: x\n---\n# x\n",
    );
    write_file(
        &source_dir.join("mind.toml"),
        "[[items]]\nkind = \"rule\"\nname = \"x\"\npath = \"rules/x.md\"\n\
             link = \"settings.json\"\n",
    );
    let paths = paths_for(base);

    let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
    assert!(
        !result.hard.is_empty(),
        "a link outside a kind directory must be a hard finding"
    );
    assert!(
        result.advisory.iter().all(|f| f.kind != "custom-link"),
        "a refused link must not also produce a custom-link advisory: {:?}",
        result.advisory
    );
}

/// A malformed mind.toml (TOML parse error) is a hard error.
/// spec: CLI-132
#[test]
fn malformed_toml_is_hard_error() {
    let tmp = TmpDir::new();
    let base = tmp.path();
    let source_dir = base.join("src");
    std::fs::create_dir_all(&source_dir).unwrap();
    std::fs::write(source_dir.join("mind.toml"), "[[[[bad toml").unwrap();
    let paths = paths_for(base);

    let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
    assert!(
        !result.hard.is_empty(),
        "malformed TOML must produce a hard finding"
    );
    assert!(
        result.hard.iter().any(|f| f.kind == "toml-parse-error"),
        "expected toml-parse-error: {:?}",
        result.hard
    );
}

/// An unknown item kind in [[items]] is a hard error.
/// spec: CLI-132
#[test]
fn unknown_item_kind_is_hard_error() {
    let tmp = TmpDir::new();
    let base = tmp.path();
    let source_dir = base.join("src");
    std::fs::create_dir_all(&source_dir).unwrap();
    std::fs::write(
        source_dir.join("mind.toml"),
        "[[items]]\nkind = \"spell\"\nname = \"x\"\npath = \"x.md\"\n",
    )
    .unwrap();
    let paths = paths_for(base);

    let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
    assert!(
        !result.hard.is_empty(),
        "unknown kind must produce a hard finding"
    );
    assert!(
        result.hard.iter().any(|f| f.kind == "unknown-kind"),
        "expected unknown-kind: {:?}",
        result.hard
    );
}

/// A conflicting [source] pin directive is a hard error.
/// spec: CLI-132
#[test]
fn conflicting_pin_is_hard_error() {
    let tmp = TmpDir::new();
    let base = tmp.path();
    let source_dir = base.join("src");
    std::fs::create_dir_all(&source_dir).unwrap();
    std::fs::write(
        source_dir.join("mind.toml"),
        "[source]\nfollow-branch = \"main\"\npin-tag = \"v1.0\"\n",
    )
    .unwrap();
    let paths = paths_for(base);

    let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
    assert!(
        !result.hard.is_empty(),
        "conflicting pin must produce a hard finding"
    );
    assert!(
        result.hard.iter().any(|f| f.kind == "conflicting-pin"),
        "expected conflicting-pin: {:?}",
        result.hard
    );
}

/// An unresolved {{ns:}} token is a hard error.
/// spec: CLI-132
#[test]
fn bad_ns_token_is_hard_error() {
    let tmp = TmpDir::new();
    let base = tmp.path();
    let source_dir = base.join("src");
    write_file(
        &source_dir.join("agents/lead.md"),
        "---\ndescription: lead\n---\nDelegate to {{ns:nope}}.\n",
    );
    let paths = paths_for(base);

    let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
    assert!(
        !result.hard.is_empty(),
        "unresolved ns token must produce a hard finding"
    );
    assert!(
        result.hard.iter().any(|f| f.kind == "bad-reference"),
        "expected bad-reference: {:?}",
        result.hard
    );
}

/// Unguarded prose references under a prefix are advisory, not hard.
/// spec: CLI-132, CLI-133
#[test]
fn unguarded_ref_under_prefix_is_advisory() {
    let tmp = TmpDir::new();
    let base = tmp.path();
    let source_dir = base.join("src");
    write_file(
        &source_dir.join("agents/lead.md"),
        "---\ndescription: lead\n---\nFollow the dev rule.\n",
    );
    write_file(
        &source_dir.join("rules/dev.md"),
        "---\ndescription: dev\n---\n# dev\n",
    );
    let paths = paths_for(base);

    // With --namespace jk: a prefix is in effect, so the unguarded ref is flagged.
    let result = run_checks(&paths, &source_dir, Some("jk".to_string()), false, true).unwrap();
    assert!(
        result.hard.is_empty(),
        "unguarded ref must not be hard: {:?}",
        result.hard
    );
    assert!(
        result
            .advisory
            .iter()
            .any(|f| f.kind == "unguarded-reference"),
        "expected unguarded-reference advisory: {:?}",
        result.advisory
    );
}

/// An unprefixed source shipping a `:`-bearing bare name is advisory, and
/// the same name under a real prefix is not.
/// spec: DSC-99, DSC-101
#[test]
fn forged_namespace_is_advisory_only_without_a_prefix() {
    let tmp = TmpDir::new();
    let base = tmp.path();
    let source_dir = base.join("src");
    write_file(
        &source_dir.join("commands/acme:deploy.md"),
        "---\ndescription: deploy\n---\n# deploy\n",
    );
    let paths = paths_for(base);

    let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
    assert!(
        result.hard.is_empty(),
        "a forged namespace must not be hard: {:?}",
        result.hard
    );
    assert!(
        result.advisory.iter().any(|f| f.kind == "forged-namespace"),
        "expected forged-namespace advisory: {:?}",
        result.advisory
    );

    // With a prefix in effect the `:` is the namespace separator doing its
    // job, so there is nothing to report.
    let prefixed = run_checks(&paths, &source_dir, Some("jk".to_string()), false, true).unwrap();
    assert!(
        !prefixed
            .advisory
            .iter()
            .any(|f| f.kind == "forged-namespace"),
        "a prefixed source must not be flagged: {:?}",
        prefixed.advisory
    );
}

/// A source whose mind.toml declares an install hook produces an advisory
/// finding with kind "install-hook" containing the declared command.
/// spec: HOOK-40
#[test]
fn declared_install_hook_is_advisory() {
    let tmp = TmpDir::new();
    let base = tmp.path();
    let source_dir = base.join("src");
    std::fs::create_dir_all(&source_dir).unwrap();
    std::fs::write(
        source_dir.join("mind.toml"),
        "[[hooks]]\nrun = \"make build && make install\"\n",
    )
    .unwrap();
    // Add a valid item so the source is otherwise clean.
    write_file(
        &source_dir.join("agents/tool.md"),
        "---\ndescription: tool agent\n---\n# tool\n",
    );
    let paths = paths_for(base);

    let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
    assert!(
        result.hard.is_empty(),
        "declared install hook must not be a hard finding: {:?}",
        result.hard
    );
    let hook_findings: Vec<&Finding> = result
        .advisory
        .iter()
        .filter(|f| f.kind == "install-hook")
        .collect();
    assert_eq!(
        hook_findings.len(),
        1,
        "expected exactly one install-hook advisory: {:?}",
        result.advisory
    );
    assert!(
        hook_findings[0]
            .message
            .contains("make build && make install"),
        "advisory message must include the declared command: {}",
        hook_findings[0].message
    );
}

/// A source that BOTH declares an install hook AND triggers a hard scan
/// error (unknown item kind in [[items]]) must still emit the install-hook
/// advisory. Before the fix, the early return from Check 3 discarded the
/// advisory. After the fix, the advisory is pushed before Check 3 runs.
///
/// This test is the regression guard for the HOOK-40 reachability bug: it
/// must FAIL against code where Check 6 is placed after Check 3, and PASS
/// after the hoist.
/// spec: HOOK-40
#[test]
fn install_hook_advisory_survives_scan_hard_error() {
    let tmp = TmpDir::new();
    let base = tmp.path();
    let source_dir = base.join("src");
    std::fs::create_dir_all(&source_dir).unwrap();
    // Authoritative mind.toml: declares an install hook AND an unknown item
    // kind. The unknown-kind arm triggers an early return from the scan check.
    std::fs::write(
        source_dir.join("mind.toml"),
        "[[hooks]]\nrun = \"make tooling\"\n\
             [[items]]\nkind = \"spell\"\nname = \"x\"\npath = \"x.md\"\n",
    )
    .unwrap();
    let paths = paths_for(base);

    let result = run_checks(&paths, &source_dir, None, false, true).unwrap();

    // The scan must have produced the unknown-kind hard finding.
    assert!(
        result.hard.iter().any(|f| f.kind == "unknown-kind"),
        "expected unknown-kind hard finding: {:?}",
        result.hard
    );

    // The install-hook advisory must still be present despite the early return.
    let hook_findings: Vec<&Finding> = result
        .advisory
        .iter()
        .filter(|f| f.kind == "install-hook")
        .collect();
    assert_eq!(
        hook_findings.len(),
        1,
        "install-hook advisory must survive an early-returning scan error (HOOK-40 reachability bug): {:?}",
        result.advisory
    );
    assert!(
        hook_findings[0].message.contains("make tooling"),
        "advisory must include the declared command: {}",
        hook_findings[0].message
    );
}

/// A source with no install hook declared produces no install-hook
/// advisory. Confirms the check is absent, not spurious.
/// spec: HOOK-40
#[test]
fn no_install_hook_produces_no_advisory() {
    let tmp = TmpDir::new();
    let base = tmp.path();
    let source_dir = base.join("src");
    std::fs::create_dir_all(&source_dir).unwrap();
    std::fs::write(
        source_dir.join("mind.toml"),
        "[source]\ndescription = \"tools\"\n",
    )
    .unwrap();
    write_file(
        &source_dir.join("agents/tool.md"),
        "---\ndescription: tool agent\n---\n# tool\n",
    );
    let paths = paths_for(base);

    let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
    assert!(
        result.hard.is_empty(),
        "the source reviews clean: {:?}",
        result.hard
    );
    assert!(
        result.advisory.iter().all(|f| f.kind != "install-hook"),
        "no install hook declared => no install-hook advisory: {:?}",
        result.advisory
    );
}

/// A source whose mind.toml declares multiple [[hooks]] (an install hook and
/// an optional uninstall hook) produces one advisory finding per hook,
/// each mentioning the hook's label, event, optional/required status, and
/// command.
/// spec: HOOK-40, HOOK-58
#[test]
fn multi_hook_declarations_each_produce_advisory() {
    let tmp = TmpDir::new();
    let base = tmp.path();
    let source_dir = base.join("src");
    std::fs::create_dir_all(&source_dir).unwrap();
    std::fs::write(
        source_dir.join("mind.toml"),
        "[source]\n\
             [[hooks]]\n\
             run = \"npm install\"\n\
             name = \"Install deps\"\n\
             event = \"install\"\n\
             [[hooks]]\n\
             run = \"npm run cleanup\"\n\
             optional = true\n\
             event = \"uninstall\"\n",
    )
    .unwrap();
    write_file(
        &source_dir.join("agents/tool.md"),
        "---\ndescription: tool agent\n---\n# tool\n",
    );
    let paths = paths_for(base);

    let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
    assert!(
        result.hard.is_empty(),
        "multi-hook source must not produce hard findings: {:?}",
        result.hard
    );

    let hook_findings: Vec<&Finding> = result
        .advisory
        .iter()
        .filter(|f| f.kind == "install-hook")
        .collect();
    assert_eq!(
        hook_findings.len(),
        2,
        "expected one advisory per hook: {:?}",
        result.advisory
    );

    // First hook: required install, named "Install deps", runs "npm install".
    let f0 = &hook_findings[0];
    assert!(
        f0.message.contains("required"),
        "first hook must be required: {}",
        f0.message
    );
    assert!(
        f0.message.contains("install"),
        "first hook must be an install event: {}",
        f0.message
    );
    assert!(
        f0.message.contains("Install deps"),
        "first hook label must appear: {}",
        f0.message
    );
    assert!(
        f0.message.contains("npm install"),
        "first hook command must appear: {}",
        f0.message
    );

    // Second hook: optional uninstall, label falls back to command.
    let f1 = &hook_findings[1];
    assert!(
        f1.message.contains("optional"),
        "second hook must be optional: {}",
        f1.message
    );
    assert!(
        f1.message.contains("uninstall"),
        "second hook must be an uninstall event: {}",
        f1.message
    );
    assert!(
        f1.message.contains("npm run cleanup"),
        "second hook command must appear: {}",
        f1.message
    );
}

/// A source with no hooks produces no hook advisory finding.
/// spec: HOOK-58
#[test]
fn no_hooks_at_all_produces_no_hook_advisory() {
    let tmp = TmpDir::new();
    let base = tmp.path();
    let source_dir = base.join("src");
    std::fs::create_dir_all(&source_dir).unwrap();
    std::fs::write(
        source_dir.join("mind.toml"),
        "[source]\ndescription = \"clean source\"\n",
    )
    .unwrap();
    write_file(
        &source_dir.join("agents/tool.md"),
        "---\ndescription: tool agent\n---\n# tool\n",
    );
    let paths = paths_for(base);

    let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
    assert!(
        result.hard.is_empty(),
        "the source reviews clean: {:?}",
        result.hard
    );
    assert!(
        result.advisory.iter().all(|f| f.kind != "install-hook"),
        "no hooks declared => no install-hook advisory: {:?}",
        result.advisory
    );
}

/// Without a prefix, unguarded refs are not reported at all.
/// spec: CLI-133
#[test]
fn unguarded_ref_without_prefix_not_reported() {
    let tmp = TmpDir::new();
    let base = tmp.path();
    let source_dir = base.join("src");
    write_file(
        &source_dir.join("agents/lead.md"),
        "---\ndescription: lead\n---\nFollow the dev rule.\n",
    );
    write_file(
        &source_dir.join("rules/dev.md"),
        "---\ndescription: dev\n---\n# dev\n",
    );
    let paths = paths_for(base);

    // No alias: no prefix, unguarded refs irrelevant.
    let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
    assert!(result.hard.is_empty());
    assert!(
        result
            .advisory
            .iter()
            .all(|f| f.kind != "unguarded-reference"),
        "unguarded ref should not be reported without a prefix: {:?}",
        result.advisory
    );
}

/// A source with a [source].namespace that is not overridden by --namespace also
/// triggers unguarded-reference detection.
/// spec: CLI-131, CLI-133
#[test]
fn source_prefix_also_triggers_unguarded_check() {
    let tmp = TmpDir::new();
    let base = tmp.path();
    let source_dir = base.join("src");
    std::fs::create_dir_all(&source_dir).unwrap();
    std::fs::write(
        source_dir.join("mind.toml"),
        "[source]\nnamespace = \"ag\"\n",
    )
    .unwrap();
    write_file(
        &source_dir.join("agents/lead.md"),
        "---\ndescription: lead\n---\nFollow dev.\n",
    );
    write_file(
        &source_dir.join("rules/dev.md"),
        "---\ndescription: dev\n---\n# dev\n",
    );
    let paths = paths_for(base);

    // No consumer alias: the source's own prefix should trigger the check.
    let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
    assert!(
        result.hard.is_empty(),
        "should be hard-clean: {:?}",
        result.hard
    );
    assert!(
        result
            .advisory
            .iter()
            .any(|f| f.kind == "unguarded-reference"),
        "source prefix should trigger unguarded-reference check: {:?}",
        result.advisory
    );
}

/// A `min-mind-version` the running binary cannot satisfy is a hard error
/// classified as `incompatible-version` (not a generic scan error). The
/// existing tests never exercise the IncompatibleVersion scan arm.
/// spec: CLI-131, CLI-132
#[test]
fn incompatible_min_version_is_hard_error() {
    let tmp = TmpDir::new();
    let base = tmp.path();
    let source_dir = base.join("src");
    std::fs::create_dir_all(&source_dir).unwrap();
    std::fs::write(
        source_dir.join("mind.toml"),
        "[source]\nmin-mind-version = \"99.0\"\n",
    )
    .unwrap();
    let paths = paths_for(base);

    let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
    assert!(
        result.hard.iter().any(|f| f.kind == "incompatible-version"),
        "expected incompatible-version hard finding: {:?}",
        result.hard
    );
}

/// Two distinct bad `{{ns:}}` tokens in two items must BOTH be reported as
/// hard findings, not short-circuit after the first. CLI-132 counts every
/// hard finding so the printer can report the true total. This guards the
/// no-`return`-after-bad-reference behavior of Check 5.
/// spec: CLI-131, CLI-132
#[test]
fn multiple_bad_ns_tokens_all_reported() {
    let tmp = TmpDir::new();
    let base = tmp.path();
    let source_dir = base.join("src");
    write_file(
        &source_dir.join("agents/lead.md"),
        "---\ndescription: lead\n---\nDelegate to {{ns:nope}}.\n",
    );
    write_file(
        &source_dir.join("agents/boss.md"),
        "---\ndescription: boss\n---\nDefer to {{ns:alsonope}}.\n",
    );
    let paths = paths_for(base);

    let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
    let bad: Vec<&Finding> = result
        .hard
        .iter()
        .filter(|f| f.kind == "bad-reference")
        .collect();
    assert_eq!(
        bad.len(),
        2,
        "both bad-reference findings must be present: {:?}",
        result.hard
    );
}

/// A bad `{{ns:}}` token AND an unknown item kind are different hard checks;
/// here the unknown kind aborts the scan, so the report is the unknown-kind
/// finding. This documents that an unknown kind is a scan-level hard error
/// that prevents per-item reference checks (which need a scanned catalog).
/// spec: CLI-132
#[test]
fn unknown_kind_blocks_before_reference_checks() {
    let tmp = TmpDir::new();
    let base = tmp.path();
    let source_dir = base.join("src");
    std::fs::create_dir_all(&source_dir).unwrap();
    // Authoritative mind.toml with a bad kind: scan fails before items exist.
    std::fs::write(
        source_dir.join("mind.toml"),
        "[[items]]\nkind = \"spell\"\nname = \"x\"\npath = \"x.md\"\n",
    )
    .unwrap();
    write_file(
        &source_dir.join("agents/lead.md"),
        "---\ndescription: lead\n---\nDelegate to {{ns:nope}}.\n",
    );
    let paths = paths_for(base);

    let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
    assert!(
        result.hard.iter().any(|f| f.kind == "unknown-kind"),
        "expected unknown-kind to surface: {:?}",
        result.hard
    );
    // The scan aborted, so no per-item reference checks ran.
    assert!(
        result.hard.iter().all(|f| f.kind != "bad-reference"),
        "reference checks must not run once the scan failed: {:?}",
        result.hard
    );
}

/// `--namespace <prefix>` overrides the source's own `[source].namespace` for token
/// expansion: a token that resolves to a *prefixed* sibling stays clean.
/// Confirms the consumer alias flows into effective-name resolution.
/// spec: CLI-133
#[test]
fn alias_flows_into_token_resolution() {
    let tmp = TmpDir::new();
    let base = tmp.path();
    let source_dir = base.join("src");
    write_file(
        &source_dir.join("agents/lead.md"),
        "---\ndescription: lead\n---\nDelegate to {{ns:dev}}.\n",
    );
    write_file(
        &source_dir.join("agents/dev.md"),
        "---\ndescription: dev\n---\n# dev\n",
    );
    let paths = paths_for(base);

    // dev is a real sibling, so {{ns:dev}} resolves under any prefix.
    let result = run_checks(&paths, &source_dir, Some("jk".to_string()), false, true).unwrap();
    assert!(
        result.hard.iter().all(|f| f.kind != "bad-reference"),
        "valid token must resolve under --namespace prefix: {:?}",
        result.hard
    );
}

// --- registry resolution edge cases (CLI-130) ---

/// A selector that matches two registered sources is an AmbiguousSource
/// error, not a panic or a silent pick. `try_registry_match` must surface
/// every candidate.
/// spec: CLI-130
#[test]
fn ambiguous_selector_errors_with_candidates() {
    let tmp = TmpDir::new();
    let base = tmp.path();
    let paths = paths_for(base);
    std::fs::create_dir_all(base.join("sources")).unwrap();

    // Two sources whose names both end in "agents".
    let d1 = base.join("sources/local/alice/agents");
    let d2 = base.join("sources/local/bob/agents");
    std::fs::create_dir_all(&d1).unwrap();
    std::fs::create_dir_all(&d2).unwrap();
    let registry = crate::source::Registry {
        sources: vec![
            make_source("local/alice/agents", &d1),
            make_source("local/bob/agents", &d2),
        ],
    };
    registry.save(&paths).unwrap();

    let err = try_registry_match(&paths, "agents").unwrap_err();
    match err {
        MindError::AmbiguousSource { query, candidates } => {
            assert_eq!(query, "agents");
            assert_eq!(
                candidates.len(),
                2,
                "both candidates listed: {candidates:?}"
            );
        }
        other => panic!("expected AmbiguousSource, got {other:?}"),
    }
}

// --- repo-spec clone + temp cleanup (CLI-130) ---
//
// The remote-spec branch of `resolve_target` is not reachable through the
// public `review()` entry point without a network remote (parse_spec maps
// every offline-cloneable target to host="local", which skips the clone).
// These tests drive the exact clone+guard+cleanup sequence that branch runs,
// against a real local bare repo, so the no-disk-change guarantee (CLI-130)
// is exercised end to end and a neutered guard would fail them.

/// Build a bare git repo at `base/remote.git` containing one clean skill,
/// returning its path. `git clone <path>` works fully offline.
fn make_bare_remote(base: &Path) -> PathBuf {
    let work = base.join("remote-work");
    write_file(
        &work.join("skills/review/SKILL.md"),
        "---\ndescription: Review the diff\n---\n# review\n",
    );
    run_git(&work, &["-c", "init.defaultBranch=main", "init", "-q"]);
    run_git(&work, &["config", "user.email", "t@t"]);
    run_git(&work, &["config", "user.name", "t"]);
    run_git(&work, &["add", "-A"]);
    run_git(&work, &["commit", "-qm", "initial"]);

    let bare = base.join("remote.git");
    run_git(
        base,
        &[
            "clone",
            "--bare",
            "-q",
            &work.to_string_lossy(),
            &bare.to_string_lossy(),
        ],
    );
    bare
}

fn run_git(dir: &Path, args: &[&str]) {
    std::fs::create_dir_all(dir).unwrap();
    let status = std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .expect("run git");
    assert!(status.success(), "git {args:?} failed in {dir:?}");
}

/// Replicates resolve_target's remote branch: clone the bare repo into a
/// scratch tree under MIND_HOME/.tmp, run the checks, then drop the tree. The
/// temp area must be empty after that (CLI-130: clone removed after the check).
fn review_via_clone(paths: &Paths, bare: &Path, alias: Option<String>) -> ReviewResult {
    let guard = paths.scratch_tree("review").unwrap();
    let tmp = guard.to_path_buf();
    git::clone(&bare.to_string_lossy(), &tmp).unwrap();
    assert!(tmp.is_dir(), "clone target should exist mid-review");
    let result = run_checks(paths, &tmp, alias, false, false).unwrap();
    drop(guard);
    assert!(
        !tmp.exists(),
        "the scratch tree must be removed on drop: {tmp:?}"
    );
    result
}

/// A successful review of a freshly cloned bare repo leaves no temp dir
/// behind and the MIND_HOME/.tmp scratch area is empty afterward.
/// spec: CLI-130
#[test]
fn clone_review_success_leaves_no_temp() {
    let tmp = TmpDir::new();
    let base = tmp.path();
    let bare = make_bare_remote(base);
    let paths = paths_for(base);

    let result = review_via_clone(&paths, &bare, None);
    assert!(result.hard.is_empty(), "clean clone: {:?}", result.hard);
    assert_no_review_temp(&paths);
}

/// Even when the cloned repo has a HARD finding, the temp clone is still
/// removed. The guard drops at the end of the review scope regardless of the
/// findings. spec: CLI-130, CLI-132
#[test]
fn clone_review_with_hard_finding_still_cleans_up() {
    let tmp = TmpDir::new();
    let base = tmp.path();
    // A bare repo whose only item carries an unresolved {{ns:}} token.
    let work = base.join("remote-work");
    write_file(
        &work.join("agents/lead.md"),
        "---\ndescription: lead\n---\nDelegate to {{ns:nope}}.\n",
    );
    run_git(&work, &["-c", "init.defaultBranch=main", "init", "-q"]);
    run_git(&work, &["config", "user.email", "t@t"]);
    run_git(&work, &["config", "user.name", "t"]);
    run_git(&work, &["add", "-A"]);
    run_git(&work, &["commit", "-qm", "bad"]);
    let bare = base.join("remote.git");
    run_git(
        base,
        &[
            "clone",
            "--bare",
            "-q",
            &work.to_string_lossy(),
            &bare.to_string_lossy(),
        ],
    );
    let paths = paths_for(base);

    let result = review_via_clone(&paths, &bare, None);
    assert!(
        result.hard.iter().any(|f| f.kind == "bad-reference"),
        "expected the hard finding from the clone: {:?}",
        result.hard
    );
    assert_no_review_temp(&paths);
}

// --- review --policy tests (POL-50) ---

/// A well-formed policy file produces no hard findings and exits successfully.
/// spec: POL-50
#[test]
fn policy_review_valid_file_passes() {
    let tmp = TmpDir::new();
    let policy_path = tmp.path().join("policy.toml");
    std::fs::write(
        &policy_path,
        "[sources]\nallow = [\"github.com/acme/*\"]\nlock = true\n\
             [[sources.auto-meld]]\nrepo = \"acme/baseline\"\n",
    )
    .unwrap();

    let result = review_policy(&policy_path).unwrap();
    assert!(
        result.hard.is_empty(),
        "valid policy must have no hard findings: {:?}",
        result.hard
    );
}

/// A policy with an unknown key (POL-5) is reported as a hard finding.
/// spec: POL-50
#[test]
fn policy_review_unknown_key_is_hard() {
    let tmp = TmpDir::new();
    let policy_path = tmp.path().join("policy.toml");
    // "allowed" is not a valid key; "allow" is.
    std::fs::write(
        &policy_path,
        "[sources]\nallowed = [\"github.com/acme/*\"]\n",
    )
    .unwrap();

    let result = review_policy(&policy_path).unwrap();
    assert!(
        !result.hard.is_empty(),
        "unknown key must produce a hard finding"
    );
    assert!(
        result.hard.iter().any(|f| f.kind == "invalid-policy"),
        "expected invalid-policy finding: {:?}",
        result.hard
    );
}

/// A policy with pinned=true and an unpinned auto_meld entry (POL-21) is
/// reported as a hard finding by review.
/// spec: POL-50
#[test]
fn policy_review_unpinned_entry_with_pinned_flag_is_hard() {
    let tmp = TmpDir::new();
    let policy_path = tmp.path().join("policy.toml");
    // auto_meld entry uses default branch (no tag/ref), but pinned=true.
    std::fs::write(
        &policy_path,
        "[sources]\npinned = true\n\
             [[sources.auto-meld]]\nrepo = \"github.com/acme/baseline\"\n",
    )
    .unwrap();

    let result = review_policy(&policy_path).unwrap();
    assert!(
        !result.hard.is_empty(),
        "pinned=true with unpinned auto_meld must be a hard finding (POL-21)"
    );
    assert!(
        result.hard.iter().any(|f| f.kind == "invalid-policy"),
        "expected invalid-policy finding: {:?}",
        result.hard
    );
}

/// A policy with lock=true and an auto_meld entry outside allow (POL-31) is
/// reported as a hard finding by review.
/// spec: POL-50
#[test]
fn policy_review_auto_meld_outside_allow_with_lock_is_hard() {
    let tmp = TmpDir::new();
    let policy_path = tmp.path().join("policy.toml");
    // auto_meld repo "github.com/other/x" does not match allow pattern.
    std::fs::write(
        &policy_path,
        "[sources]\nlock = true\nallow = [\"github.com/acme/*\"]\n\
             [[sources.auto-meld]]\nrepo = \"github.com/other/x\"\n",
    )
    .unwrap();

    let result = review_policy(&policy_path).unwrap();
    assert!(
        !result.hard.is_empty(),
        "lock=true with auto_meld outside allow must be a hard finding (POL-31)"
    );
    assert!(
        result.hard.iter().any(|f| f.kind == "invalid-policy"),
        "expected invalid-policy finding: {:?}",
        result.hard
    );
}

/// A malformed (un-parseable) TOML policy is a hard `invalid-policy`
/// finding, exactly like an unknown key. Drives `review_policy` through the
/// `load_file` Err arm with a parse error rather than a semantic one.
/// spec: POL-50
#[test]
fn policy_review_malformed_toml_is_hard() {
    let tmp = TmpDir::new();
    let policy_path = tmp.path().join("policy.toml");
    std::fs::write(&policy_path, "[sources\nallow = [").unwrap();

    let result = review_policy(&policy_path).unwrap();
    assert_eq!(
        result.hard.len(),
        1,
        "malformed TOML must be exactly one hard finding: {:?}",
        result.hard
    );
    assert_eq!(result.hard[0].kind, "invalid-policy");
    assert!(
        result.advisory.is_empty(),
        "a parse failure yields no advisories: {:?}",
        result.advisory
    );
}

/// An `auto_meld` entry declaring two pins (tag + ref) is rejected at parse
/// time (POL-5) and surfaces as a hard `invalid-policy` finding via review.
/// spec: POL-50
#[test]
fn policy_review_two_pins_is_hard() {
    let tmp = TmpDir::new();
    let policy_path = tmp.path().join("policy.toml");
    std::fs::write(
        &policy_path,
        "[[sources.auto-meld]]\nrepo = \"github.com/acme/a\"\ntag = \"v1\"\nref = \"abc123\"\n",
    )
    .unwrap();

    let result = review_policy(&policy_path).unwrap();
    assert!(
        result.hard.iter().any(|f| f.kind == "invalid-policy"),
        "two-pin auto_meld must be a hard finding: {:?}",
        result.hard
    );
}

/// A valid-but-empty policy (every control off, no auto_meld) reviews
/// completely clean: zero hard, zero advisory.
/// spec: POL-50
#[test]
fn policy_review_empty_policy_is_clean() {
    let tmp = TmpDir::new();
    let policy_path = tmp.path().join("policy.toml");
    std::fs::write(&policy_path, "").unwrap();

    let result = review_policy(&policy_path).unwrap();
    assert!(
        result.hard.is_empty(),
        "empty policy must have no hard findings: {:?}",
        result.hard
    );
    assert!(
        result.advisory.is_empty(),
        "empty policy must have no advisory findings: {:?}",
        result.advisory
    );
}

/// `lock = true` with an empty `allow` is a valid policy but an advisory:
/// every meld would be blocked. It is NOT a hard finding, so dispatch
/// returns Ok.
/// spec: POL-50
#[test]
fn policy_review_lock_without_allow_is_advisory_only() {
    let tmp = TmpDir::new();
    let policy_path = tmp.path().join("policy.toml");
    // lock=true, no allow, no auto_meld: validate() passes, advisory fires.
    std::fs::write(&policy_path, "[sources]\nlock = true\n").unwrap();

    let result = review_policy(&policy_path).unwrap();
    assert!(
        result.hard.is_empty(),
        "lock-without-allow must not be hard: {:?}",
        result.hard
    );
    assert!(
        result
            .advisory
            .iter()
            .any(|f| f.kind == "lock-without-allow"),
        "expected lock-without-allow advisory: {:?}",
        result.advisory
    );
    // An advisory-only result is not a failure: dispatch returns Ok.
    dispatch_policy(&policy_path)
        .expect("advisory-only policy must dispatch Ok (advisories never fail)");
}

/// An `auto_meld` entry present with `pinned = false` and `lock = false`
/// floats freely: an advisory (`unpinned-auto-meld`), not a hard finding.
/// The policy is valid (no invariant applies when neither flag is set).
/// spec: POL-50
#[test]
fn policy_review_unpinned_auto_meld_is_advisory_only() {
    let tmp = TmpDir::new();
    let policy_path = tmp.path().join("policy.toml");
    std::fs::write(
        &policy_path,
        "[[sources.auto-meld]]\nrepo = \"github.com/acme/baseline\"\n",
    )
    .unwrap();

    let result = review_policy(&policy_path).unwrap();
    assert!(
        result.hard.is_empty(),
        "unpinned floating auto_meld must not be hard: {:?}",
        result.hard
    );
    assert!(
        result
            .advisory
            .iter()
            .any(|f| f.kind == "unpinned-auto-meld"),
        "expected unpinned-auto-meld advisory: {:?}",
        result.advisory
    );
    dispatch_policy(&policy_path).expect("advisory-only policy must dispatch Ok");
}

/// spec: POL-80
#[test]
fn policy_review_accepted_hooks_on_moving_sources_are_advisory_only() {
    let kinds = |text: &str| {
        let tmp = TmpDir::new();
        let path = tmp.path().join("policy.toml");
        std::fs::write(&path, text).unwrap();
        let result = review_policy(&path).unwrap();
        assert!(result.hard.is_empty(), "{:?}", result.hard);
        dispatch_policy(&path).expect("an advisory never fails the review");
        result.advisory.iter().map(|f| f.kind).collect::<Vec<_>>()
    };
    let accept = "[hooks]\naccept = [\"github.com/acme/*\"]\n";
    assert_eq!(kinds(accept), ["unpinned-accepted-hooks"]);
    assert!(kinds(&format!("[sources]\npinned = true\n{accept}")).is_empty());
    assert!(kinds("[hooks]\nlock = true\n").is_empty());
}

/// `dispatch_policy` contract, success arm: a valid policy returns Ok(())
/// and does not raise ReviewFailed. Drives the real dispatch path that the
/// CLI routes `review --policy` through.
/// spec: POL-50
#[test]
fn dispatch_policy_valid_returns_ok() {
    let tmp = TmpDir::new();
    let policy_path = tmp.path().join("policy.toml");
    std::fs::write(
        &policy_path,
        "[sources]\nallow = [\"github.com/acme/*\"]\nlock = true\n\
             [[sources.auto-meld]]\nrepo = \"acme/baseline\"\n",
    )
    .unwrap();

    assert!(
        dispatch_policy(&policy_path).is_ok(),
        "a valid policy must dispatch Ok with no error"
    );
}

/// A policy file that cannot be read was not validated, so it is an error and
/// not a finding.
/// spec: CLI-308 POL-50
#[test]
fn dispatch_policy_on_a_missing_file_is_an_io_error() {
    let tmp = TmpDir::new();
    let missing = tmp.path().join("missing-policy.toml");
    match dispatch_policy(&missing) {
        Err(MindError::Io { path, .. }) => assert_eq!(path, missing),
        other => panic!("expected Err(Io), got {other:?}"),
    }
}

/// `dispatch_policy` failure arm with a semantic (validate) hard error:
/// pinned=true + unpinned auto_meld (POL-21) makes load_file Err, dispatch
/// returns ReviewFailed. Confirms `--policy` actually runs validate(), not
/// just a parse. spec: POL-50
#[test]
fn dispatch_policy_validate_failure_returns_review_failed() {
    let tmp = TmpDir::new();
    let policy_path = tmp.path().join("policy.toml");
    std::fs::write(
        &policy_path,
        "[sources]\npinned = true\n\
             [[sources.auto-meld]]\nrepo = \"github.com/acme/baseline\"\n",
    )
    .unwrap();

    match dispatch_policy(&policy_path) {
        Err(MindError::ReviewFailed { hard }) => {
            assert_eq!(hard, 1, "the POL-21 invariant is one hard finding");
        }
        other => panic!("expected Err(ReviewFailed) from validate failure, got {other:?}"),
    }
}

// --- tooling / path-reference checks + --fix (CLI-135..138) ---

/// An unresolved path token (`{{tools:nope}}`) living in a non-markdown
/// item file (a shell script) is at most advisory, never a hard finding:
/// install never expands a path/tools token outside markdown (NS-53), so
/// it can never break an install the way the same token in a markdown
/// file can. The identical token in SKILL.md, in the same source, still
/// hard-fails (bad_path_token_is_hard_error above), pinning the gate is
/// per-file, not source-wide.
/// spec: CLI-135
#[test]
fn bad_path_token_in_a_non_markdown_file_is_not_a_hard_error() {
    let tmp = TmpDir::new();
    let source_dir = tmp.path().join("src");
    write_file(
        &source_dir.join("skills/review/SKILL.md"),
        "---\ndescription: review\n---\n# review\n",
    );
    write_file(
        &source_dir.join("skills/review/run.sh"),
        "#!/bin/sh\n# run {{tools:nope}} .\n",
    );
    let paths = paths_for(tmp.path());

    let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
    assert!(
        !result.hard.iter().any(|f| f.kind == "bad-reference"),
        "an unresolved path token in a non-markdown file must not be a \
             hard finding: {:?}",
        result.hard
    );
    assert!(
        result.advisory.iter().any(|f| f.kind == "bad-reference"),
        "it should still surface as an advisory, not be silently dropped: \
             {:?}",
        result.advisory
    );
}

/// An unresolved path token (`{{tools:nope}}`) is a hard bad-reference, just
/// like an unresolved `{{ns:}}`.
/// spec: CLI-135
#[test]
fn bad_path_token_is_hard_error() {
    let tmp = TmpDir::new();
    let source_dir = tmp.path().join("src");
    write_file(
        &source_dir.join("skills/review/SKILL.md"),
        "---\ndescription: review\n---\nrun {{tools:nope}} .\n",
    );
    let paths = paths_for(tmp.path());

    let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
    assert!(
        result.hard.iter().any(|f| f.kind == "bad-reference"),
        "an unresolved path token must be a hard bad-reference: {:?}",
        result.hard
    );
}

/// A file listed in `expand:` is not flagged as carrying inert tokens: its
/// tokens expand at install (NS-57), so the CLI-223 net must skip it.
/// spec: CLI-226 NS-57
#[test]
fn expand_listed_file_is_not_flagged_inert() {
    let tmp = TmpDir::new();
    let source_dir = tmp.path().join("src");
    write_file(
        &source_dir.join("skills/review/SKILL.md"),
        "---\ndescription: review\nexpand: run.sh\n---\n# review\n",
    );
    write_file(
        &source_dir.join("skills/review/run.sh"),
        "#!/bin/sh\n# see {{self}}/x\n",
    );
    let paths = paths_for(tmp.path());

    let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
    assert!(
        !result.advisory.iter().any(|f| f.kind == "inert-token"),
        "a token in an expand-listed file is not inert: {:?}",
        result.advisory
    );
    assert!(
        !result.hard.iter().any(|f| f.kind == "bad-reference"),
        "a resolvable {{self}} in a listed file is not a defect: {:?}",
        result.hard
    );
}

/// An unresolved token in an `expand:`-listed file is a HARD bad-reference,
/// unlike the advisory dead-text an unlisted non-markdown file gets.
/// spec: CLI-226 NS-57
#[test]
fn unresolved_token_in_expand_listed_file_is_hard() {
    let tmp = TmpDir::new();
    let source_dir = tmp.path().join("src");
    write_file(
        &source_dir.join("skills/review/SKILL.md"),
        "---\ndescription: review\nexpand: run.sh\n---\n# review\n",
    );
    write_file(
        &source_dir.join("skills/review/run.sh"),
        "#!/bin/sh\n# run {{tools:nope}} .\n",
    );
    let paths = paths_for(tmp.path());

    let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
    assert!(
        result.hard.iter().any(|f| f.kind == "bad-reference"),
        "an unresolved token in a listed file must be hard: {:?}",
        result.hard
    );
}

/// An `expand:` entry naming a file the item does not ship is a hard
/// `bad-expand` finding, matching the install-time BadReference.
/// spec: CLI-226 NS-57
#[test]
fn expand_entry_naming_a_missing_file_is_hard() {
    let tmp = TmpDir::new();
    let source_dir = tmp.path().join("src");
    write_file(
        &source_dir.join("skills/review/SKILL.md"),
        "---\ndescription: review\nexpand: resources/missing.py\n---\n# review\n",
    );
    let paths = paths_for(tmp.path());

    let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
    assert!(
        result.hard.iter().any(|f| f.kind == "bad-expand"),
        "a missing expand target must be a hard bad-expand finding: {:?}",
        result.hard
    );
}

/// A hardcoded install path is an advisory that names the suggested token.
/// spec: CLI-136
#[test]
fn hardcoded_path_is_advisory_with_suggestion() {
    let tmp = TmpDir::new();
    let source_dir = tmp.path().join("src");
    write_file(
        &source_dir.join("skills/review/SKILL.md"),
        "---\ndescription: review\n---\nrun ~/.claude/skills/review/resources/pr.py here\n",
    );
    let paths = paths_for(tmp.path());

    let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
    assert!(
        result.hard.is_empty(),
        "hardcoded path is advisory, not hard"
    );
    let f = result
        .advisory
        .iter()
        .find(|f| f.kind == "hardcoded-path")
        .expect("expected a hardcoded-path advisory");
    assert!(
        f.message.contains("{{self}}/resources/pr.py"),
        "advisory must suggest the token: {}",
        f.message
    );
}

/// A sibling tool named in prose without a token is an advisory, even with no
/// prefix in effect.
/// spec: CLI-137
#[test]
fn bare_tool_reference_is_advisory() {
    let tmp = TmpDir::new();
    let source_dir = tmp.path().join("src");
    write_file(&source_dir.join("tools/detect/detect"), "#!/bin/sh\n");
    write_file(
        &source_dir.join("skills/review/SKILL.md"),
        "---\ndescription: review\n---\nFirst run the detect helper, then review.\n",
    );
    let paths = paths_for(tmp.path());

    // No prefix: the bare-tool advisory still fires (unlike unguarded-reference).
    let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
    assert!(
        result.hard.is_empty(),
        "must be hard-clean: {:?}",
        result.hard
    );
    let f = result
        .advisory
        .iter()
        .find(|f| f.kind == "bare-tool-reference")
        .expect("expected a bare-tool-reference advisory");
    assert!(
        f.message.contains("detect"),
        "names the tool: {}",
        f.message
    );
}

/// A `{{tools:x}}` referent that names a real tool with no resolvable
/// entrypoint reports the ToolNoBin cause, distinct from a plain miss.
/// spec: TOOL-17
#[test]
fn bad_reference_names_tool_no_bin_cause() {
    let tmp = TmpDir::new();
    let source_dir = tmp.path().join("src");
    // A tool dir with no bin file and no TOOL.md: resolved_bin is None.
    write_file(&source_dir.join("tools/x/notes.txt"), "not an entrypoint\n");
    write_file(
        &source_dir.join("skills/review/SKILL.md"),
        "---\ndescription: review\n---\n# review\n\n```\n{{tools:x}} .\n```\n",
    );
    let paths = paths_for(tmp.path());
    let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
    let f = result
        .hard
        .iter()
        .find(|f| f.kind == "bad-reference")
        .expect("expected a bad-reference hard finding");
    assert!(
        f.message.contains("no resolvable entrypoint"),
        "names the ToolNoBin cause: {}",
        f.message
    );

    // A plain miss keeps the historical "does not resolve to any sibling"
    // wording, so only the entrypoint case reads differently.
    write_file(
        &source_dir.join("skills/review/SKILL.md"),
        "---\ndescription: review\n---\n# review\n\n```\n{{tools:nope}} .\n```\n",
    );
    let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
    let f = result
        .hard
        .iter()
        .find(|f| f.kind == "bad-reference")
        .expect("expected a bad-reference hard finding for the miss");
    assert!(
        f.message.contains("does not resolve to any sibling"),
        "a miss keeps the historical wording: {}",
        f.message
    );
}

/// Build a git repo at `source_dir`, committing everything not gitignored.
fn git_commit_all(source_dir: &Path) {
    run_git(source_dir, &["-c", "init.defaultBranch=main", "init", "-q"]);
    run_git(source_dir, &["config", "user.email", "t@t"]);
    run_git(source_dir, &["config", "user.name", "t"]);
    run_git(source_dir, &["add", "-A"]);
    run_git(source_dir, &["commit", "-qm", "initial"]);
}

/// A tool whose `bin`-declaring `TOOL.md` is gitignored resolves in the
/// author's working tree but is absent from a clone: review flags it as
/// `unshipped-tooling`, and the token itself is not a hard bad-reference
/// (it resolves locally).
/// spec: CLI-190
#[test]
fn unshipped_tooling_flags_gitignored_toolmd() {
    let tmp = TmpDir::new();
    let source_dir = tmp.path().join("src");
    write_file(
        &source_dir.join("tools/detect/detect.sh"),
        "#!/bin/sh\necho hi\n",
    );
    write_file(
        &source_dir.join("tools/detect/TOOL.md"),
        "---\ndescription: detect\nbin: detect.sh\n---\n# detect\n",
    );
    write_file(
        &source_dir.join("skills/review/SKILL.md"),
        "---\ndescription: review\n---\n# review\n\n```\n{{tools:detect}} .\n```\n",
    );
    // Gitignore TOOL.md so `git add -A` skips it: it stays untracked, exactly
    // the works-locally-breaks-on-clone case.
    write_file(&source_dir.join(".gitignore"), "TOOL.md\n");
    git_commit_all(&source_dir);

    let paths = paths_for(tmp.path());
    let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
    assert!(
        !result.hard.iter().any(|f| f.kind == "bad-reference"),
        "token resolves locally, so no hard bad-reference: {:?}",
        result.hard
    );
    let f = result
        .advisory
        .iter()
        .find(|f| f.kind == "unshipped-tooling")
        .expect("expected an unshipped-tooling advisory");
    assert!(
        f.message.contains("TOOL.md") && f.message.contains("detect"),
        "names the untracked file and tool: {}",
        f.message
    );
}

/// When the tool's files are all git-tracked, nothing ships broken and there
/// is no unshipped-tooling finding.
/// spec: CLI-190
#[test]
fn unshipped_tooling_silent_when_tracked() {
    let tmp = TmpDir::new();
    let source_dir = tmp.path().join("src");
    write_file(
        &source_dir.join("tools/detect/detect.sh"),
        "#!/bin/sh\necho hi\n",
    );
    write_file(
        &source_dir.join("tools/detect/TOOL.md"),
        "---\ndescription: detect\nbin: detect.sh\n---\n# detect\n",
    );
    write_file(
        &source_dir.join("skills/review/SKILL.md"),
        "---\ndescription: review\n---\n# review\n\n```\n{{tools:detect}} .\n```\n",
    );
    // No gitignore: `git add -A` tracks TOOL.md and the script.
    git_commit_all(&source_dir);

    let paths = paths_for(tmp.path());
    let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
    assert!(
        !result
            .advisory
            .iter()
            .any(|f| f.kind == "unshipped-tooling"),
        "all files tracked, so no unshipped-tooling: {:?}",
        result.advisory
    );
}

/// The check is scoped to a local working-tree target: a remote/clone target
/// (is_local = false) already contains only what ships, so it is skipped even
/// when the working tree it was cloned from would gitignore the file.
/// spec: CLI-190
#[test]
fn unshipped_tooling_skipped_for_non_local_target() {
    let tmp = TmpDir::new();
    let source_dir = tmp.path().join("src");
    write_file(
        &source_dir.join("tools/detect/detect.sh"),
        "#!/bin/sh\necho hi\n",
    );
    write_file(
        &source_dir.join("tools/detect/TOOL.md"),
        "---\ndescription: detect\nbin: detect.sh\n---\n# detect\n",
    );
    write_file(
        &source_dir.join("skills/review/SKILL.md"),
        "---\ndescription: review\n---\n# review\n",
    );
    write_file(&source_dir.join(".gitignore"), "TOOL.md\n");
    git_commit_all(&source_dir);

    let paths = paths_for(tmp.path());
    let result = run_checks(&paths, &source_dir, None, false, false).unwrap();
    assert!(
        !result
            .advisory
            .iter()
            .any(|f| f.kind == "unshipped-tooling"),
        "non-local target must skip the shippability check: {:?}",
        result.advisory
    );
}

/// A skill's bundled `{{self}}/resources/x` file that git does not track
/// resolves in the working tree but is absent from a clone: `review` flags it
/// as `unshipped-tooling` and names the file and the token. This is the
/// non-tool generalization of CLI-190.
/// spec: CLI-191
#[test]
fn unshipped_tooling_flags_gitignored_self_resource() {
    let tmp = TmpDir::new();
    let source_dir = tmp.path().join("src");
    write_file(
        &source_dir.join("skills/review/SKILL.md"),
        "---\ndescription: review\n---\n# review\n\nRun `{{self}}/resources/pr.py` to open a PR.\n",
    );
    write_file(
        &source_dir.join("skills/review/resources/pr.py"),
        "print('pr')\n",
    );
    // Gitignore the bundled resource so `git add -A` skips it (a bare pattern
    // matches the file at any depth).
    write_file(&source_dir.join(".gitignore"), "pr.py\n");
    git_commit_all(&source_dir);

    let paths = paths_for(tmp.path());
    let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
    let f = result
        .advisory
        .iter()
        .find(|f| f.kind == "unshipped-tooling")
        .expect("expected an unshipped-tooling advisory for the bundled resource");
    assert!(
        f.message.contains("pr.py") && f.message.contains("{{self}}/resources/pr.py"),
        "names the untracked file and the token: {}",
        f.message
    );

    // Silent when the resource is tracked.
    let tmp2 = TmpDir::new();
    let source_dir2 = tmp2.path().join("src");
    write_file(
        &source_dir2.join("skills/review/SKILL.md"),
        "---\ndescription: review\n---\n# review\n\nRun `{{self}}/resources/pr.py`.\n",
    );
    write_file(
        &source_dir2.join("skills/review/resources/pr.py"),
        "print('pr')\n",
    );
    git_commit_all(&source_dir2);
    let paths2 = paths_for(tmp2.path());
    let result2 = run_checks(&paths2, &source_dir2, None, false, true).unwrap();
    assert!(
        !result2
            .advisory
            .iter()
            .any(|f| f.kind == "unshipped-tooling"),
        "tracked resource must not be flagged: {:?}",
        result2.advisory
    );
}

/// An item in a submodule, and one that holds a submodule, are reported with
/// the submodule's path, whichever layer offers them. An item with neither, one
/// that ignores the submodule, and a target that is not a working tree are not.
/// spec: CLI-316 IGN-11
#[test]
fn an_item_in_or_around_a_submodule_is_reported() {
    let tmp = TmpDir::new();
    let source_dir = tmp.path().join("src");
    let skill = |rel: &str| {
        write_file(
            &source_dir.join(rel).join("SKILL.md"),
            "---\ndescription: x\n---\n# x\n",
        );
    };
    skill("skills/plain");
    skill("skills/holds");
    skill("skills/ignores");
    let ignore = "[source]\nignore = [\"scratch/\"]\n";
    write_file(&source_dir.join("mind.toml"), ignore);
    // A repository added inside another is a gitlink, as a submodule is.
    skill("skills/solo");
    git_commit_all(&source_dir.join("skills/solo"));
    skill("vendor/packs/deep");
    git_commit_all(&source_dir.join("vendor"));
    for inner in ["skills/holds/lib", "skills/ignores/scratch"] {
        let inner = source_dir.join(inner);
        write_file(&inner.join("run.sh"), "#!/bin/sh\n");
        git_commit_all(&inner);
    }
    git_commit_all(&source_dir);

    let reported = |is_local: bool| -> Vec<String> {
        let paths = paths_for(tmp.path());
        let mut found: Vec<String> = run_checks(&paths, &source_dir, None, false, is_local)
            .unwrap()
            .advisory
            .into_iter()
            .filter(|f| f.kind == "submodule")
            .map(|f| f.message)
            .collect();
        found.sort();
        found
    };
    let by_convention = reported(true);
    assert_eq!(by_convention.len(), 2, "{by_convention:?}");
    assert!(
        by_convention[0].starts_with("skill:holds: 'skills/holds/lib' ")
            && by_convention[0].contains("without the files in it"),
        "{by_convention:?}"
    );
    assert!(
        by_convention[1].starts_with("skill:solo: 'skills/solo' ")
            && by_convention[1].contains("is not offered from a clone"),
        "{by_convention:?}"
    );
    assert_eq!(reported(false), Vec::<String>::new());

    write_file(
        &source_dir.join("mind.toml"),
        "[discover]\nskills = { include = [\"vendor/packs/*/SKILL.md\"] }\n",
    );
    let by_glob = reported(true);
    assert_eq!(by_glob.len(), 1, "{by_glob:?}");
    assert!(
        by_glob[0].starts_with("skill:deep: 'vendor' "),
        "{by_glob:?}"
    );
}

/// A `{{ns:name}}` reference whose only matching sibling is a tool is an
/// advisory `ns-tool-reference`: a tool's bare name is not runnable, so it is
/// the silent failure mode of a `{{tools:}}` written as `{{ns:}}`. A name that
/// also matches a non-tool sibling is not flagged.
/// spec: CLI-192
#[test]
fn ns_reference_to_a_tool_is_advisory() {
    let tmp = TmpDir::new();
    let source_dir = tmp.path().join("src");
    write_file(&source_dir.join("tools/detect/detect"), "#!/bin/sh\n");
    write_file(
        &source_dir.join("skills/review/SKILL.md"),
        "---\ndescription: review\n---\n# review\n\nRun {{ns:detect}} first.\n",
    );
    let paths = paths_for(tmp.path());
    let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
    let f = result
        .advisory
        .iter()
        .find(|f| f.kind == "ns-tool-reference")
        .expect("expected an ns-tool-reference advisory");
    assert!(
        f.message.contains("detect") && f.message.contains("{{tools:detect}}"),
        "names the tool and the correct token: {}",
        f.message
    );

    // A name shared by a non-tool sibling is a legitimate `{{ns:}}` and is not
    // flagged: add an agent also named `detect`.
    write_file(
        &source_dir.join("agents/detect.md"),
        "---\ndescription: detect agent\n---\n# detect\n",
    );
    let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
    assert!(
        !result
            .advisory
            .iter()
            .any(|f| f.kind == "ns-tool-reference"),
        "a name shared with a non-tool sibling must not be flagged: {:?}",
        result.advisory
    );
}

/// An authoritative `mind.toml` (declares `[[items]]`) that git does not track
/// applies to the working tree but is absent from a clone, so `review` flags
/// it. A tracked one, or a metadata-only one, is silent.
/// spec: CLI-193
#[test]
fn unshipped_tooling_flags_gitignored_authoritative_mindtoml() {
    let tmp = TmpDir::new();
    let source_dir = tmp.path().join("src");
    write_file(
        &source_dir.join("guidelines/style.md"),
        "---\ndescription: style\n---\n# style\n",
    );
    write_file(
        &source_dir.join("mind.toml"),
        "[source]\ndescription = \"lib\"\n\n[[items]]\nkind = \"rule\"\nname = \"style\"\npath = \"guidelines/style.md\"\n",
    );
    write_file(&source_dir.join(".gitignore"), "mind.toml\n");
    git_commit_all(&source_dir);

    let paths = paths_for(tmp.path());
    let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
    let f = result
        .advisory
        .iter()
        .find(|f| f.kind == "unshipped-tooling" && f.message.contains("mind.toml"))
        .expect("expected an unshipped-tooling advisory for the untracked mind.toml");
    assert!(
        f.message.contains("inventory"),
        "explains the discovery discrepancy: {}",
        f.message
    );

    // Tracked authoritative mind.toml: silent.
    let tmp2 = TmpDir::new();
    let source_dir2 = tmp2.path().join("src");
    write_file(
        &source_dir2.join("guidelines/style.md"),
        "---\ndescription: style\n---\n# style\n",
    );
    write_file(
        &source_dir2.join("mind.toml"),
        "[source]\ndescription = \"lib\"\n\n[[items]]\nkind = \"rule\"\nname = \"style\"\npath = \"guidelines/style.md\"\n",
    );
    git_commit_all(&source_dir2);
    let paths2 = paths_for(tmp2.path());
    let result2 = run_checks(&paths2, &source_dir2, None, false, true).unwrap();
    assert!(
        !result2
            .advisory
            .iter()
            .any(|f| f.kind == "unshipped-tooling" && f.message.contains("mind.toml")),
        "tracked mind.toml must not be flagged: {:?}",
        result2.advisory
    );
}

/// `--fix` on a local source rewrites hardcoded paths into tokens and bare
/// sibling names into `{{ns:}}`, reporting the changed file.
/// spec: CLI-138
#[test]
fn fix_rewrites_local_source() {
    let tmp = TmpDir::new();
    let source_dir = tmp.path().join("src");
    let skill = source_dir.join("skills/review/SKILL.md");
    write_file(
        &skill,
        "---\ndescription: review\n---\nrun ~/.claude/skills/review/run.sh; hand off to dev\n",
    );
    write_file(
        &source_dir.join("agents/dev.md"),
        "---\ndescription: dev\n---\n# dev\n",
    );
    let paths = paths_for(tmp.path());

    let result = run_checks(&paths, &source_dir, None, true, true).unwrap();
    assert!(!result.fixed.is_empty(), "a file should be reported fixed");
    let rewritten = std::fs::read_to_string(&skill).unwrap();
    assert!(
        rewritten.contains("{{self}}/run.sh"),
        "hardcoded path must become a token: {rewritten}"
    );
    assert!(
        rewritten.contains("{{ns:dev}}"),
        "bare sibling name must be templatized: {rewritten}"
    );
}

/// `--fix` leaves the name of a tool or resource as written: `{{ns:}}` reaches
/// neither, and `review` reports a token that names one.
/// spec: CLI-138 CLI-192
#[test]
fn fix_does_not_wrap_the_name_of_a_store_only_item() {
    let tmp = TmpDir::new();
    let source_dir = tmp.path().join("src");
    let skill = source_dir.join("skills/review/SKILL.md");
    let text = "---\ndescription: review\n---\n\
        Run detect against palette ({{resources:palette}}), then ask dev.\n";
    write_file(&skill, text);
    write_file(&source_dir.join(DETECT.0), DETECT.1);
    write_file(&source_dir.join("resources/palette/a.json"), "{}\n");
    write_file(
        &source_dir.join("agents/dev.md"),
        "---\ndescription: dev\n---\n# dev\n",
    );
    let paths = paths_for(tmp.path());

    run_checks(&paths, &source_dir, None, true, true).unwrap();
    assert_eq!(
        std::fs::read_to_string(&skill).unwrap(),
        text.replace("ask dev", "ask {{ns:dev}}")
    );
    let after = run_checks(&paths, &source_dir, None, false, true).unwrap();
    assert!(
        after.advisory.iter().all(|f| f.kind != "ns-tool-reference"),
        "{:?}",
        after.advisory
    );
}

/// `--fix` against a non-local target refuses and changes nothing.
/// spec: CLI-138
#[test]
fn fix_refuses_non_local_target() {
    let tmp = TmpDir::new();
    let source_dir = tmp.path().join("src");
    let skill = source_dir.join("skills/review/SKILL.md");
    let original = "---\ndescription: review\n---\nrun ~/.claude/skills/review/run.sh\n";
    write_file(&skill, original);
    let paths = paths_for(tmp.path());

    // is_local = false (a registry/remote target): --fix must refuse.
    let result = run_checks(&paths, &source_dir, None, true, false).unwrap();
    assert!(
        result.hard.iter().any(|f| f.kind == "fix-not-local"),
        "non-local --fix must produce a fix-not-local hard finding: {:?}",
        result.hard
    );
    assert!(result.fixed.is_empty(), "nothing should be reported fixed");
    assert_eq!(
        std::fs::read_to_string(&skill).unwrap(),
        original,
        "the file must be unchanged"
    );
}

/// A `{{ns:}}` token in a code block / span / path is an advisory
/// misplaced-reference; one in the frontmatter `name:` field is hard.
/// spec: CLI-139
#[test]
fn misplaced_ns_tokens_are_flagged() {
    let tmp = TmpDir::new();
    let source_dir = tmp.path().join("src");
    // `do` and `dev` are siblings, so the tokens resolve (not bad-reference);
    // they are still misplaced by context.
    write_file(
        &source_dir.join("agents/do.md"),
        "---\nname: do\n---\n# do\n",
    );
    write_file(
        &source_dir.join("agents/dev.md"),
        "---\nname: dev\n---\n# dev\n",
    );
    write_file(
        &source_dir.join("agents/lead.md"),
        "---\nname: {{ns:lead}}\n---\nrun `{{ns:do}}` then see ~/{{ns:dev}}\n",
    );
    write_file(
        &source_dir.join("agents/lead2.md"),
        "---\nname: lead\n---\nx\n",
    );
    let paths = paths_for(tmp.path());

    let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
    // Frontmatter name token -> hard.
    assert!(
        result
            .hard
            .iter()
            .any(|f| f.kind == "misplaced-reference" && f.message.contains("name:")),
        "frontmatter name token must be hard: {:?}",
        result.hard
    );
    // Code-span and path tokens -> advisory.
    let adv = result
        .advisory
        .iter()
        .filter(|f| f.kind == "misplaced-reference")
        .count();
    assert!(
        adv >= 2,
        "code-span + path tokens must be advisory: {:?}",
        result.advisory
    );
}

/// `--fix` un-wraps misplaced `{{ns:}}` tokens back to bare words.
/// spec: CLI-138 CLI-139
#[test]
fn fix_unwraps_misplaced_ns_tokens() {
    let tmp = TmpDir::new();
    let source_dir = tmp.path().join("src");
    write_file(
        &source_dir.join("agents/dev.md"),
        "---\nname: dev\n---\n# dev\n",
    );
    let lead = source_dir.join("agents/lead.md");
    write_file(
        &lead,
        "---\nname: {{ns:lead}}\n---\npath ~/{{ns:dev}} and `{{ns:dev}}`\n",
    );
    let paths = paths_for(tmp.path());

    let result = run_checks(&paths, &source_dir, None, true, true).unwrap();
    assert!(!result.fixed.is_empty());
    let fixed = std::fs::read_to_string(&lead).unwrap();
    assert!(
        fixed.contains("name: lead"),
        "frontmatter name un-wrapped: {fixed}"
    );
    assert!(
        fixed.contains("~/dev") && fixed.contains("`dev`"),
        "path/span un-wrapped: {fixed}"
    );
}

// --- CLI-146: install-hook-safe wording in hardcoded-path (OtherItem) and bare-tool-reference ---

/// The hardcoded-path OtherItem advisory message notes that a path an
/// install hook populates is safe / intentional.
/// spec: CLI-146
#[test]
fn hardcoded_path_other_item_message_notes_install_hook_safe() {
    let tmp = TmpDir::new();
    let source_dir = tmp.path().join("src");
    // A sibling agent at ~/.claude/agents/dev.md is an OtherItem hardcoded
    // path for the skill (it's a sibling, not the item's own resource).
    write_file(
        &source_dir.join("agents/dev.md"),
        "---\ndescription: dev\n---\n# dev\n",
    );
    write_file(
        &source_dir.join("skills/review/SKILL.md"),
        "---\ndescription: review\n---\nuse ~/.claude/agents/dev.md here\n",
    );
    let paths = paths_for(tmp.path());

    let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
    let f = result
        .advisory
        .iter()
        .find(|f| f.kind == "hardcoded-path")
        .expect("expected a hardcoded-path advisory");
    // Must mention the install-hook-safe note (CLI-146).
    assert!(
        f.message.contains("install") && f.message.contains("intentional"),
        "OtherItem hardcoded-path advisory must note install-hook-safe case: {}",
        f.message
    );
    // Must still note the literal path is fragile.
    assert!(
        f.message.contains("fragile"),
        "OtherItem advisory must still say fragile: {}",
        f.message
    );
}

/// The {{self}} OwnResource arm of hardcoded-path keeps its existing
/// fragile-not-broken wording (does NOT mention install-hook-safe).
/// spec: CLI-145 (unchanged), CLI-146 (OwnResource carve-out)
#[test]
fn hardcoded_path_own_resource_arm_unchanged() {
    let tmp = TmpDir::new();
    let source_dir = tmp.path().join("src");
    write_file(
        &source_dir.join("skills/review/SKILL.md"),
        "---\ndescription: review\n---\nrun ~/.claude/skills/review/resources/pr.py here\n",
    );
    let paths = paths_for(tmp.path());

    let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
    let f = result
        .advisory
        .iter()
        .find(|f| f.kind == "hardcoded-path")
        .expect("expected a hardcoded-path advisory");
    // Must contain the existing fragile-not-broken wording (CLI-145).
    assert!(
        f.message.contains("hardcodes its own resource path"),
        "OwnResource arm must keep hardcodes-its-own-resource-path wording: {}",
        f.message
    );
    assert!(
        f.message.contains("this works but assumes"),
        "OwnResource arm must keep works-but-assumes wording: {}",
        f.message
    );
    // Must still suggest the token.
    assert!(
        f.message.contains("{{self}}/resources/pr.py"),
        "OwnResource arm must suggest the token: {}",
        f.message
    );
}

/// The bare-tool-reference advisory message notes that a known-location
/// install-hook path is intentional and safe.
/// spec: CLI-146
#[test]
fn bare_tool_reference_message_notes_install_hook_safe() {
    let tmp = TmpDir::new();
    let source_dir = tmp.path().join("src");
    write_file(&source_dir.join("tools/detect/detect"), "#!/bin/sh\n");
    write_file(
        &source_dir.join("skills/review/SKILL.md"),
        "---\ndescription: review\n---\nFirst run the detect helper, then review.\n",
    );
    let paths = paths_for(tmp.path());

    let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
    let f = result
        .advisory
        .iter()
        .find(|f| f.kind == "bare-tool-reference")
        .expect("expected a bare-tool-reference advisory");
    // Must name the tool.
    assert!(
        f.message.contains("detect"),
        "names the tool: {}",
        f.message
    );
    // Must note the install-hook-safe case (CLI-146).
    assert!(
        f.message.contains("install") && f.message.contains("intentional"),
        "bare-tool-reference advisory must note install-hook-safe case: {}",
        f.message
    );
}

/// Assert no `review-*` scratch dir survives under MIND_HOME/.tmp.
fn assert_no_review_temp(paths: &Paths) {
    let tdir = paths.mind_home.join(".tmp");
    if !tdir.exists() {
        return;
    }
    for entry in std::fs::read_dir(&tdir).unwrap().flatten() {
        let name = entry.file_name();
        assert!(
            !name.to_string_lossy().starts_with("review-"),
            "leftover review temp dir: {:?}",
            entry.path()
        );
    }
}

// ---- DEP-6: `requires` validation in review ----------------------------

#[test]
fn unresolved_requires_entry_is_hard_finding() {
    // spec: DEP-6 CLI-131 CLI-132
    // A `requires:` entry naming a non-existent sibling is a hard
    // bad-reference finding from `review`.
    let tmp = TmpDir::new();
    let base = tmp.path();
    let source_dir = base.join("src");
    write_file(
        &source_dir.join("skills/review/SKILL.md"),
        "---\ndescription: review\nrequires: agent:nonexistent\n---\n# review\n",
    );
    let paths = paths_for(base);

    let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
    let bad_refs: Vec<&Finding> = result
        .hard
        .iter()
        .filter(|f| f.kind == "bad-reference")
        .collect();
    assert!(
        !bad_refs.is_empty(),
        "unresolved requires entry must be a hard bad-reference finding: {:?}",
        result.hard
    );
    assert!(
        bad_refs.iter().any(|f| f.message.contains("nonexistent")),
        "bad-reference message must name the offending entry: {:?}",
        bad_refs
    );
}

#[test]
fn source_qualified_requires_entry_is_hard_finding() {
    // spec: DEP-5 DEP-6 CLI-131
    // A source-qualified `owner/repo#name` entry in `requires` crosses
    // sources and is always a hard bad-reference finding.
    let tmp = TmpDir::new();
    let base = tmp.path();
    let source_dir = base.join("src");
    write_file(
        &source_dir.join("skills/review/SKILL.md"),
        "---\ndescription: review\nrequires: owner/repo#agent:test\n---\n# review\n",
    );
    // Add the agent so the only issue is the source-qualification.
    write_file(
        &source_dir.join("agents/test.md"),
        "---\ndescription: test\n---\n# test\n",
    );
    let paths = paths_for(base);

    let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
    let bad_refs: Vec<&Finding> = result
        .hard
        .iter()
        .filter(|f| f.kind == "bad-reference")
        .collect();
    assert!(
        !bad_refs.is_empty(),
        "source-qualified requires entry must be a hard bad-reference finding: {:?}",
        result.hard
    );
}

#[test]
fn valid_requires_entry_produces_no_hard_finding() {
    // spec: DEP-6
    // A `requires:` entry that resolves to an existing sibling produces no
    // bad-reference finding.
    let tmp = TmpDir::new();
    let base = tmp.path();
    let source_dir = base.join("src");
    write_file(
        &source_dir.join("skills/review/SKILL.md"),
        "---\ndescription: review\nrequires: agent:test\n---\n# review\n",
    );
    write_file(
        &source_dir.join("agents/test.md"),
        "---\ndescription: test\n---\n# test\n",
    );
    let paths = paths_for(base);

    let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
    let bad_refs: Vec<&Finding> = result
        .hard
        .iter()
        .filter(|f| f.kind == "bad-reference")
        .collect();
    assert!(
        bad_refs.is_empty(),
        "valid requires entry must not produce bad-reference: {:?}",
        bad_refs
    );
}

#[test]
fn ambiguous_bare_requires_entry_is_hard_finding() {
    // spec: DEP-6
    // A bare `name` in `requires` that matches siblings of two different
    // kinds is ambiguous and must surface as a hard bad-reference.
    let tmp = TmpDir::new();
    let base = tmp.path();
    let source_dir = base.join("src");
    write_file(
        &source_dir.join("skills/root/SKILL.md"),
        "---\ndescription: root\nrequires: shared\n---\n# root\n",
    );
    // Two siblings with the same bare name "shared" under different kinds.
    write_file(
        &source_dir.join("agents/shared.md"),
        "---\ndescription: agent shared\n---\n# shared\n",
    );
    write_file(
        &source_dir.join("rules/shared.md"),
        "---\ndescription: rule shared\n---\n# shared\n",
    );
    let paths = paths_for(base);

    let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
    let bad_refs: Vec<&Finding> = result
        .hard
        .iter()
        .filter(|f| f.kind == "bad-reference")
        .collect();
    assert!(
        !bad_refs.is_empty(),
        "ambiguous bare-name requires entry must be a hard bad-reference: {:?}",
        result.hard
    );
}
