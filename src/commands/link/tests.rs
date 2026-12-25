#![cfg(test)]

use super::*;
use crate::commands::learn::{exact_index, learn_pattern_targets};
use crate::commands::test_support::*;
use crate::discovery::catalog::CatalogItem;
use crate::install;
use crate::paths::Paths;
use crate::source::Pin;

/// Which `requires` entries a single-item link instance drops, and which
/// it keeps so install still reports their specific DEP-7 cause.
// spec: LNK-18
#[test]
fn link_drops_only_the_entries_a_single_item_catalog_cannot_satisfy() {
    let item = link_skill("review", vec![]);
    // Unsatisfiable: well-formed, intra-source, names another item.
    assert!(!requires_resolves_alone("agent:dev", &item));
    assert!(!requires_resolves_alone("dev", &item));
    // The item's own name resolves (a self-require, DEP-5).
    assert!(requires_resolves_alone("review", &item));
    assert!(requires_resolves_alone("skill:review", &item));
    // Its own name under the WRONG kind is still a miss.
    assert!(!requires_resolves_alone("agent:review", &item));
    // Kept, so install raises the specific DEP-7 cause instead of a warning:
    // a source-qualified entry (CrossSource) and a malformed one (InvalidRef).
    assert!(requires_resolves_alone("owner/repo#agent:dev", &item));
    assert!(requires_resolves_alone("skill:", &item));
}

/// An item name carrying glob metacharacters cannot turn the remedy mind
/// prints into a pattern that matches some OTHER item, and the pattern it
/// prints is driven through the whole selection path, not just composed.
// spec: LNK-18 CLI-236
#[test]
fn link_remedy_escapes_glob_metacharacters_in_an_item_name() {
    let remedy = link_meld_remedy(
        "local/t/repo#skills/pdf[x]",
        "/tmp/repo",
        "pdf[x]",
        ItemKind::Skill,
        None,
    );
    assert!(
        !remedy.contains("--learn 'pdf[x]'") && !remedy.contains("--learn 'skill:pdf[x]'"),
        "the raw name would be read as a glob: {remedy}"
    );
    // And it must drop the link instance first, or the meld it suggests
    // collides with the skill the link already installed.
    //
    // spec: CLI-28 -- the IDENTITY is glob-escaped for the same reason the
    // pattern is: `unmeld`'s selector is glob-aware, and a link identity
    // embeds the skill's repo path (LNK-4), so the raw
    // `local/t/repo#skills/pdf[x]` compiles as a pattern that matches no
    // source and stops the remedy at its first command.
    let escaped_id = glob::Pattern::escape("local/t/repo#skills/pdf[x]");
    assert!(
        remedy.starts_with(&format!("mind unmeld '{escaped_id}' --yes && mind meld ")),
        "the remedy must unmeld the link instance first, by an escaped selector: {remedy}"
    );
    assert!(
        crate::resolve::source_matches_glob("local/t/repo#skills/pdf[x]", &escaped_id),
        "the escaped selector must still resolve to the instance it names"
    );
    assert!(
        !crate::resolve::source_matches_glob(
            "local/t/repo#skills/pdf[x]",
            "local/t/repo#skills/pdf[x]"
        ),
        "the unescaped selector really does fail to match, which is why it is escaped"
    );
    // Both halves carry --yes, or a non-TTY paste unmelds and installs
    // nothing while still exiting 0.
    assert_eq!(
        remedy.matches("--yes").count(),
        2,
        "both halves of the remedy must be non-interactive: {remedy}"
    );
    // The escaped pattern the remedy emits still selects the literal name,
    // and only it: the raw name would have selected `pdfx` instead. And the
    // selection it produces is resolved by identity, so the metacharacters
    // are not read as a glob a second time on the way in.
    let items = vec![
        catalog_skill("pdf[x]", "s", None),
        catalog_skill("pdfx", "s", None),
        // An agent of the same name: a bare (kind-less) pattern would drag
        // it into the install alongside the skill (L1).
        CatalogItem {
            kind: ItemKind::Agent,
            ..catalog_skill("pdf[x]", "s", None)
        },
    ];
    let escaped = format!("skill:{}", glob::Pattern::escape("pdf[x]"));
    assert!(
        remedy.contains(&format!("--learn '{escaped}'")),
        "the remedy must carry the kind-qualified, escaped pattern: {remedy}"
    );
    let matched = learn_pattern_targets(&items, "s", &escaped).unwrap();
    assert_eq!(matched, vec![target("s", "skill:pdf[x]")]);
    assert_eq!(
        exact_index(&items, &matched[0]),
        Some(0),
        "the remedy's own selection must resolve to the linked skill"
    );
    // Without the `skill:` qualifier the same pattern also drags in the
    // same-named agent, which is prompt content the user never asked for.
    assert_eq!(
        learn_pattern_targets(&items, "s", &glob::Pattern::escape("pdf[x]"))
            .unwrap()
            .len(),
        2,
        "the kind qualifier is what keeps the agent out"
    );
    // And the unescaped name really would have selected the other item.
    assert_eq!(
        learn_pattern_targets(&items, "s", "skill:pdf[x]").unwrap(),
        vec![target("s", "skill:pdfx")],
        "the unescaped name really would have selected the other item"
    );
}

