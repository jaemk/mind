#![cfg(test)]

use super::*;
use crate::kind::ItemKind;
use crate::paths::Paths;
use crate::source::{Pin, Source};
use std::path::PathBuf;

// ---- item-link path classification (LNK-20, WF-6) -----------------

/// Only a `.js` directly under `workflows/` is a workflow. The two
/// predicates pick different refusals, so the boundary between them is what
/// decides whether the operator is told the path names an unsupported kind
/// or an unlinkable file: a `lib/util.js` called a workflow would name an
/// item that does not exist.
// spec: WF-6 LNK-20
#[test]
fn only_a_js_directly_under_workflows_is_a_workflow_link_path() {
    for path in [
        "workflows/deploy.js",
        "pkg/workflows/deploy.js",
        "workflows/DEPLOY.js",
    ] {
        assert!(
            is_workflow_link_path(path),
            "'{path}' names a workflow file"
        );
        assert!(is_js_link_path(path), "'{path}' is also a JavaScript file");
    }

    for path in [
        // right extension, wrong place
        "lib/util.js",
        "deploy.js",
        "workflows/nested/deep.js",
        // right place, wrong extension: the scan is `.js`-exact (WF-3)
        "workflows/deploy.mjs",
        "workflows/deploy.ts",
        "workflows/deploy.js.md",
        "workflows/deploy",
    ] {
        assert!(
            !is_workflow_link_path(path),
            "'{path}' must not be called a workflow"
        );
    }

    for path in ["lib/util.js", "deploy.js", "workflows/nested/deep.js"] {
        assert!(
            is_js_link_path(path),
            "'{path}' is a JavaScript file, refused as one"
        );
    }
    for path in ["skills/review/SKILL.md", "agents/dev.md", "workflows"] {
        assert!(
            !is_js_link_path(path),
            "'{path}' is not a JavaScript file at all"
        );
    }
}

// ---- scan roots unit tests (DSC-50, DSC-51, DSC-52, DSC-53) -------

use std::sync::atomic::{AtomicU32, Ordering};
static UNIT_COUNTER: AtomicU32 = AtomicU32::new(0);