/// The two remedy forms differ only by `--add-root .`, which is what makes
/// the meld half work for a repo whose inventory does not offer the linked
/// skill (the case item links exist for). Without it that half fails AFTER
/// the unmeld half already ran.
// spec: LNK-18 DSC-84
#[test]
fn link_remedy_adds_a_scan_root_when_a_plain_meld_would_not_reach_the_skill() {
    let plain = link_meld_remedy(
        "local/t/repo#skills/review",
        "/tmp/repo",
        "review",
        ItemKind::Skill,
        None,
    );
    let rooted = link_meld_remedy(
        "local/t/repo#skills/review",
        "/tmp/repo",
        "review",
        ItemKind::Skill,
        Some(&link_add_root("skills/review", ItemKind::Skill)),
    );
    assert_eq!(
        plain,
        "mind unmeld 'local/t/repo#skills/review' --yes && \
             mind meld '/tmp/repo' --learn 'skill:review' --yes"
    );
    assert_eq!(
        rooted,
        "mind unmeld 'local/t/repo#skills/review' --yes && \
             mind meld '/tmp/repo' --add-root '.' --learn 'skill:review' --yes"
    );
}

/// The `--add-root` value is derived from the linked path, because an added
/// root is convention-scanned only one level deep: a fixed `.` reaches a
/// skill at `<repo-root>/skills/<name>` and nothing deeper, so the meld half
/// of the remedy would fail after the unmeld half had already run.
// spec: LNK-18 DSC-84
#[test]
fn link_add_root_names_the_directory_the_scan_must_start_from() {
    // The containered layout at the repo root: the whole clone.
    assert_eq!(link_add_root("skills/review", ItemKind::Skill), ".");
    // A flat skill at the repo root: also the whole clone.
    assert_eq!(link_add_root("review", ItemKind::Skill), ".");
    // Containered, but nested: the parent of the `skills/` container, not
    // the container itself (which would make the skill a grandchild).
    assert_eq!(
        link_add_root("vendor/pkg/skills/review", ItemKind::Skill),
        "vendor/pkg"
    );
    // Flat, but nested: the skill's own parent.
    assert_eq!(link_add_root("vendor/review", ItemKind::Skill), "vendor");
    // A directory that merely ends in something skills-like is not the
    // container, so it is treated as the flat parent.
    assert_eq!(
        link_add_root("my-skills/review", ItemKind::Skill),
        "my-skills"
    );
}

// ----- LNK-18: the reachability probe behind the two remedy forms -----

/// A scratch clone directory plus the linked-source record that points into
/// it, wired so `clone_dir` resolves to the directory itself (a local
/// source at its default pin is read live from `url`, CLI-27).
fn link_source_at(dir: &std::path::Path, item_path: &str) -> crate::source::Source {
    crate::source::Source {
        name: format!("local/test/repo#{item_path}"),
        url: dir.to_string_lossy().into_owned(),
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
        item_path: Some(item_path.to_string()),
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

fn write_file_at(path: &std::path::Path, contents: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, contents).unwrap();
}

/// The whole point of deciding reachability BY PATH: a repo whose
/// authoritative inventory declares a DIFFERENT skill under the SAME bare
/// name as the linked one must answer "not reachable", so the remedy adds a
/// scan root instead of quietly melding the decoy.
// spec: LNK-18 DSC-84
#[test]
fn plain_meld_reaches_link_answers_by_path_not_by_bare_name() {
    let dir = scratch("lnk18-bypath");
    let paths = Paths::new(dir.join("mind"), dir.join("claude"));
    write_file_at(
        &dir.join("skills/review/SKILL.md"),
        "---\ndescription: the linked one\n---\n# review\n",
    );
    write_file_at(
        &dir.join("vendor/review/SKILL.md"),
        "---\ndescription: a decoy of the same bare name\n---\n# review\n",
    );
    // Authoritative: convention discovery is off and the only `review` the
    // whole-repo scan offers is the one at `vendor/review`.
    write_file_at(
        &dir.join("mind.toml"),
        "[[items]]\nkind = \"skill\"\nname = \"review\"\npath = \"vendor/review\"\n",
    );
    let source = link_source_at(&dir, "skills/review");
    assert!(
        !plain_meld_reaches_link(&paths, &source, ItemKind::Skill),
        "a same-named skill at a DIFFERENT path must not count as reachable, \
             or the remedy would install the decoy"
    );

    // Drop the authoritative inventory and the ordinary convention scan
    // finds the skill at the very path the link points at.
    std::fs::remove_file(dir.join("mind.toml")).unwrap();
    assert!(
        plain_meld_reaches_link(&paths, &source, ItemKind::Skill),
        "a plain convention layout really is reachable, so the plain remedy \
             form must still be chosen for it"
    );

    // A source that is not a link instance at all short-circuits to true
    // (there is nothing to reconcile, so no remedy is ever composed).
    let ordinary = crate::source::Source {
        item_path: None,
        item_kind: None,
        curated_by: None,
        ..source.clone()
    };
    assert!(plain_meld_reaches_link(&paths, &ordinary, ItemKind::Skill));
    let _ = std::fs::remove_dir_all(&dir);
}

/// The probe is a hint, not a gate: any error from the whole-clone scan
/// answers "not reachable" rather than propagating, so a link install never
/// fails because of a repo-wide scan problem it does not care about.
// spec: LNK-18
#[test]
fn plain_meld_reaches_link_treats_a_failed_scan_as_not_reachable() {
    let dir = scratch("lnk18-scanfail");
    let paths = Paths::new(dir.join("mind"), dir.join("claude"));
    // The clone is gone: `scan_source_at` reports `LinkedSourceGone`
    // (CLI-212). The probe must swallow it and answer "not reachable",
    // which selects the `--add-root` form -- the form that also works on a
    // repo a plain meld would have discovered anyway (DSC-85).
    let missing = dir.join("no-such-clone");
    let source = link_source_at(&missing, "skills/review");
    assert!(
        !plain_meld_reaches_link(&paths, &source, ItemKind::Skill),
        "an unreadable clone must answer 'not reachable', not propagate"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

// ----- LNK-18: which files the pre-install token scan reads -----

/// The scan reads exactly what install expands: every markdown file
/// (NS-53) plus the non-markdown files the item lists in `expand:` (NS-57).
/// A wider set would raise `LinkRefUnsatisfiable` for a token install never
/// touches; a narrower one would let a real token through to the blunt
/// error LNK-18 exists to replace.
// spec: LNK-18
#[test]
fn expandable_files_reads_markdown_and_expand_listed_files_only() {
    let dir = scratch("lnk18-expandable");
    let skill = dir.join("skills/review");
    write_file_at(&skill.join("SKILL.md"), "# review\n");
    write_file_at(&skill.join("docs/notes.md"), "nested markdown\n");
    write_file_at(&skill.join("run.py"), "# {{ns:dev}}\n");
    write_file_at(&skill.join("data/blob.bin"), "not expanded\n");

    let item = CatalogItem {
        path: skill.clone(),
        expand: vec!["run.py".to_string()],
        ..link_skill("review", vec![])
    };
    let mut got: Vec<String> = expandable_files(&item)
        .unwrap()
        .iter()
        .map(|p| {
            p.strip_prefix(&skill)
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    got.sort();
    assert_eq!(
        got,
        vec!["SKILL.md", "docs/notes.md", "run.py"],
        "markdown at any depth plus the expand:-listed file, and nothing else"
    );

    // Without the `expand:` entry the same non-markdown file drops out, so
    // the token inside it is (correctly) not the link's problem.
    let unlisted = CatalogItem {
        expand: Vec::new(),
        ..item.clone()
    };
    assert!(
        !expandable_files(&unlisted)
            .unwrap()
            .iter()
            .any(|p| p.ends_with("run.py")),
        "a non-markdown file the item does not list is not expanded, so it \
             must not be scanned either"
    );

    // A single-FILE item (an agent or rule) has no bundled tree: only its
    // own path applies, and only when it is markdown.
    let single = CatalogItem {
        kind: ItemKind::Agent,
        path: skill.join("run.py"),
        expand: vec!["run.py".to_string()],
        ..link_skill("review", vec![])
    };
    assert!(
        expandable_files(&single).unwrap().is_empty(),
        "a non-markdown single-file item has nothing install would expand"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The pre-install scan walks the item tree with the SAME capped walker the
/// install path uses, so a pathological tree gives the structured LIFE-52
/// error instead of a silent empty scan (which would let a token slip
/// through) or an unbounded recursion.
// spec: LIFE-52 LNK-18
#[test]
fn expandable_files_depth_caps_a_pathological_item_tree() {
    let dir = scratch("lnk18-deep");
    let skill = dir.join("skills/review");
    let mut deep = skill.clone();
    for _ in 0..(install::MAX_ITEM_TREE_DEPTH + 2) {
        deep.push("d");
    }
    std::fs::create_dir_all(&deep).unwrap();
    write_file_at(&skill.join("SKILL.md"), "# review\n");

    let item = CatalogItem {
        path: skill,
        ..link_skill("review", vec![])
    };
    let err = expandable_files(&item).expect_err("the cap must be enforced");
    assert!(
        err.to_string().contains("nested directories"),
        "the depth cap must surface as the structured LIFE-52 error: {err}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// On a unix host the platform guard is a no-op, so an item install is not
/// refused (LIFE-50). The non-unix refusal branch is `#[cfg(not(unix))]` and
/// cannot run in CI here; this pins the supported-platform half of the
/// contract. The ID is cited by this test, so no allowlist entry is needed.
// spec: LIFE-50
#[cfg(unix)]
#[test]
fn require_link_platform_is_ok_on_unix() {
    let paths = Paths::new(
        PathBuf::from("/tmp/mind-life50"),
        PathBuf::from("/tmp/claude-life50"),
    );
    assert!(
        require_link_platform(&paths).is_ok(),
        "the platform guard must be a no-op on unix"
    );
}

// ----- DSC-69: auth-failure message rendering -----