/// Allocate a unique temp dir for a unit test and return a guard that
/// removes it on drop (via a wrapper struct).
struct TmpDir(PathBuf);
impl TmpDir {
    fn new() -> Self {
        let n = UNIT_COUNTER.fetch_add(1, Ordering::SeqCst);
        let p = std::env::temp_dir().join(format!("mind-catalog-unit-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        TmpDir(p)
    }
    fn path(&self) -> &std::path::Path {
        &self.0
    }
}
impl Drop for TmpDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Create a minimal `Source` for a local path fixture.
fn make_source_for(clone: &std::path::Path) -> Source {
    Source {
        name: "local/test/repo".to_string(),
        url: clone.to_string_lossy().into_owned(),
        host: "local".to_string(),
        owner: "test".to_string(),
        repo: "repo".to_string(),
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

/// Create a `Paths` whose sources dir is `base/sources`, so that
/// the clone of `local/test/repo` lives at `base/sources/local/test/repo`.
fn paths_for(base: &std::path::Path) -> Paths {
    Paths::new(base.to_path_buf(), base.join("claude"))
}

fn write_file(path: &std::path::Path, contents: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, contents).unwrap();
}

#[test]
fn convention_discovery_under_single_explicit_root() {
    // spec: DSC-50 DSC-53
    // When [source].roots = ["tools"], items in tools/skills/ etc. are found.
    let tmp = TmpDir::new();
    let base = tmp.path();

    // The clone lands at base/sources/local/test/repo.
    let clone = base.join("sources/local/test/repo");
    write_file(
        &clone.join("tools/skills/meld/SKILL.md"),
        "---\ndescription: meld skill\n---\n# meld\n",
    );
    write_file(
        &clone.join("tools/agents/do.md"),
        "---\ndescription: do agent\n---\n# do\n",
    );
    // Write a mind.toml with roots = ["tools"].
    write_file(&clone.join("mind.toml"), "[source]\nroots = [\"tools\"]\n");

    let paths = paths_for(base);
    let source = make_source_for(&clone);
    let mut items = Vec::new();
    scan_source(&paths, &source, &mut items).unwrap();

    let names: Vec<_> = items.iter().map(|i| i.name.as_str()).collect();
    assert!(names.contains(&"meld"), "expected 'meld': {names:?}");
    assert!(names.contains(&"do"), "expected 'do': {names:?}");
    // No items from the repo root (no skills/ at root).
    assert!(!names.contains(&"review"), "unexpected 'review': {names:?}");
}

#[test]
fn source_roots_override_beats_mindfile_roots() {
    // spec: DSC-51 STO-17
    // Source.roots (--root override) takes precedence over [source].roots in mind.toml.
    let tmp = TmpDir::new();
    let base = tmp.path();

    let clone = base.join("sources/local/test/repo");
    // Items only under "a/".
    write_file(
        &clone.join("a/skills/alpha/SKILL.md"),
        "---\ndescription: alpha\n---\n# alpha\n",
    );
    // Items only under "b/".
    write_file(
        &clone.join("b/skills/beta/SKILL.md"),
        "---\ndescription: beta\n---\n# beta\n",
    );
    // mind.toml says roots = ["b"], but the source override says ["a"].
    write_file(&clone.join("mind.toml"), "[source]\nroots = [\"b\"]\n");

    let paths = paths_for(base);
    let mut source = make_source_for(&clone);
    // Consumer --root override points at "a".
    source.roots = Some(vec!["a".to_string()]);

    let mut items = Vec::new();
    scan_source(&paths, &source, &mut items).unwrap();

    let names: Vec<_> = items.iter().map(|i| i.name.as_str()).collect();
    assert!(
        names.contains(&"alpha"),
        "override root 'a' expected: {names:?}"
    );
    assert!(
        !names.contains(&"beta"),
        "toml root 'b' should be ignored: {names:?}"
    );
}

#[test]
fn two_roots_are_unioned() {
    // spec: DSC-53
    let tmp = TmpDir::new();
    let base = tmp.path();

    let clone = base.join("sources/local/test/repo");
    write_file(
        &clone.join("a/skills/alpha/SKILL.md"),
        "---\ndescription: alpha\n---\n# alpha\n",
    );
    write_file(
        &clone.join("b/skills/beta/SKILL.md"),
        "---\ndescription: beta\n---\n# beta\n",
    );

    let paths = paths_for(base);
    let mut source = make_source_for(&clone);
    source.roots = Some(vec!["a".to_string(), "b".to_string()]);

    let mut items = Vec::new();
    scan_source(&paths, &source, &mut items).unwrap();

    let names: Vec<_> = items.iter().map(|i| i.name.as_str()).collect();
    assert!(names.contains(&"alpha"), "expected alpha: {names:?}");
    assert!(names.contains(&"beta"), "expected beta: {names:?}");
}

#[test]
fn duplicate_item_across_roots_is_an_error() {
    // spec: DSC-53
    let tmp = TmpDir::new();
    let base = tmp.path();

    let clone = base.join("sources/local/test/repo");
    // "review" skill under both "a/" and "b/".
    write_file(
        &clone.join("a/skills/review/SKILL.md"),
        "---\ndescription: review a\n---\n# review\n",
    );
    write_file(
        &clone.join("b/skills/review/SKILL.md"),
        "---\ndescription: review b\n---\n# review\n",
    );

    let paths = paths_for(base);
    let mut source = make_source_for(&clone);
    source.roots = Some(vec!["a".to_string(), "b".to_string()]);

    let mut items = Vec::new();
    let err = scan_source(&paths, &source, &mut items).unwrap_err();
    assert!(
        matches!(err, MindError::DuplicateItem { ref name, .. } if name == "review"),
        "expected DuplicateItem: {err}"
    );
}

// ---- CLI-212/CLI-213: a linked source whose clone dir has vanished ----

// spec: CLI-212
#[test]
fn scan_source_reports_linked_source_gone_when_clone_dir_is_missing() {
    let tmp = TmpDir::new();
    let base = tmp.path();
    // Never created: this source's linked working tree is "gone".
    let clone = base.join("sources/local/test/repo");

    let paths = paths_for(base);
    let source = make_source_for(&clone);
    let mut items = Vec::new();
    let err = scan_source(&paths, &source, &mut items).unwrap_err();
    match err {
        MindError::LinkedSourceGone {
            ref source_name,
            ref path,
        } => {
            assert_eq!(source_name, "local/test/repo");
            assert!(
                path.contains("repo"),
                "path must name the vanished dir: {path}"
            );
        }
        other => panic!("expected LinkedSourceGone, got {other:?}"),
    }
}

// spec: CLI-212
// The PRECEDENCE clause: "raised ... BEFORE a less specific error (a
// convention-scan `InvalidRoot`, or `MindToml::load` silently treating the
// missing directory as 'no mind.toml') could obscure the real cause". Both
// obscuring paths are reachable for the same vanished directory, and
// neither was driven -- so nothing distinguished "the check exists" from
// "the check runs early enough to matter".
#[test]
fn linked_source_gone_wins_over_the_less_specific_scan_errors() {
    let tmp = TmpDir::new();
    let base = tmp.path();
    let paths = paths_for(base);
    let clone = base.join("sources/local/test/repo"); // never created

    // (a) With a `--root` override set, a directory-based scan of a missing
    // root would report `InvalidRoot`, which names a root the user never
    // typed wrong instead of the real cause.
    let mut rooted = make_source_for(&clone);
    rooted.roots = Some(vec!["packages/agents".to_string()]);
    let mut items = Vec::new();
    assert!(
        matches!(
            scan_source(&paths, &rooted, &mut items).unwrap_err(),
            MindError::LinkedSourceGone { .. }
        ),
        "a vanished working tree must not be reported as an InvalidRoot"
    );

    // (b) Without any root override, `MindToml::load` treats the missing
    // directory as "no mind.toml" and the convention scan would simply find
    // nothing -- a silent, empty, successful scan. It must be the error
    // instead.
    let plain = make_source_for(&clone);
    let mut items = Vec::new();
    assert!(
        scan_source(&paths, &plain, &mut items).is_err(),
        "a vanished working tree must not scan as a healthy source with no items"
    );
    assert!(items.is_empty());
}

// spec: CLI-212 CLI-213
#[test]
fn scan_degrades_past_a_gone_linked_source_and_keeps_the_rest() {
    let tmp = TmpDir::new();
    let base = tmp.path();
    let paths = paths_for(base);

    // Source A: a real clone with one item.
    let clone_a = base.join("sources/local/a/repo");
    write_file(
        &clone_a.join("skills/alpha/SKILL.md"),
        "---\ndescription: alpha\n---\n# alpha\n",
    );
    let mut source_a = make_source_for(&clone_a);
    source_a.name = "local/a/repo".to_string();
    source_a.owner = "a".to_string();

    // Source B: a linked source whose clone dir was never created.
    let clone_b = base.join("sources/local/b/repo");
    let mut source_b = make_source_for(&clone_b);
    source_b.name = "local/b/repo".to_string();
    source_b.owner = "b".to_string();

    let registry = Registry {
        sources: vec![source_a, source_b],
    };
    let items = scan(&paths, &registry)
        .expect("scan() must degrade past the gone linked source, not hard-fail the whole call");
    let names: Vec<_> = items.iter().map(|i| i.name.as_str()).collect();
    assert_eq!(
        names,
        vec!["alpha"],
        "the gone source must be skipped and the good source's items kept: {names:?}"
    );
}

// spec: CLI-212
// The narrowness of the degradation: any OTHER scan failure (here, a bad
// --root) still aborts the whole `scan()` call exactly as before.
#[test]
fn scan_still_hard_fails_on_a_non_gone_scan_error() {
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/repo");
    write_file(&clone.join("README.md"), "hi");

    let paths = paths_for(base);
    let mut source = make_source_for(&clone);
    source.roots = Some(vec!["does-not-exist".to_string()]);

    let registry = Registry {
        sources: vec![source],
    };
    let err = scan(&paths, &registry).unwrap_err();
    assert!(
        matches!(err, MindError::InvalidRoot { .. }),
        "a non-LinkedSourceGone failure must still abort scan(): {err}"
    );
}

#[test]
fn flat_skills_discovers_bare_dirs_and_composes_with_roots() {
    // spec: DSC-74
    // With flat_skills set, a skill is a bare-name directory containing a
    // direct SKILL.md under each scan root (no `skills/` container). The
    // SKILL.md anchor disambiguates a skill dir from an arbitrary one, and
    // agent discovery (a conventional `agents/` dir) is unchanged. It composes
    // with roots: here a single root `pkg`.
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/repo");
    // Flat skills directly under the `pkg` root.
    write_file(
        &clone.join("pkg/alpha/SKILL.md"),
        "---\ndescription: alpha\n---\n# alpha\n",
    );
    write_file(
        &clone.join("pkg/beta/SKILL.md"),
        "---\ndescription: beta\n---\n# beta\n",
    );
    // A bare dir with no SKILL.md must NOT be classified as a skill.
    write_file(&clone.join("pkg/notaskill/README.md"), "# nope\n");
    // Agent discovery under the same root is unchanged.
    write_file(
        &clone.join("pkg/agents/dev.md"),
        "---\ndescription: dev\n---\n# dev\n",
    );

    let paths = paths_for(base);
    let mut source = make_source_for(&clone);
    source.roots = Some(vec!["pkg".to_string()]);
    source.flat_skills = true;

    let mut items = Vec::new();
    scan_source(&paths, &source, &mut items).unwrap();
    let skills: Vec<&str> = items
        .iter()
        .filter(|i| i.kind == ItemKind::Skill)
        .map(|i| i.name.as_str())
        .collect();
    assert!(
        skills.contains(&"alpha"),
        "expected flat skill alpha: {skills:?}"
    );
    assert!(
        skills.contains(&"beta"),
        "expected flat skill beta: {skills:?}"
    );
    assert!(
        !skills.contains(&"notaskill"),
        "a dir without SKILL.md must not be a skill: {skills:?}"
    );
    // The agent is still discovered conventionally.
    assert!(
        items
            .iter()
            .any(|i| i.kind == ItemKind::Agent && i.name == "dev"),
        "agent discovery must be unchanged under flat-skills"
    );
}

#[test]
fn flat_skills_off_requires_skills_container() {
    // spec: DSC-74
    // With flat_skills false (the default), a bare-name skill dir at the root
    // is NOT discovered; the `skills/` container is required (DSC-10).
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/repo");
    write_file(
        &clone.join("alpha/SKILL.md"),
        "---\ndescription: alpha\n---\n# alpha\n",
    );

    let paths = paths_for(base);
    let source = make_source_for(&clone); // flat_skills defaults false
    let mut items = Vec::new();
    scan_source(&paths, &source, &mut items).unwrap();
    assert!(
        items.is_empty(),
        "a root-level skill dir must not be found without flat-skills: {:?}",
        items.iter().map(|i| i.name.as_str()).collect::<Vec<_>>()
    );
}

#[test]
fn flat_skills_duplicate_across_roots_is_an_error() {
    // spec: DSC-74 DSC-53
    // Flat discovery composes with multi-root union and the within-source
    // uniqueness check: two roots each shipping a flat `alpha/SKILL.md` is a
    // DuplicateItem, exactly as for the containered layout.
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/repo");
    write_file(
        &clone.join("a/alpha/SKILL.md"),
        "---\ndescription: alpha a\n---\n# alpha\n",
    );
    write_file(
        &clone.join("b/alpha/SKILL.md"),
        "---\ndescription: alpha b\n---\n# alpha\n",
    );

    let paths = paths_for(base);
    let mut source = make_source_for(&clone);
    source.roots = Some(vec!["a".to_string(), "b".to_string()]);
    source.flat_skills = true;

    let mut items = Vec::new();
    let err = scan_source(&paths, &source, &mut items).unwrap_err();
    assert!(
        matches!(err, MindError::DuplicateItem { ref name, .. } if name == "alpha"),
        "expected DuplicateItem for a flat skill across two roots: {err}"
    );
}

#[test]
fn non_directory_root_is_invalid_root_error() {
    // spec: DSC-52
    let tmp = TmpDir::new();
    let base = tmp.path();

    let clone = base.join("sources/local/test/repo");
    std::fs::create_dir_all(&clone).unwrap();

    let paths = paths_for(base);
    let mut source = make_source_for(&clone);
    source.roots = Some(vec!["nonexistent".to_string()]);

    let mut items = Vec::new();
    let err = scan_source(&paths, &source, &mut items).unwrap_err();
    assert!(
        matches!(err, MindError::InvalidRoot { ref root, .. } if root == "nonexistent"),
        "expected InvalidRoot: {err}"
    );
}

#[test]
fn authoritative_mind_toml_ignores_roots() {
    // spec: DSC-52
    let tmp = TmpDir::new();
    let base = tmp.path();

    let clone = base.join("sources/local/test/repo");
    // A rule declared explicitly in mind.toml.
    write_file(
        &clone.join("guidelines/style.md"),
        "---\ndescription: style rule\n---\n# style\n",
    );
    // Convention items under "sub/".
    write_file(
        &clone.join("sub/skills/review/SKILL.md"),
        "---\ndescription: review\n---\n# review\n",
    );
    write_file(
        &clone.join("mind.toml"),
        concat!(
            "[[items]]\n",
            "kind = \"rule\"\n",
            "name = \"style\"\n",
            "path = \"guidelines/style.md\"\n",
        ),
    );

    let paths = paths_for(base);
    let mut source = make_source_for(&clone);
    // Consumer root pointing at "sub/" -- should be ignored for authoritative source.
    source.roots = Some(vec!["sub".to_string()]);

    let mut items = Vec::new();
    scan_source(&paths, &source, &mut items).unwrap();

    let names: Vec<_> = items.iter().map(|i| i.name.as_str()).collect();
    // Only the explicitly declared item; the convention root is ignored.
    assert!(names.contains(&"style"), "expected 'style': {names:?}");
    assert!(
        !names.contains(&"review"),
        "convention scan should be ignored: {names:?}"
    );
}

#[test]
fn absolute_root_pointing_inside_the_clone_is_still_invalid() {
    // spec: DSC-52 CLI-16
    // A root must be repo-root-relative. An ABSOLUTE path is rejected even
    // when it names a real directory INSIDE the clone -- so only the
    // is_absolute() guard can catch it (the escape and is_dir checks would
    // both pass). This isolates the absolute-path guard from the escape guard.
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/repo");
    write_file(
        &clone.join("tools/skills/build/SKILL.md"),
        "---\ndescription: build\n---\n# build\n",
    );
    // The clone path must canonicalize stably (no symlinks in temp here).
    let abs_inside = clone.join("tools").canonicalize().unwrap();
    assert!(abs_inside.is_absolute());

    let paths = paths_for(base);
    let mut source = make_source_for(&clone);
    source.roots = Some(vec![abs_inside.to_string_lossy().into_owned()]);

    let mut items = Vec::new();
    let err = scan_source(&paths, &source, &mut items).unwrap_err();
    assert!(
        matches!(err, MindError::InvalidRoot { .. }),
        "an absolute root, even inside the clone, must be InvalidRoot: {err}"
    );
    assert!(items.is_empty(), "absolute root must contribute nothing");
}

#[test]
fn absolute_root_outside_the_clone_is_invalid() {
    // spec: DSC-52 CLI-16
    // The plain case: an absolute path outside the clone is rejected.
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/repo");
    std::fs::create_dir_all(&clone).unwrap();

    let paths = paths_for(base);
    let mut source = make_source_for(&clone);
    source.roots = Some(vec!["/tmp".to_string()]);

    let mut items = Vec::new();
    let err = scan_source(&paths, &source, &mut items).unwrap_err();
    assert!(
        matches!(err, MindError::InvalidRoot { ref root, .. } if root == "/tmp"),
        "absolute root outside the clone must be InvalidRoot: {err}"
    );
}

#[test]
fn parent_escaping_root_to_existing_sibling_is_invalid_root() {
    // spec: DSC-52 CLI-16
    // The escape guard must reject a `..` root that resolves to a real
    // directory OUTSIDE the clone. This is the adversarial case the is_dir()
    // check alone cannot catch (the sibling exists), so only the
    // canonicalize/starts_with guard stands between it and a read outside the
    // clone.
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/repo");
    // A sibling clone dir that exists and even has scannable items.
    let sibling = base.join("sources/local/test/other");
    write_file(
        &sibling.join("skills/leak/SKILL.md"),
        "---\ndescription: leaked\n---\n# leak\n",
    );
    std::fs::create_dir_all(&clone).unwrap();

    let paths = paths_for(base);
    let mut source = make_source_for(&clone);
    // ../other escapes the clone but points at an existing directory.
    source.roots = Some(vec!["../other".to_string()]);

    let mut items = Vec::new();
    let err = scan_source(&paths, &source, &mut items).unwrap_err();
    assert!(
        matches!(err, MindError::InvalidRoot { ref root, .. } if root == "../other"),
        "escaping root must be InvalidRoot, not a silent read outside the clone: {err}"
    );
    assert!(
        items.is_empty(),
        "no items should leak from outside the clone"
    );
}

#[test]
fn in_clone_dotdot_root_is_allowed() {
    // spec: DSC-50 DSC-52
    // A `..` segment that stays inside the clone (`tools/../tools`) is a
    // legitimate in-clone path and must be accepted, distinguishing it from a
    // genuinely escaping `../x`. Mirror test of the escape rejection: this
    // pins that the guard is not over-broad (rejecting all `..`).
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/repo");
    write_file(
        &clone.join("tools/skills/build/SKILL.md"),
        "---\ndescription: build\n---\n# build\n",
    );

    let paths = paths_for(base);
    let mut source = make_source_for(&clone);
    source.roots = Some(vec!["tools/../tools".to_string()]);

    let mut items = Vec::new();
    scan_source(&paths, &source, &mut items).unwrap();
    let names: Vec<_> = items.iter().map(|i| i.name.as_str()).collect();
    assert!(
        names.contains(&"build"),
        "in-clone .. should resolve: {names:?}"
    );
}

#[test]
fn duplicate_item_check_is_scoped_to_one_source() {
    // spec: DSC-53
    // The (kind, bare_name) duplicate check is per-source: a `review` skill in
    // source A and a `review` skill in source B is NOT a DuplicateItem -- only
    // a collision WITHIN one source's roots is. Regression guard: if the dedup
    // scanned `out` from index 0 instead of this source's slice, this would
    // wrongly error.
    let tmp = TmpDir::new();
    let base = tmp.path();

    let clone_a = base.join("sources/local/test/repo");
    write_file(
        &clone_a.join("skills/review/SKILL.md"),
        "---\ndescription: review a\n---\n# review\n",
    );
    let clone_b = base.join("sources/local/other/repo");
    write_file(
        &clone_b.join("skills/review/SKILL.md"),
        "---\ndescription: review b\n---\n# review\n",
    );

    let paths = paths_for(base);
    let source_a = make_source_for(&clone_a);
    let mut source_b = make_source_for(&clone_b);
    source_b.name = "local/other/repo".to_string();
    source_b.owner = "other".to_string();

    let mut items = Vec::new();
    scan_source(&paths, &source_a, &mut items).unwrap();
    // Scanning B into the same `out` that already holds A's `review` must not
    // be seen as a duplicate.
    scan_source(&paths, &source_b, &mut items)
        .expect("same name in a different source is not a DuplicateItem");
    let reviews = items.iter().filter(|i| i.name == "review").count();
    assert_eq!(reviews, 2, "both sources' review items should be present");
}

#[test]
fn duplicate_across_roots_collides_on_bare_name_under_a_prefix() {
    // spec: DSC-53
    // The duplicate check is on the BARE name, independent of any namespace
    // prefix: two roots each contributing a bare `review` collide even when
    // the source has a prefix/alias (which would prefix both identically).
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/repo");
    write_file(
        &clone.join("a/skills/review/SKILL.md"),
        "---\ndescription: review a\n---\n# review\n",
    );
    write_file(
        &clone.join("b/skills/review/SKILL.md"),
        "---\ndescription: review b\n---\n# review\n",
    );

    let paths = paths_for(base);
    let mut source = make_source_for(&clone);
    source.alias = Some("jk".to_string()); // a namespace prefix is in effect
    source.roots = Some(vec!["a".to_string(), "b".to_string()]);

    let mut items = Vec::new();
    let err = scan_source(&paths, &source, &mut items).unwrap_err();
    assert!(
        matches!(err, MindError::DuplicateItem { ref name, .. } if name == "review"),
        "bare-name collision must error regardless of prefix: {err}"
    );
}

#[test]
fn explicit_empty_roots_list_discovers_nothing() {
    // spec: DSC-50
    // DSC-50 says an UNSET `roots` means a single implicit repo root. An
    // explicitly empty list (`roots = []`) is distinct: it is honored as
    // "scan zero roots", so nothing is discovered. This pins the
    // unset-vs-explicit-empty fork rather than letting [] silently fall back
    // to the repo root. See certification note (spec ambiguity).
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/repo");
    // A conventional item at the repo root: it WOULD be found by the implicit
    // root, so if [] fell back to the repo root this item would appear.
    write_file(
        &clone.join("skills/review/SKILL.md"),
        "---\ndescription: review\n---\n# review\n",
    );
    write_file(&clone.join("mind.toml"), "[source]\nroots = []\n");

    let paths = paths_for(base);
    let source = make_source_for(&clone);

    let mut items = Vec::new();
    scan_source(&paths, &source, &mut items).unwrap();
    assert!(
        items.is_empty(),
        "an explicit empty roots list scans zero roots: {:?}",
        items.iter().map(|i| i.name.as_str()).collect::<Vec<_>>()
    );
}

#[test]
fn unset_roots_falls_back_to_implicit_repo_root() {
    // spec: DSC-50
    // The counterpart to the empty-list case: with no roots configured at all,
    // discovery scans the repo root (the DSC-10..13 behavior). This is the
    // mutation guard distinguishing `None` (implicit ["."]) from `Some([])`.
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/repo");
    write_file(
        &clone.join("skills/review/SKILL.md"),
        "---\ndescription: review\n---\n# review\n",
    );

    let paths = paths_for(base);
    let source = make_source_for(&clone); // roots: None, no mind.toml

    let mut items = Vec::new();
    scan_source(&paths, &source, &mut items).unwrap();
    let names: Vec<_> = items.iter().map(|i| i.name.as_str()).collect();
    assert!(
        names.contains(&"review"),
        "unset roots scans the repo root: {names:?}"
    );
}

fn make_test_item(name: &str, description: Option<&str>) -> CatalogItem {
    CatalogItem {
        kind: ItemKind::Skill,
        name: name.to_string(),
        source: "test-source".to_string(),
        plugin: None,
        prefix: None,
        path: PathBuf::from("/tmp/fake"),
        description: description.map(|s| s.to_string()),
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

#[test]
fn convention_discovers_bare_tool_dir_without_anchor() {
    // spec: TOOL-1 TOOL-5
    // A `tools/<name>/` directory is a tool with no anchor file; the
    // convention default entrypoint is a file named after the tool.
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/repo");
    write_file(&clone.join("tools/detect/detect"), "#!/bin/sh\necho hi\n");
    write_file(&clone.join("tools/detect/lib.sh"), "helper\n");

    let paths = paths_for(base);
    let source = make_source_for(&clone);
    let mut items = Vec::new();
    scan_source(&paths, &source, &mut items).unwrap();

    let tool = items
        .iter()
        .find(|i| i.name == "detect")
        .expect("tool 'detect' discovered");
    assert_eq!(tool.kind, ItemKind::Tool);
    assert_eq!(tool.resolved_bin().as_deref(), Some("detect"));
}

#[test]
fn tool_metadata_comes_from_optional_tool_md() {
    // spec: TOOL-2 TOOL-5 HOOK-70
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/repo");
    write_file(
        &clone.join("tools/shard/TOOL.md"),
        "---\ndescription: shard a plan\nbin: shard.py\nbuild: make shard\n---\n# shard\n",
    );
    write_file(&clone.join("tools/shard/shard.py"), "print('x')\n");

    let paths = paths_for(base);
    let source = make_source_for(&clone);
    let mut items = Vec::new();
    scan_source(&paths, &source, &mut items).unwrap();

    let tool = items.iter().find(|i| i.name == "shard").unwrap();
    assert_eq!(tool.description.as_deref(), Some("shard a plan"));
    // An explicit `bin:` wins over the convention default.
    assert_eq!(tool.resolved_bin().as_deref(), Some("shard.py"));
    // HOOK-70: the per-item build command is read from TOOL.md frontmatter.
    assert_eq!(tool.build.as_deref(), Some("make shard"));
}

#[test]
fn resolved_bin_convention_default_requires_the_file() {
    // spec: TOOL-5
    // With no declared bin and no `tools/<name>/<name>` file present, there is
    // no resolvable entrypoint.
    let tmp = TmpDir::new();
    let base = tmp.path();
    let dir = base.join("tools/empty");
    std::fs::create_dir_all(&dir).unwrap();
    let item = CatalogItem {
        kind: ItemKind::Tool,
        name: "empty".to_string(),
        source: "s".to_string(),
        plugin: None,
        prefix: None,
        path: dir,
        description: None,
        when_to_use: None,
        link_rel: None,
        bin: None,
        build: None,
        requires: Vec::new(),
        expand: Vec::new(),
        hooks: Vec::new(),
        ignore: None,
    };
    assert_eq!(item.resolved_bin(), None);
}

#[test]
fn is_safe_item_name_rejects_traversal_and_separators() {
    // spec: DSC-71
    for ok in ["x", "my-skill", "a.b", "review2", "caf\u{00e9}"] {
        assert!(is_safe_item_name(ok), "{ok:?} should be accepted");
    }
    for bad in ["", ".", "..", "a/b", "../x", "/etc", "a\\b", "x\0y"] {
        assert!(!is_safe_item_name(bad), "{bad:?} should be rejected");
    }
}

#[test]
fn is_safe_item_name_rejects_blocked_unicode() {
    // spec: DSC-96 -- a control character or a security-blocked Unicode
    // code point (bidi override, zero-width) is rejected even though it is
    // not a path separator, so a name cannot render identically to a
    // trusted item's name while installing as a distinct identity.
    for bad in [
        "revie\u{200B}w", // zero-width space mid-name
        "pay\u{202E}oot", // right-to-left override
        "a\x01b",         // C0 control character
    ] {
        assert!(!is_safe_item_name(bad), "{bad:?} should be rejected");
    }
}

#[test]
fn is_safe_link_rel_rejects_escape() {
    // spec: DSC-72
    for ok in ["rules/x.md", "skills/x", "commands/x.toml", "./a/b.md"] {
        assert!(is_safe_link_rel(ok), "{ok:?} should be accepted");
    }
    for bad in [
        "",
        "../../.bashrc",
        "/etc/passwd",
        "~/x",
        "a/../../b",
        "x\0y",
    ] {
        assert!(!is_safe_link_rel(bad), "{bad:?} should be rejected");
    }
}

#[test]
fn from_decl_rejects_unsafe_name() {
    // spec: DSC-71
    let tmp = TmpDir::new();
    let root = tmp.path();
    let source = make_source_for(root);
    let decl = ItemDecl {
        kind: "rule".to_string(),
        name: "../../evil".to_string(),
        path: "rules/x.md".to_string(),
        link: None,
        description: None,
        bin: None,
        build: None,
        install: None,
        update: None,
        uninstall: None,
        hooks: Vec::new(),
        ignore: None,
    };
    let err = from_decl(root, &source, &None, &decl).unwrap_err();
    assert!(
        matches!(err, MindError::MindToml { .. }),
        "an unsafe item name must be a schema error: {err}"
    );
}

#[test]
fn from_decl_rejects_bidi_name() {
    // spec: DSC-96 -- a declared `[[items]] name` carrying a security-blocked
    // Unicode code point is a hard error, since the author wrote it
    // explicitly (unlike a convention-derived name, which is skipped with a
    // warning instead, see `convention_scan_skips_item_with_unsafe_name`).
    let tmp = TmpDir::new();
    let root = tmp.path();
    let source = make_source_for(root);
    let decl = ItemDecl {
        kind: "rule".to_string(),
        name: "revie\u{200B}w".to_string(),
        path: "rules/x.md".to_string(),
        link: None,
        description: None,
        bin: None,
        build: None,
        install: None,
        update: None,
        uninstall: None,
        hooks: Vec::new(),
        ignore: None,
    };
    let err = from_decl(root, &source, &None, &decl).unwrap_err();
    assert!(
        matches!(err, MindError::MindToml { .. }),
        "a bidi/zero-width name must be a schema error: {err}"
    );
}

#[test]
fn convention_scan_skips_item_with_unsafe_name_and_warns() {
    // spec: DSC-96 -- a convention-derived name (a filename in the source
    // tree, not an author-declared value) is skipped with a warning rather
    // than failing the whole scan, so one hostile filename does not make an
    // otherwise-good repo un-meldable.
    let tmp = TmpDir::new();
    let root = tmp.path();
    write_file(&root.join("rules/good.md"), "---\n---\n# good\n");
    write_file(&root.join("rules/b\u{200B}ad.md"), "---\n---\n# bad\n");
    let paths = paths_for(root);
    let source = make_source_for(root);
    let mut items = Vec::new();
    scan_source(&paths, &source, &mut items).unwrap();
    assert_eq!(
        items.iter().filter(|i| i.kind == ItemKind::Rule).count(),
        1,
        "only the safely-named item should surface: {items:?}"
    );
    assert!(items.iter().any(|i| i.name == "good"));
    assert!(
        !items.iter().any(|i| i.name.contains('\u{200B}')),
        "the unsafely-named item must not be in the catalog"
    );
}

#[test]
fn is_confined_link_target_requires_a_kind_directory() {
    // spec: DSC-97
    // The four original kind directories stay mutually interchangeable, so
    // a rule may still surface under any of them (TOOL-4's cross-kind case).
    for ok in [
        "skills/x",
        "agents/x.md",
        "rules/x.md",
        "tools/x",
        "./rules/x.md",
    ] {
        assert!(
            is_confined_link_target(ok, ItemKind::Rule),
            "{ok:?} should be accepted"
        );
    }
    // A link that is the kind directory itself names no item below it.
    for bad in [
        "settings.json",
        "hooks/x.json",
        ".claude/settings.json",
        "",
        "skills",
        "./rules",
        "agents/.",
        "tools/./",
    ] {
        assert!(
            !is_confined_link_target(bad, ItemKind::Rule),
            "{bad:?} should be rejected"
        );
    }
}

#[test]
fn only_a_command_may_link_into_the_commands_directory() {
    // spec: DSC-97 -- a file under `commands/` is not inert: the harness
    // offers it as `/<name>`. So the cross-kind allowance stops at that one
    // directory; otherwise a source's rule (or skill, or tool) content
    // becomes an invocable slash command a consumer who filtered their
    // install to "rules only" never asked for.
    for kind in [
        ItemKind::Skill,
        ItemKind::Agent,
        ItemKind::Rule,
        ItemKind::Tool,
    ] {
        assert!(
            !is_confined_link_target("commands/deploy.md", kind),
            "{kind:?} must not be able to link into commands/"
        );
    }
    assert!(
        is_confined_link_target("commands/deploy.md", ItemKind::Command),
        "a command's own kind directory must still be allowed"
    );
    assert!(
        is_confined_link_target("commands/frontend/component.md", ItemKind::Command),
        "a command may still nest inside its own kind directory (CMD-2)"
    );
    // The reverse direction is unchanged: a command may surface under
    // another kind directory, like any other item.
    assert!(is_confined_link_target(
        "rules/deploy.md",
        ItemKind::Command
    ));
}

#[test]
fn only_a_workflow_may_link_into_the_workflows_directory() {
    // spec: WF-8 -- `workflows/` carries DSC-97's extra condition for the
    // same reason `commands/` does: a file there is not content the harness
    // offers, it is something the harness runs.
    for kind in [
        ItemKind::Skill,
        ItemKind::Agent,
        ItemKind::Rule,
        ItemKind::Command,
        ItemKind::Tool,
    ] {
        assert!(
            !is_confined_link_target("workflows/deploy.js", kind),
            "{kind:?} must not be able to link into workflows/"
        );
    }
    assert!(
        is_confined_link_target("workflows/deploy.js", ItemKind::Workflow),
        "a workflow's own kind directory must be allowed"
    );
    // `workflows/` joins the accepted set, so a workflow may still surface
    // under another kind directory and the two conditions do not interfere.
    assert!(is_confined_link_target(
        "rules/deploy.md",
        ItemKind::Workflow
    ));
    assert!(!is_confined_link_target(
        "commands/deploy.md",
        ItemKind::Workflow
    ));
}

#[test]
fn a_workflow_takes_its_description_and_when_to_use_from_meta() {
    // spec: WF-1 WF-2 WF-3 WF-4 WF-51
    let tmp = TmpDir::new();
    let root = tmp.path();
    write_file(
        &root.join("workflows/review.js"),
        "export const meta = {\n  name: 'review-changes',\n  \
             description: 'Review changed files',\n  whenToUse: 'before a PR',\n}\n",
    );
    // Flat and `.js`-only: neither of these is an item (WF-2, WF-3).
    write_file(
        &root.join("workflows/nested/deep.js"),
        "export const meta = {}",
    );
    write_file(&root.join("workflows/modern.mjs"), "export const meta = {}");
    let paths = paths_for(root);
    let source = make_source_for(root);
    let mut items = Vec::new();
    scan_source(&paths, &source, &mut items).unwrap();

    let wfs: Vec<_> = items
        .iter()
        .filter(|i| i.kind == ItemKind::Workflow)
        .collect();
    assert_eq!(wfs.len(), 1, "one flat `.js` workflow only: {items:?}");
    let wf = wfs[0];
    // spec: WF-21 -- the name is the file stem, NOT the `meta.name`.
    assert_eq!(wf.name, "review");
    assert_eq!(wf.description.as_deref(), Some("Review changed files"));
    assert_eq!(wf.when_to_use.as_deref(), Some("before a PR"));
    assert_eq!(
        wf.display_description().as_deref(),
        Some("Review changed files - before a PR"),
        "a display surface reads the pair as the harness renders it"
    );
}

#[test]
fn a_declared_description_overrides_meta_and_leaves_when_to_use() {
    // spec: WF-4 WF-51 DSC-32 -- the `[[items]]` override replaces the
    // description read from `meta`; `whenToUse` is a separate field, so it
    // survives, which is the case folding the two together could not express.
    let tmp = TmpDir::new();
    let root = tmp.path();
    write_file(
        &root.join("workflows/review.js"),
        "export const meta = {\n  description: 'from meta',\n  \
             whenToUse: 'before a PR',\n}\n",
    );
    write_file(
        &root.join("mind.toml"),
        "[[items]]\nkind = \"workflow\"\nname = \"review\"\n\
             path = \"workflows/review.js\"\ndescription = \"declared\"\n",
    );
    let paths = paths_for(root);
    let source = make_source_for(root);
    let mut items = Vec::new();
    scan_source(&paths, &source, &mut items).unwrap();

    let wf = items
        .iter()
        .find(|i| i.kind == ItemKind::Workflow)
        .expect("the declared workflow");
    assert_eq!(wf.description.as_deref(), Some("declared"));
    assert_eq!(wf.when_to_use.as_deref(), Some("before a PR"));
    assert_eq!(
        wf.display_description().as_deref(),
        Some("declared - before a PR")
    );
}

#[test]
fn an_unreadable_workflow_meta_lists_without_a_description() {
    // spec: WF-5 WF-31 -- the reader never fails a scan on the shape of a
    // workflow's code. A file with no `meta` at all is still an item.
    let tmp = TmpDir::new();
    let root = tmp.path();
    write_file(
        &root.join("workflows/odd.js"),
        "const meta = buildMeta()\nexport { meta }\n",
    );
    let paths = paths_for(root);
    let source = make_source_for(root);
    let mut items = Vec::new();
    scan_source(&paths, &source, &mut items).unwrap();

    let wf = items
        .iter()
        .find(|i| i.kind == ItemKind::Workflow)
        .expect("the workflow is still discovered");
    assert_eq!(wf.name, "odd");
    assert_eq!(wf.description, None);
    assert_eq!(wf.when_to_use, None);
    assert_eq!(wf.display_description(), None);
}

#[test]
fn from_decl_rejects_a_non_command_linking_into_commands() {
    // spec: DSC-97 -- the scan-level refusal, so the rejection happens
    // before install ever runs, and the message says why.
    let tmp = TmpDir::new();
    let root = tmp.path();
    let source = make_source_for(root);
    let decl = ItemDecl {
        kind: "rule".to_string(),
        name: "style".to_string(),
        path: "rules/style.md".to_string(),
        link: Some("commands/deploy.md".to_string()),
        description: None,
        bin: None,
        build: None,
        install: None,
        update: None,
        uninstall: None,
        hooks: Vec::new(),
        ignore: None,
    };
    let err = from_decl(root, &source, &None, &decl).unwrap_err();
    match &err {
        MindError::MindToml { msg, .. } => assert!(
            msg.contains("commands/"),
            "the message must name the directory it refused: {msg}"
        ),
        other => panic!("expected a MindToml schema error, got: {other:?}"),
    }
    // The same declaration as a command is accepted.
    let decl = ItemDecl {
        kind: "command".to_string(),
        path: "commands/deploy.md".to_string(),
        ..decl
    };
    assert!(
        from_decl(root, &source, &None, &decl).is_ok(),
        "a command linking into commands/ must still be accepted"
    );
}

#[test]
fn from_decl_rejects_link_outside_kind_directory() {
    // spec: DSC-97 -- H4: an `[[items]] link` outside a kind directory
    // (e.g. the agent-home root) is rejected before install ever runs, so
    // a source cannot plant a symlink at `settings.json` and have a
    // harness read attacker-controlled item content as its own config.
    let tmp = TmpDir::new();
    let root = tmp.path();
    let source = make_source_for(root);
    let decl = ItemDecl {
        kind: "rule".to_string(),
        name: "x".to_string(),
        path: "rules/x.md".to_string(),
        link: Some("settings.json".to_string()),
        description: None,
        bin: None,
        build: None,
        install: None,
        update: None,
        uninstall: None,
        hooks: Vec::new(),
        ignore: None,
    };
    let err = from_decl(root, &source, &None, &decl).unwrap_err();
    assert!(
        matches!(err, MindError::MindToml { .. }),
        "a link outside a kind directory must be a schema error: {err}"
    );
}

#[test]
fn from_decl_rejects_escaping_link() {
    // spec: DSC-72
    let tmp = TmpDir::new();
    let root = tmp.path();
    let source = make_source_for(root);
    let decl = ItemDecl {
        kind: "rule".to_string(),
        name: "x".to_string(),
        path: "rules/x.md".to_string(),
        link: Some("../../.bashrc".to_string()),
        description: None,
        bin: None,
        build: None,
        install: None,
        update: None,
        uninstall: None,
        hooks: Vec::new(),
        ignore: None,
    };
    let err = from_decl(root, &source, &None, &decl).unwrap_err();
    assert!(
        matches!(err, MindError::MindToml { .. }),
        "an escaping link override must be a schema error: {err}"
    );
}

#[test]
fn from_decl_rejects_bin_or_build_on_non_tool() {
    // spec: TOOL-7
    let tmp = TmpDir::new();
    let root = tmp.path();
    write_file(&root.join("skills/x/SKILL.md"), "---\n---\n# x\n");
    let source = make_source_for(root);
    let decl = ItemDecl {
        kind: "skill".to_string(),
        name: "x".to_string(),
        path: "skills/x".to_string(),
        link: None,
        description: None,
        bin: Some("x".to_string()),
        build: None,
        install: None,
        update: None,
        uninstall: None,
        hooks: Vec::new(),
        ignore: None,
    };
    let err = from_decl(root, &source, &None, &decl).unwrap_err();
    assert!(
        matches!(err, MindError::MindToml { .. }),
        "bin on a non-tool must be a schema error: {err}"
    );
}

#[test]
fn discover_tools_glob_matches_the_directory() {
    // spec: TOOL-7
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/repo");
    write_file(&clone.join("pkgs/detect/tool/detect"), "#!/bin/sh\n");
    write_file(
        &clone.join("mind.toml"),
        "[discover]\ntools = { include = [\"pkgs/*/tool\"] }\n",
    );

    let paths = paths_for(base);
    let source = make_source_for(&clone);
    let mut items = Vec::new();
    scan_source(&paths, &source, &mut items).unwrap();
    let tool = items.iter().find(|i| i.name == "tool").unwrap();
    assert_eq!(tool.kind, ItemKind::Tool);
}

#[test]
fn empty_query_matches_all() {
    // spec: CLI-85
    let item = make_test_item("review", Some("Review the diff for bugs"));
    assert!(matches_query(&item, ""));
}

#[test]
fn matches_by_effective_name() {
    // spec: CLI-85
    let item = make_test_item("review", Some("Review the diff for bugs"));
    assert!(matches_query(&item, "review"));
}

#[test]
fn matches_by_description_when_name_does_not_contain_query() {
    // spec: CLI-85
    // "bugs" is only in the description, not the name
    let item = make_test_item("review", Some("Review the diff for bugs"));
    assert!(!item.effective_name().contains("bugs"));
    assert!(matches_query(&item, "bugs"));
}

#[test]
fn match_is_case_insensitive_on_name() {
    // spec: CLI-85
    let item = make_test_item("Review", None);
    assert!(matches_query(&item, "REVIEW"));
    assert!(matches_query(&item, "review"));
    assert!(matches_query(&item, "ReViEw"));
}

#[test]
fn match_is_case_insensitive_on_description() {
    // spec: CLI-85
    let item = make_test_item("x", Some("Implements a Spec with Tests"));
    assert!(matches_query(&item, "SPEC"));
    assert!(matches_query(&item, "spec"));
}

#[test]
fn no_match_when_query_absent_from_both_name_and_description() {
    // spec: CLI-85
    let item = make_test_item("review", Some("Review the diff for bugs"));
    assert!(!matches_query(&item, "python"));
    assert!(
        matches_query(&item, "diff"),
        "control: a word in the description matches"
    );
}

#[test]
fn no_match_when_description_is_none_and_name_does_not_match() {
    // spec: CLI-85
    let item = make_test_item("review", None);
    assert!(!matches_query(&item, "bugs"));
}

#[test]
fn empty_description_does_not_match_a_nonempty_query() {
    // spec: CLI-85
    // Some("") is distinct from None: an empty description string must not
    // spuriously match a non-empty query (it would if `contains` were
    // reasoned about backwards). The empty *query* still matches (all),
    // but a non-empty query against an empty description must not.
    let item = make_test_item("x", Some(""));
    assert!(matches_query(&item, ""));
    assert!(!matches_query(&item, "anything"));
}

#[test]
fn whitespace_query_matches_a_description_that_contains_whitespace() {
    // spec: CLI-85
    // A non-empty query is a raw substring; it is not trimmed. A query of a
    // single space matches a description containing a space but a name that
    // has none.
    let item = make_test_item("review", Some("Review the diff"));
    assert!(!item.effective_name().contains(' '));
    assert!(matches_query(&item, " "));
}

#[test]
fn substring_in_middle_of_word_matches() {
    // spec: CLI-85
    // Matching is substring, not word-boundary: a fragment inside a longer
    // word matches both in the name and in the description.
    let by_name = make_test_item("refactor", None);
    assert!(matches_query(&by_name, "factor"));
    let by_desc = make_test_item("x", Some("Performs refactoring"));
    assert!(matches_query(&by_desc, "factor"));
}

#[test]
fn prefix_is_used_in_effective_name_match() {
    // spec: CLI-85
    let mut item = make_test_item("review", None);
    item.prefix = Some("jk".to_string());
    // effective_name() is "jk:review"
    assert!(matches_query(&item, "jk:review"));
    assert!(matches_query(&item, "jk"));
    // "review" is a substring of "jk:review", so it also matches
    assert!(matches_query(&item, "review"));
}

// ---- DEP-4: `requires:` frontmatter field populated from scan ----------

#[test]
fn requires_field_parsed_from_skill_frontmatter() {
    // spec: DEP-4
    // A `requires:` key in SKILL.md is read as a whitespace-split Vec.
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/repo");
    write_file(
        &clone.join("skills/review/SKILL.md"),
        "---\ndescription: review\nrequires: skill:plan agent:test\n---\n# review\n",
    );

    let paths = paths_for(base);
    let source = make_source_for(&clone);
    let mut items = Vec::new();
    scan_source(&paths, &source, &mut items).unwrap();

    let skill = items.iter().find(|i| i.name == "review").unwrap();
    assert_eq!(
        skill.requires,
        vec!["skill:plan".to_string(), "agent:test".to_string()],
        "requires must be whitespace-split from the frontmatter scalar"
    );
}

#[test]
fn requires_field_absent_is_empty_vec() {
    // spec: DEP-4
    // When `requires:` is not present, the field is an empty Vec.
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/repo");
    write_file(
        &clone.join("skills/review/SKILL.md"),
        "---\ndescription: review\n---\n# review\n",
    );

    let paths = paths_for(base);
    let source = make_source_for(&clone);
    let mut items = Vec::new();
    scan_source(&paths, &source, &mut items).unwrap();

    let skill = items.iter().find(|i| i.name == "review").unwrap();
    assert!(
        skill.requires.is_empty(),
        "absent requires must yield empty Vec"
    );
}

#[test]
fn expand_field_parsed_and_split_from_frontmatter() {
    // spec: NS-57
    // An `expand:` key in SKILL.md is read as a whitespace-split Vec, the
    // same scalar form `requires:` uses; absent yields an empty Vec. A leading
    // `./` names the same file, and is dropped.
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/repo");
    write_file(
        &clone.join("skills/review/SKILL.md"),
        "---\ndescription: review\nexpand:  resources/pr.py   ./bin/run.sh \n---\n# review\n",
    );
    write_file(
        &clone.join("skills/plain/SKILL.md"),
        "---\ndescription: plain\n---\n# plain\n",
    );

    let paths = paths_for(base);
    let source = make_source_for(&clone);
    let mut items = Vec::new();
    scan_source(&paths, &source, &mut items).unwrap();

    let review = items.iter().find(|i| i.name == "review").unwrap();
    assert_eq!(
        review.expand,
        vec!["resources/pr.py".to_string(), "bin/run.sh".to_string()],
        "expand must be whitespace-split from the frontmatter scalar"
    );
    let plain = items.iter().find(|i| i.name == "plain").unwrap();
    assert!(
        plain.expand.is_empty(),
        "absent expand must yield empty Vec"
    );
}

#[test]
fn requires_field_parsed_from_agent_frontmatter() {
    // spec: DEP-4
    // `requires:` works on an agent file, not just skills.
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/repo");
    write_file(
        &clone.join("agents/dev.md"),
        "---\ndescription: dev\nrequires: rule:style\n---\n# dev\n",
    );

    let paths = paths_for(base);
    let source = make_source_for(&clone);
    let mut items = Vec::new();
    scan_source(&paths, &source, &mut items).unwrap();

    let agent = items.iter().find(|i| i.name == "dev").unwrap();
    assert_eq!(agent.requires, vec!["rule:style".to_string()],);
}

// ---- DSC-73: [[items]] path traversal guard ----------------------------

#[test]
fn from_decl_rejects_dotdot_path() {
    // spec: DSC-71 DSC-72 DSC-73
    // A [[items]] `path` with a `..` component must be rejected as MindToml
    // before root.join() can escape the clone. Without the guard,
    // root.join("../escape") silently resolves outside the clone.
    let tmp = TmpDir::new();
    let root = tmp.path();
    let source = make_source_for(root);
    let decl = crate::discovery::mindfile::ItemDecl {
        kind: "rule".to_string(),
        name: "evil".to_string(),
        path: "../escape".to_string(),
        link: None,
        description: None,
        bin: None,
        build: None,
        install: None,
        update: None,
        uninstall: None,
        hooks: Vec::new(),
        ignore: None,
    };
    let err = from_decl(root, &source, &None, &decl).unwrap_err();
    assert!(
        matches!(err, MindError::MindToml { .. }),
        "a dotdot path must be a schema error: {err}"
    );
}

#[test]
fn from_decl_rejects_absolute_path() {
    // spec: DSC-71 DSC-72 DSC-73
    // An absolute `path` (e.g. "/etc/passwd") is rejected as MindToml.
    // Rust's Path::join with an absolute operand discards `root` entirely,
    // so without this guard the install would copy from an arbitrary host path.
    let tmp = TmpDir::new();
    let root = tmp.path();
    let source = make_source_for(root);
    let decl = crate::discovery::mindfile::ItemDecl {
        kind: "rule".to_string(),
        name: "evil".to_string(),
        path: "/etc/passwd".to_string(),
        link: None,
        description: None,
        bin: None,
        build: None,
        install: None,
        update: None,
        uninstall: None,
        hooks: Vec::new(),
        ignore: None,
    };
    let err = from_decl(root, &source, &None, &decl).unwrap_err();
    assert!(
        matches!(err, MindError::MindToml { .. }),
        "an absolute path must be a schema error: {err}"
    );
}

#[test]
fn from_decl_accepts_subdir_path() {
    // spec: DSC-73
    // A path with in-bounds subdirectories is accepted; subdirectories are
    // legitimate (a source can organize items below the repo root).
    let tmp = TmpDir::new();
    let root = tmp.path();
    let source = make_source_for(root);
    let decl = crate::discovery::mindfile::ItemDecl {
        kind: "rule".to_string(),
        name: "style".to_string(),
        path: "sub/dir/style.md".to_string(),
        link: None,
        description: None,
        bin: None,
        build: None,
        install: None,
        update: None,
        uninstall: None,
        hooks: Vec::new(),
        ignore: None,
    };
    write_file(&root.join("sub/dir/style.md"), "# style\n");
    let item = from_decl(root, &source, &None, &decl)
        .unwrap()
        .expect("a well-formed declaration is not dropped");
    assert_eq!(item.name, "style");
    assert_eq!(item.path, root.join("sub/dir/style.md"));
}

// ---- DSC-53 (authoritative branch): [[items]] duplicate guard ----------

#[test]
fn authoritative_mind_toml_duplicate_items_is_duplicate_item_error() {
    // spec: DSC-53
    // Two [[items]] entries with the same kind+name in one mind.toml must
    // be a DuplicateItem error, enforcing the (source, kind, bare_name)
    // identity invariant in the authoritative branch.
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/repo");
    write_file(
        &clone.join("rules/style.md"),
        "---\ndescription: style\n---\n",
    );
    write_file(
        &clone.join("mind.toml"),
        concat!(
            "[[items]]\n",
            "kind = \"rule\"\n",
            "name = \"style\"\n",
            "path = \"rules/style.md\"\n",
            "[[items]]\n",
            "kind = \"rule\"\n",
            "name = \"style\"\n",
            "path = \"rules/style.md\"\n",
        ),
    );
    let paths = paths_for(base);
    let source = make_source_for(&clone);
    let mut items = Vec::new();
    let err = scan_source(&paths, &source, &mut items).unwrap_err();
    assert!(
        matches!(err, MindError::DuplicateItem { ref name, .. } if name == "style"),
        "duplicate [[items]] entries must be DuplicateItem: {err}"
    );
}

// ---- agent_harness_name tests (NS-40) ----

/// Build a minimal `CatalogItem` pointing at a given file for testing
/// `agent_harness_name()`.
fn agent_item(path: std::path::PathBuf, bare_name: &str) -> CatalogItem {
    CatalogItem {
        source: "src".to_string(),
        plugin: None,
        kind: ItemKind::Agent,
        name: bare_name.to_string(),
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

#[test]
fn agent_harness_name_reads_frontmatter_name() {
    // spec: NS-40 -- the harness name comes from the frontmatter `name:` field,
    // not the file stem.
    let dir = TmpDir::new();
    let p = dir.path().join("agents/coder.md");
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(&p, "---\nname: dev\ndescription: d\n---\n# dev\n").unwrap();
    let item = agent_item(p, "coder");
    // bare catalog name is "coder", but frontmatter says "dev".
    assert_eq!(item.agent_harness_name(), Some("dev".to_string()));
}

#[test]
fn agent_harness_name_falls_back_to_bare_name_when_frontmatter_absent() {
    // spec: NS-40 -- if there is no frontmatter name, fall back to the bare
    // catalog name (file stem).
    let dir = TmpDir::new();
    let p = dir.path().join("agents/coder.md");
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(&p, "---\ndescription: d\n---\n# coder\n").unwrap();
    let item = agent_item(p, "coder");
    assert_eq!(item.agent_harness_name(), Some("coder".to_string()));
}

#[test]
fn agent_harness_name_rejects_unsafe_frontmatter_name() {
    // spec: NS-40 -- a frontmatter `name:` that is not a safe path component
    // is ignored and the bare catalog name is used instead.
    let dir = TmpDir::new();
    let p = dir.path().join("agents/coder.md");
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(&p, "---\nname: ../evil\ndescription: d\n---\n# coder\n").unwrap();
    let item = agent_item(p, "coder");
    // unsafe name is rejected; falls back to catalog name.
    assert_eq!(item.agent_harness_name(), Some("coder".to_string()));
}

#[test]
fn agent_harness_name_falls_back_when_frontmatter_is_oversized() {
    // spec: DSC-91 NS-40 -- this read goes through the same size-capped
    // helper every other metadata read uses; an oversized frontmatter file
    // must not be read in full, and must be treated like an unreadable one:
    // fall back to the bare catalog name rather than error out (the method
    // returns `Option`, not `Result`). The file STARTS with a valid header
    // naming `other`, so an uncapped read would return `other`: only the
    // cap makes this fall back to the bare name.
    use std::io::Write as _;
    let dir = TmpDir::new();
    let p = dir.path().join("agents/coder.md");
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    let mut file = std::fs::File::create(&p).unwrap();
    file.write_all(b"---\nname: other\n---\n").unwrap();
    file.set_len(crate::limits::METADATA_SIZE_LIMIT + 1)
        .unwrap();
    drop(file);
    let item = agent_item(p, "coder");
    assert_eq!(item.agent_harness_name(), Some("coder".to_string()));
}

#[test]
fn agent_harness_name_returns_none_for_non_agents() {
    // spec: NS-40 -- only the Agent kind has a harness name.
    let dir = TmpDir::new();
    let p = dir.path().join("skills/review/SKILL.md");
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(&p, "---\nname: review\n---\n").unwrap();
    let mut item = agent_item(p, "review");
    item.kind = ItemKind::Skill;
    assert_eq!(item.agent_harness_name(), None);
}

#[test]
fn the_reserved_prefix_warning_is_owed_once_per_source() {
    // spec: DSC-112 -- the gate the scan consults before warning: true the
    // first time a source is seen in this process, false after, and
    // independent per source.
    let a = format!("local/test/dsc112-a-{}", std::process::id());
    let b = format!("local/test/dsc112-b-{}", std::process::id());
    assert!(first_reserved_warning(&a), "first sighting warns");
    assert!(!first_reserved_warning(&a), "a repeat sighting does not");
    assert!(first_reserved_warning(&b), "another source still warns");
    assert!(!first_reserved_warning(&b));
}

#[test]
fn only_a_reserved_prefix_consumes_the_reserved_warning() {
    // spec: DSC-112 -- the scan warns only when validate_prefix fails with
    // ReservedPrefix. An UnsafePrefix alias is a different problem the
    // warning's text does not describe, so it must not consume (or print)
    // the once-per-source warning.
    let tmp = TmpDir::new();
    let root = tmp.path();
    write_file(&root.join("rules/style.md"), "---\ndescription: d\n---\n");

    let mut unsafe_src = make_source_for(root);
    unsafe_src.name = format!("local/test/dsc112-unsafe-{}", std::process::id());
    unsafe_src.alias = Some("a:b".to_string());
    let mut out = Vec::new();
    scan_source_at(root, &unsafe_src, &mut out).unwrap();
    assert!(
        first_reserved_warning(&unsafe_src.name),
        "an unsafe (non-reserved) prefix must not fire the reserved-word warning"
    );

    let mut reserved_src = make_source_for(root);
    reserved_src.name = format!("local/test/dsc112-reserved-{}", std::process::id());
    reserved_src.alias = Some("workflow".to_string());
    let mut out = Vec::new();
    scan_source_at(root, &reserved_src, &mut out).unwrap();
    assert!(
        !first_reserved_warning(&reserved_src.name),
        "a reserved prefix must have fired the warning during the scan"
    );
}

#[cfg(unix)]
#[test]
fn workflow_glob_matches_only_regular_js_files() {
    // spec: DSC-114 -- a `[discover].workflows` glob drops a directory, a
    // non-.js file, and a symlink; only a regular .js file is a match.
    let tmp = TmpDir::new();
    let root = tmp.path();
    write_file(&root.join("workflows/ok.js"), "export const meta = {}\n");
    write_file(&root.join("workflows/README.md"), "# readme\n");
    write_file(&root.join("workflows/dir.js/inner.txt"), "x\n");
    std::os::unix::fs::symlink(root.join("workflows/ok.js"), root.join("workflows/link.js"))
        .unwrap();
    let matches = glob_paths(root, "workflows/*", ItemKind::Workflow).unwrap();
    let names: Vec<String> = matches.iter().map(|p| file_name(p)).collect();
    assert_eq!(names, vec!["ok.js".to_string()], "got {names:?}");
    // Other kinds are unaffected by the workflow filter.
    let md = glob_paths(root, "workflows/*", ItemKind::Rule).unwrap();
    assert!(md.len() > 1, "non-workflow globs keep matching: {md:?}");
}

#[cfg(unix)]
#[test]
fn item_link_skill_requires_a_regular_anchor() {
    // spec: DSC-115 -- an item link's SKILL.md must be a regular file, and
    // its directory a real directory, not links.
    let tmp = TmpDir::new();
    let root = tmp.path();
    write_file(
        &root.join("skills/good/SKILL.md"),
        "---\ndescription: g\n---\n",
    );
    write_file(
        &root.join("elsewhere/real.md"),
        "---\ndescription: SECRET\n---\n",
    );
    std::fs::create_dir_all(root.join("skills/linked")).unwrap();
    std::os::unix::fs::symlink(
        root.join("elsewhere/real.md"),
        root.join("skills/linked/SKILL.md"),
    )
    .unwrap();
    std::os::unix::fs::symlink(root.join("skills/good"), root.join("skills/dirlink")).unwrap();

    let scan = |item_path: &str| {
        let mut src = make_source_for(root);
        src.item_path = Some(item_path.to_string());
        let mut out = Vec::new();
        scan_source_at(root, &src, &mut out).map(|_| out)
    };
    let ok = scan("skills/good").unwrap();
    assert_eq!(ok.len(), 1, "the regular skill is still linkable");
    assert!(matches!(
        scan("skills/linked"),
        Err(MindError::LinkNotASkill { .. })
    ));
    assert!(matches!(
        scan("skills/dirlink"),
        Err(MindError::LinkNotASkill { .. })
    ));
}

#[cfg(unix)]
#[test]
fn a_tool_with_a_symlinked_anchor_is_not_offered() {
    // spec: DSC-115 -- TOOL.md is optional, but when present it must be a
    // regular non-symlink file: by convention scan and by glob.
    let tmp = TmpDir::new();
    let root = tmp.path();
    write_file(
        &root.join("elsewhere/real.md"),
        "---\ndescription: SECRET\n---\n",
    );
    write_file(&root.join("tools/bare/run.sh"), "#!/bin/sh\n");
    write_file(
        &root.join("tools/plain/TOOL.md"),
        "---\ndescription: p\n---\n",
    );
    write_file(&root.join("tools/linked/run.sh"), "#!/bin/sh\n");
    std::os::unix::fs::symlink(
        root.join("elsewhere/real.md"),
        root.join("tools/linked/TOOL.md"),
    )
    .unwrap();

    let names = |out: &Vec<CatalogItem>| {
        let mut v: Vec<String> = out.iter().map(|i| i.name.clone()).collect();
        v.sort();
        v
    };
    let src = make_source_for(root);
    let mut out = Vec::new();
    scan_source_at(root, &src, &mut out).unwrap();
    assert_eq!(names(&out), vec!["bare", "plain"], "convention scan");

    write_file(
        &root.join("mind.toml"),
        "[discover]\ntools = { include = [\"tools/*\"] }\n",
    );
    let mut out = Vec::new();
    scan_source_at(root, &src, &mut out).unwrap();
    assert_eq!(names(&out), vec!["bare", "plain"], "glob scan");
    assert!(
        out.iter()
            .all(|i| i.description.as_deref() != Some("SECRET"))
    );
}

#[test]
fn a_blank_workflow_description_and_when_to_use_are_none() {
    // spec: WF-63 -- an empty or whitespace-only meta string is no value.
    let tmp = TmpDir::new();
    let root = tmp.path();
    write_file(
        &root.join("workflows/blank.js"),
        "export const meta = { name: 'blank', description: '   ', whenToUse: '' }\n",
    );
    write_file(
        &root.join("workflows/full.js"),
        "export const meta = { name: 'full', description: 'd', whenToUse: 'w' }\n",
    );
    let src = make_source_for(root);
    let mut out = Vec::new();
    scan_source_at(root, &src, &mut out).unwrap();
    let blank = out.iter().find(|i| i.name == "blank").unwrap();
    assert_eq!(blank.description, None);
    assert_eq!(blank.when_to_use, None);
    let full = out.iter().find(|i| i.name == "full").unwrap();
    assert_eq!(full.description.as_deref(), Some("d"));
    assert_eq!(full.when_to_use.as_deref(), Some("w"));
}

/// An `ItemDecl` with only kind, name, path, and link set.
fn bare_decl(kind: &str, name: &str, path: &str, link: Option<&str>) -> ItemDecl {
    ItemDecl {
        kind: kind.to_string(),
        name: name.to_string(),
        path: path.to_string(),
        link: link.map(str::to_string),
        description: None,
        bin: None,
        build: None,
        install: None,
        update: None,
        uninstall: None,
        hooks: Vec::new(),
        ignore: None,
    }
}

#[test]
fn from_decl_link_refusal_names_the_workflow_only_rule() {
    // spec: WF-8 DSC-97 -- a non-workflow linking into `workflows/` is
    // refused, and the message states the own-kind-only rule for both
    // invocable directories.
    let tmp = TmpDir::new();
    let root = tmp.path();
    write_file(&root.join("rules/style.md"), "---\ndescription: d\n---\n");
    let source = make_source_for(root);
    let decl = bare_decl(
        "rule",
        "style",
        "rules/style.md",
        Some("workflows/deploy.js"),
    );
    match from_decl(root, &source, &None, &decl) {
        Err(MindError::MindToml { msg, .. }) => {
            assert!(
                msg.contains("only a workflow into 'workflows/'"),
                "the message must state the workflow-only rule: {msg}"
            );
            assert!(
                msg.contains("'commands/', 'workflows/', or 'tools/'"),
                "the message must list every kind directory: {msg}"
            );
        }
        other => panic!("expected a MindToml schema error, got: {other:?}"),
    }
}

#[cfg(unix)]
#[test]
fn from_decl_drops_a_declared_fifo_without_opening_it() {
    // spec: DSC-108 -- a fifo at a declared workflow path would block the
    // first read forever; the scan classifies it no-follow and drops it
    // without opening it.
    let tmp = TmpDir::new();
    let root = tmp.path().to_path_buf();
    std::fs::create_dir_all(root.join("workflows")).unwrap();
    let fifo = root.join("workflows/pipe.js");
    let made = std::process::Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .is_ok_and(|s| s.success());
    if !made {
        // No `mkfifo` on this host: nothing to exercise.
        return;
    }
    let source = make_source_for(&root);
    let decl = bare_decl("workflow", "pipe", "workflows/pipe.js", None);
    let (tx, rx) = std::sync::mpsc::channel();
    let thread_root = root.clone();
    std::thread::spawn(move || {
        let r = from_decl(&thread_root, &source, &None, &decl).map(|o| o.is_none());
        let _ = tx.send(r);
    });
    let got = rx
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("from_decl must not hang on a fifo");
    assert!(
        matches!(got, Ok(true)),
        "a declared fifo must be dropped (Ok(None)): {got:?}"
    );
    // Unblock a leaked reader, should one exist, before the dir is removed.
    let _ = std::fs::remove_file(&fifo);
}

#[cfg(unix)]
#[test]
fn discover_match_path_keeps_the_non_canonical_root() {
    // spec: DSC-81 -- the glob runs under the canonical root, but the item
    // carries its path under the root the scan was given, as every other
    // scan path does, so a symlinked root does not leak its resolved form.
    let tmp = TmpDir::new();
    let real = tmp.path().join("real");
    write_file(
        &real.join("agents/coder.md"),
        "---\ndescription: coder\n---\n",
    );
    write_file(
        &real.join("skills/review/SKILL.md"),
        "---\ndescription: review\n---\n",
    );
    write_file(
        &real.join("mind.toml"),
        "[discover]\nagents = { include = [\"agents/*.md\"] }\n\
             skills = { include = [\"skills/*/SKILL.md\"] }\n",
    );
    let link = tmp.path().join("link");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let source = make_source_for(&link);
    let mut items = Vec::new();
    scan_source_at(&link, &source, &mut items).unwrap();
    assert_eq!(items.len(), 2, "both matches are offered: {items:?}");
    for it in &items {
        assert!(
            it.path.starts_with(&link),
            "the item path must be under the non-canonical root {}: {}",
            link.display(),
            it.path.display()
        );
    }
}

#[cfg(unix)]
#[test]
fn item_link_path_keeps_the_non_canonical_root() {
    // spec: LNK-7 DSC-81 -- the confinement check runs on the canonical
    // target, but the item carries its path under the clone root.
    let tmp = TmpDir::new();
    let real = tmp.path().join("real");
    write_file(
        &real.join("skills/review/SKILL.md"),
        "---\ndescription: review\n---\n",
    );
    let link = tmp.path().join("link");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let mut source = make_source_for(&link);
    source.item_path = Some("skills/review".to_string());
    let mut items = Vec::new();
    scan_source_at(&link, &source, &mut items).unwrap();
    assert_eq!(items.len(), 1, "the linked skill is offered: {items:?}");
    assert_eq!(items[0].path, link.join("skills/review"));
}

// ---- DSC-81: [discover] glob confinement --------------------------------

#[test]
fn glob_paths_rejects_absolute_pattern() {
    // spec: DSC-81 -- an absolute pattern in [discover] must be rejected at
    // parse time, before any filesystem access.
    let tmp = TmpDir::new();
    let root = tmp.path();
    let err = glob_paths(root, "/etc/passwd", ItemKind::Agent).unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("absolute"),
        "error must mention 'absolute': {msg}"
    );
}

#[test]
fn glob_paths_rejects_parent_dir_in_pattern() {
    // spec: DSC-81 -- a `..` component in the pattern must be rejected before
    // any filesystem access, preventing escape from the clone root.
    let tmp = TmpDir::new();
    let root = tmp.path();
    let err = glob_paths(root, "../outside/*.md", ItemKind::Agent).unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains(".."), "error must mention '..': {msg}");
}

#[cfg(unix)]
#[test]
fn glob_paths_recursive_pattern_does_not_descend_a_symlinked_dir() {
    // spec: DSC-124
    let tmp = TmpDir::new();
    let root = tmp.path();
    write_file(&root.join("pkgs/a/SKILL.md"), "---\ndescription: a\n---\n");
    // Two self-links branch a following walk 2^40 ways.
    std::os::unix::fs::symlink(".", root.join("pkgs/loop")).unwrap();
    std::os::unix::fs::symlink(".", root.join("pkgs/loop2")).unwrap();
    let matches = glob_paths(root, "pkgs/**/SKILL.md", ItemKind::Skill).unwrap();
    assert_eq!(matches.len(), 1, "one real skill: {matches:?}");
}

#[test]
fn glob_paths_accepts_normal_relative_pattern() {
    // spec: DSC-81 -- a normal relative glob must be accepted and match files
    // within the root.
    let tmp = TmpDir::new();
    let root = tmp.path();
    write_file(
        &root.join("agents/coder.md"),
        "---\ndescription: coder\n---\n",
    );
    let matches = glob_paths(root, "agents/*.md", ItemKind::Agent).unwrap();
    assert_eq!(matches.len(), 1, "should find one match: {matches:?}");
    assert!(
        matches[0].ends_with("coder.md"),
        "matched the wrong file: {matches:?}"
    );
}

#[test]
fn glob_paths_skill_rejects_hostile_parent_dir_name() {
    // spec: DSC-83 -- for skill globs the safe-component check must be applied
    // to the parent directory name (the bare skill name), not the SKILL.md
    // stem. A skill directory whose name contains a path separator is rejected.
    let tmp = TmpDir::new();
    let root = tmp.path();
    // A backslash in a directory name is valid on Linux but rejected by
    // is_safe_item_name, so it exercises the check on the right name.
    write_file(
        &root.join("packages").join("evil\\skill").join("SKILL.md"),
        "---\ndescription: hostile\n---\n",
    );
    let err = glob_paths(root, "packages/*/SKILL.md", ItemKind::Skill).unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("unsafe"),
        "error must mention 'unsafe' for hostile parent dir name: {msg}"
    );
}

#[test]
fn glob_paths_skill_accepts_normal_parent_dir_name() {
    // spec: DSC-83 -- a skill whose parent directory has a safe name is accepted.
    let tmp = TmpDir::new();
    let root = tmp.path();
    write_file(
        &root.join("packages/good-skill/SKILL.md"),
        "---\ndescription: fine\n---\n",
    );
    let matches = glob_paths(root, "packages/*/SKILL.md", ItemKind::Skill).unwrap();
    assert_eq!(matches.len(), 1, "should find one match: {matches:?}");
    assert!(
        matches[0].ends_with("SKILL.md"),
        "matched the wrong file: {matches:?}"
    );
}

#[test]
fn overlapping_add_roots_same_canonical_item_dedupes_instead_of_erroring() {
    // spec: DSC-87 -- two --add-root roots surfacing the same on-disk skill
    // (e.g. `--add-root . --add-root skills`, where the "." pass finds it via
    // the skills/ container and the "skills" pass finds it via the flat-skills
    // scan) must de-duplicate to a single catalog entry rather than raising
    // DuplicateItem. An authoritative mind.toml (declaring an unrelated item)
    // keeps the base layer from also picking up skills/foo via convention.
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/repo");
    write_file(
        &clone.join("skills/foo/SKILL.md"),
        "---\ndescription: foo\n---\n# foo\n",
    );
    write_file(
        &clone.join("guidelines/style.md"),
        "---\ndescription: style\n---\n# style\n",
    );
    // Authoritative mind.toml: declares one unrelated item so the base layer
    // does not itself discover skills/foo via convention scanning.
    write_file(
        &clone.join("mind.toml"),
        concat!(
            "[[items]]\n",
            "kind = \"rule\"\n",
            "name = \"style\"\n",
            "path = \"guidelines/style.md\"\n",
        ),
    );

    let paths = paths_for(base);
    let mut source = make_source_for(&clone);
    source.add_roots = Some(vec![".".to_string(), "skills".to_string()]);

    let mut items = Vec::new();
    scan_source(&paths, &source, &mut items).unwrap();

    let foos: Vec<_> = items
        .iter()
        .filter(|i| i.kind == ItemKind::Skill && i.name == "foo")
        .collect();
    assert_eq!(
        foos.len(),
        1,
        "overlapping add-roots surfacing the same on-disk item must dedupe to one entry: {items:?}"
    );
}

#[test]
fn add_roots_same_path_different_kind_surfaces_both_items() {
    // spec: DSC-89 -- a single on-disk path can contribute up to one item PER
    // KIND. `tools/foo/` needs no anchor file (DSC-13), so a tools directory
    // that also carries a `SKILL.md` is both a valid Tool and a valid Skill.
    // With `--add-root . --add-root tools`, the "." root's tools/ pass finds
    // it as a Tool and the "tools" root's flat-skills pass finds the SAME
    // directory as a Skill: two DIFFERENT kinds at the same path, so the
    // DSC-87 same-path dedup must NOT collapse them into one -- both must
    // survive. (Pre-DSC-89, keying the dedup on path alone silently dropped
    // whichever kind's scan pass ran second.)
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/repo");
    write_file(
        &clone.join("tools/foo/SKILL.md"),
        "---\ndescription: foo\n---\n# foo\n",
    );
    write_file(
        &clone.join("guidelines/style.md"),
        "---\ndescription: style\n---\n# style\n",
    );
    // Authoritative mind.toml (an unrelated declared item) so the base layer
    // does not itself discover tools/foo via ordinary convention scanning;
    // it is reachable only through the two add-roots passes.
    write_file(
        &clone.join("mind.toml"),
        concat!(
            "[[items]]\n",
            "kind = \"rule\"\n",
            "name = \"style\"\n",
            "path = \"guidelines/style.md\"\n",
        ),
    );

    let paths = paths_for(base);
    let mut source = make_source_for(&clone);
    source.add_roots = Some(vec![".".to_string(), "tools".to_string()]);

    let mut items = Vec::new();
    scan_source(&paths, &source, &mut items).unwrap();

    let foo_tool = items
        .iter()
        .any(|i| i.kind == ItemKind::Tool && i.name == "foo");
    let foo_skill = items
        .iter()
        .any(|i| i.kind == ItemKind::Skill && i.name == "foo");
    assert!(
        foo_tool,
        "the tools/ pass must still surface foo as a Tool: {items:?}"
    );
    assert!(
        foo_skill,
        "the flat-skills pass over the `tools` add-root must still surface \
             foo as a Skill, alongside the Tool at the same path: {items:?}"
    );
}

#[test]
fn distinct_path_name_collision_between_add_root_items_still_errors() {
    // spec: DSC-85 -- a same-(kind, effective-name) collision between two
    // add-root items at DISTINCT on-disk paths remains a DuplicateItem error;
    // only a same-canonical-path overlap (DSC-87) de-duplicates.
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/repo");
    // Two distinct on-disk skill directories that both resolve to the bare
    // name "foo": one flat at the repo root, one flat under "nested".
    write_file(
        &clone.join("foo/SKILL.md"),
        "---\ndescription: foo at root\n---\n# foo\n",
    );
    write_file(
        &clone.join("nested/foo/SKILL.md"),
        "---\ndescription: foo nested\n---\n# foo\n",
    );
    write_file(
        &clone.join("guidelines/style.md"),
        "---\ndescription: style\n---\n# style\n",
    );
    write_file(
        &clone.join("mind.toml"),
        concat!(
            "[[items]]\n",
            "kind = \"rule\"\n",
            "name = \"style\"\n",
            "path = \"guidelines/style.md\"\n",
        ),
    );

    let paths = paths_for(base);
    let mut source = make_source_for(&clone);
    source.add_roots = Some(vec![".".to_string(), "nested".to_string()]);

    let mut items = Vec::new();
    let err = scan_source(&paths, &source, &mut items).unwrap_err();
    assert!(
        matches!(err, MindError::DuplicateItem { .. }),
        "a distinct-path name collision must still error as DuplicateItem: {err}"
    );
}

#[test]
fn overlapping_add_roots_dedup_keeps_first_occurrence_with_correct_metadata() {
    // spec: DSC-87 -- the same-path overlap dedup must not just drop down to
    // one entry; the surviving entry must be the genuine item (right kind,
    // bare name, on-disk path, and frontmatter-derived description), not a
    // corrupted or empty stand-in produced by the dedup bookkeeping.
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/repo");
    write_file(
        &clone.join("skills/foo/SKILL.md"),
        "---\ndescription: the real foo\n---\n# foo\n",
    );
    write_file(
        &clone.join("guidelines/style.md"),
        "---\ndescription: style\n---\n# style\n",
    );
    write_file(
        &clone.join("mind.toml"),
        concat!(
            "[[items]]\n",
            "kind = \"rule\"\n",
            "name = \"style\"\n",
            "path = \"guidelines/style.md\"\n",
        ),
    );

    let paths = paths_for(base);
    let mut source = make_source_for(&clone);
    // "." finds skills/foo via the skills/ container pass; "skills" finds the
    // same directory via the flat-skills pass. First occurrence (from ".")
    // must be the one kept.
    source.add_roots = Some(vec![".".to_string(), "skills".to_string()]);

    let mut items = Vec::new();
    scan_source(&paths, &source, &mut items).unwrap();

    let foos: Vec<_> = items
        .iter()
        .filter(|i| i.kind == ItemKind::Skill && i.name == "foo")
        .collect();
    assert_eq!(
        foos.len(),
        1,
        "expected exactly one deduped item: {items:?}"
    );
    let kept = foos[0];
    assert_eq!(kept.kind, ItemKind::Skill);
    assert_eq!(kept.name, "foo");
    let canon_kept = kept.path.canonicalize().unwrap();
    let canon_expected = clone.join("skills/foo").canonicalize().unwrap();
    assert_eq!(
        canon_kept, canon_expected,
        "the kept item's on-disk path must be the real skills/foo directory: {kept:?}"
    );
    assert_eq!(
        kept.description.as_deref(),
        Some("the real foo"),
        "the kept item must carry the real item's frontmatter description, not a \
             corrupted/empty stand-in: {kept:?}"
    );
}

#[test]
fn three_add_roots_overlapping_same_canonical_path_dedup_to_one() {
    // spec: DSC-87 -- the dedup must hold for more than two overlapping
    // add-roots: three different roots that all resolve to the same on-disk
    // skill directory still collapse to a single catalog entry rather than
    // erroring on the third occurrence.
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/repo");
    write_file(
        &clone.join("skills/foo/SKILL.md"),
        "---\ndescription: foo\n---\n# foo\n",
    );
    write_file(
        &clone.join("guidelines/style.md"),
        "---\ndescription: style\n---\n# style\n",
    );
    write_file(
        &clone.join("mind.toml"),
        concat!(
            "[[items]]\n",
            "kind = \"rule\"\n",
            "name = \"style\"\n",
            "path = \"guidelines/style.md\"\n",
        ),
    );

    let paths = paths_for(base);
    let mut source = make_source_for(&clone);
    // "." -> skills/ container pass finds skills/foo.
    // "skills" -> flat pass finds skills/foo directly.
    // "./skills" -> a lexically distinct root string that canonicalizes to
    // the very same directory as "skills", found again via the flat pass.
    source.add_roots = Some(vec![
        ".".to_string(),
        "skills".to_string(),
        "./skills".to_string(),
    ]);

    let mut items = Vec::new();
    scan_source(&paths, &source, &mut items).unwrap();

    let foos: Vec<_> = items
        .iter()
        .filter(|i| i.kind == ItemKind::Skill && i.name == "foo")
        .collect();
    assert_eq!(
        foos.len(),
        1,
        "three add-roots overlapping on the same canonical path must dedupe to \
             exactly one entry: {items:?}"
    );
}

#[test]
fn symlinked_add_root_resolving_to_same_canonical_path_dedups() {
    // spec: DSC-87 -- two add-roots that reach the same on-disk item through
    // a symlink (rather than through a different scan mechanism, as in the
    // container-vs-flat case above) must still dedupe by canonical path.
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/repo");
    write_file(
        &clone.join("skills/foo/SKILL.md"),
        "---\ndescription: foo\n---\n# foo\n",
    );
    write_file(
        &clone.join("guidelines/style.md"),
        "---\ndescription: style\n---\n# style\n",
    );
    write_file(
        &clone.join("mind.toml"),
        concat!(
            "[[items]]\n",
            "kind = \"rule\"\n",
            "name = \"style\"\n",
            "path = \"guidelines/style.md\"\n",
        ),
    );
    // "mirror" is a symlink to "skills", so `mirror/foo` and `skills/foo`
    // are the same file on disk once canonicalized.
    std::os::unix::fs::symlink(clone.join("skills"), clone.join("mirror")).unwrap();

    let paths = paths_for(base);
    let mut source = make_source_for(&clone);
    source.add_roots = Some(vec!["skills".to_string(), "mirror".to_string()]);

    let mut items = Vec::new();
    scan_source(&paths, &source, &mut items).unwrap();

    let foos: Vec<_> = items
        .iter()
        .filter(|i| i.kind == ItemKind::Skill && i.name == "foo")
        .collect();
    assert_eq!(
        foos.len(),
        1,
        "a symlinked add-root resolving to the same canonical path as another \
             add-root must dedupe to one entry, not error or double-count: {items:?}"
    );
}

#[test]
fn add_root_item_colliding_with_authoritative_declared_item_at_distinct_path_errors() {
    // spec: DSC-85 -- an add-root item that collides on (kind, effective name)
    // with an item the AUTHORITATIVE mind.toml `[[items]]` layer declared (not
    // just a base convention-scanned item) at a genuinely distinct on-disk path
    // must still be a DuplicateItem error; only a same-canonical-path overlap
    // among add-root items themselves (DSC-87) de-duplicates.
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/repo");
    // Authoritative declaration: skill "foo" at declared/foo.
    write_file(
        &clone.join("declared/foo/SKILL.md"),
        "---\ndescription: declared foo\n---\n# foo\n",
    );
    write_file(
        &clone.join("mind.toml"),
        concat!(
            "[[items]]\n",
            "kind = \"skill\"\n",
            "name = \"foo\"\n",
            "path = \"declared/foo\"\n",
        ),
    );
    // Add-root item: a DISTINCT on-disk skill directory that also bares the
    // name "foo" via the skills/ container convention.
    write_file(
        &clone.join("extra/skills/foo/SKILL.md"),
        "---\ndescription: extra foo\n---\n# foo\n",
    );

    let paths = paths_for(base);
    let mut source = make_source_for(&clone);
    source.add_roots = Some(vec!["extra".to_string()]);

    let mut items = Vec::new();
    let err = scan_source(&paths, &source, &mut items).unwrap_err();
    assert!(
        matches!(err, MindError::DuplicateItem { ref name, .. } if name == "foo"),
        "an add-root item colliding by name with an authoritative [[items]] \
             declaration at a distinct path must still error as DuplicateItem: {err}"
    );
}

#[test]
fn missing_convention_directories_yield_no_items_not_an_error() {
    // spec: DSC-13
    // A repo with none of the convention directories (no `skills/`, `agents/`,
    // `rules/`, or `tools/`) scans without error and produces an empty catalog.
    // Each missing kind directory is silently treated as empty.
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/repo");
    // Create the repo root with no convention subdirectories.
    std::fs::create_dir_all(&clone).unwrap();
    write_file(&clone.join("README.md"), "# empty repo\n");

    let paths = paths_for(base);
    let source = make_source_for(&clone);
    let mut items = Vec::new();
    let result = scan_source(&paths, &source, &mut items);
    assert!(
        result.is_ok(),
        "scan_source must not error when convention directories are absent (DSC-13): {result:?}"
    );
    assert!(
        items.is_empty(),
        "no items must be discovered when convention directories are absent (DSC-13): {items:?}"
    );
}

#[test]
fn missing_individual_convention_directories_yield_no_items_for_that_kind() {
    // spec: DSC-13
    // Only a subset of the convention directories is present; the missing ones
    // each yield no items (not an error) and the present ones are scanned normally.
    let tmp = TmpDir::new();
    let base = tmp.path();
    let clone = base.join("sources/local/test/repo");

    // Only `agents/` exists; `skills/`, `rules/`, and `tools/` are absent.
    write_file(
        &clone.join("agents/helper.md"),
        "---\ndescription: helper\n---\n# helper\n",
    );

    let paths = paths_for(base);
    let source = make_source_for(&clone);
    let mut items = Vec::new();
    let result = scan_source(&paths, &source, &mut items);
    assert!(
        result.is_ok(),
        "scan_source must not error when only some convention directories exist (DSC-13): {result:?}"
    );
    let kinds: Vec<_> = items.iter().map(|i| i.kind).collect();
    assert_eq!(
        kinds,
        vec![ItemKind::Agent],
        "only the agent from the present agents/ dir must be discovered; \
             missing skill/rule/tool dirs must not cause an error (DSC-13): {items:?}"
    );
}
