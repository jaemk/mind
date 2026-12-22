#![cfg(test)]

use super::*;
use crate::commands::test_support::*;
use crate::paths::Paths;

/// convention_path_in_root derives the correct convention path for each kind.
// spec: ABS-1
#[test]
fn convention_path_in_root_derives_correct_paths() {
    let root = std::path::Path::new("/repo");
    assert_eq!(
        convention_path_in_root(root, ItemKind::Skill, "review"),
        PathBuf::from("/repo/skills/review"),
        "skill convention path is skills/<name>/"
    );
    assert_eq!(
        convention_path_in_root(root, ItemKind::Agent, "dev"),
        PathBuf::from("/repo/agents/dev.md"),
        "agent convention path is agents/<name>.md"
    );
    assert_eq!(
        convention_path_in_root(root, ItemKind::Rule, "style"),
        PathBuf::from("/repo/rules/style.md"),
        "rule convention path is rules/<name>.md"
    );
    // spec: CMD-8 -- a command absorbs to the same shape as an agent/rule.
    assert_eq!(
        convention_path_in_root(root, ItemKind::Command, "ship"),
        PathBuf::from("/repo/commands/ship.md"),
        "command convention path is commands/<name>.md"
    );
    // spec: WF-50 -- a workflow is a one-file kind like a command, but its
    // extension is `.js`, not `.md`.
    assert_eq!(
        convention_path_in_root(root, ItemKind::Workflow, "deploy"),
        PathBuf::from("/repo/workflows/deploy.js"),
        "workflow convention path is workflows/<name>.js"
    );
}

/// M7: `absorb_effective_key` sanitizes the on-disk unmanaged-item name
/// before composing it into the reported `kind:name` key. A hostile name
/// (a control byte, an ANSI escape, or a bidi override) is NOT
/// DSC-96-gated at this point -- that gate only runs at catalog-scan time
/// for a managed source's items, not for an unmanaged lobe entry `absorb`
/// claims -- so an end-to-end CLI drive of `absorb` on a hostile-named
/// unmanaged item cannot exercise this: `absorb`'s internal `learn()`
/// call re-scans the destination source's catalog, and DSC-96 skips the
/// hostile-named item there before `absorb` ever reaches the success path
/// this key is built for. This unit test exercises the composition
/// directly instead, pinning the fix independent of that (unrelated,
/// upstream) gate.
// spec: DSC-95
#[test]
fn absorb_effective_key_sanitizes_a_hostile_name() {
    let hostile_name = format!("hand{}ma\u{202E}de", '\x07');
    let key = absorb_effective_key(ItemKind::Skill, &hostile_name);
    assert!(
        !key.contains('\x07') && !key.contains('\u{202E}'),
        "the composed key must not carry a raw control byte or bidi override: {key:?}"
    );
    assert_eq!(
        key, "skill:handmade",
        "the sanitized key must still read as the intended name"
    );
}

/// first_scan_root returns the destination directory when no mind.toml is present.
// spec: ABS-1
#[test]
fn first_scan_root_defaults_to_dest_dir() {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("mind-abs-scanroot-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // No mind.toml: first_scan_root should return the directory itself.
    let root = first_scan_root(&dir).unwrap();
    assert_eq!(
        root,
        dir.join("."),
        "first_scan_root with no mind.toml must be dest/."
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// first_scan_root uses the first entry in [source].roots when mind.toml declares it.
// spec: ABS-1
#[test]
fn first_scan_root_uses_minds_toml_roots() {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("mind-abs-scanroot2-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // Write a mind.toml with roots = ["packages/agents"]
    std::fs::write(
        dir.join("mind.toml"),
        "[source]\nroots = [\"packages/agents\"]\n",
    )
    .unwrap();
    // The subdirectory must exist for canonicalize-based containment check.
    std::fs::create_dir_all(dir.join("packages/agents")).unwrap();
    let root = first_scan_root(&dir).unwrap();
    assert_eq!(
        root,
        dir.join("packages/agents"),
        "first_scan_root must use first entry of [source].roots"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// first_scan_root rejects a roots entry that escapes the repo via `..`.
// spec: ABS-10
#[test]
fn first_scan_root_rejects_escaping_root() {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "mind-abs-scanroot-escape-{}-{n}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    // Write a mind.toml whose roots entry uses `..` to escape the repo.
    std::fs::write(
        dir.join("mind.toml"),
        "[source]\nroots = [\"../../outside\"]\n",
    )
    .unwrap();
    // The escaped path does exist on the filesystem (the parent dirs do),
    // so canonicalize will work and detect the escape.
    let err = first_scan_root(&dir).unwrap_err();
    assert!(
        matches!(err, crate::error::MindError::InvalidRoot { .. }),
        "an escaping roots entry must be InvalidRoot: {err}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// normalize_path folds `..` and `.` components logically without touching
/// the filesystem, so it can detect escapes for not-yet-created roots.
// spec: ABS-10
#[test]
fn normalize_path_folds_parent_and_current_components() {
    use std::path::PathBuf;
    // `.` is dropped.
    assert_eq!(
        normalize_path(&PathBuf::from("/repo/./skills")),
        PathBuf::from("/repo/skills"),
        "a `.` component must be dropped"
    );
    // `..` pops the previous component.
    assert_eq!(
        normalize_path(&PathBuf::from("/repo/sub/../skills")),
        PathBuf::from("/repo/skills"),
        "a `..` must pop the previous component"
    );
    // `..` that climbs above the root yields a path that no longer starts
    // with the repo root (so the containment check rejects it).
    let escaped = normalize_path(&PathBuf::from("/repo/../../outside"));
    assert!(
        !escaped.starts_with("/repo"),
        "a climbing `..` chain must escape the repo root: {escaped:?}"
    );
    assert_eq!(
        escaped,
        PathBuf::from("/outside"),
        "folding /repo/../../outside yields /outside"
    );
}

/// first_scan_root takes the canonicalize branch (root exists on disk) and
/// still rejects an escaping root. Distinct from the normalize_path fallback,
/// this forces the candidate to exist so std::fs::canonicalize succeeds.
// spec: ABS-10
#[test]
fn first_scan_root_rejects_existing_escaping_root_via_canonicalize() {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let base = std::env::temp_dir().join(format!(
        "mind-abs-scanroot-canon-{}-{n}",
        std::process::id()
    ));
    let dest = base.join("repo");
    let outside = base.join("outside");
    std::fs::create_dir_all(&dest).unwrap();
    // The escape target exists, so canonicalize resolves it to a real path.
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(
        dest.join("mind.toml"),
        "[source]\nroots = [\"../outside\"]\n",
    )
    .unwrap();
    let err = first_scan_root(&dest).unwrap_err();
    assert!(
        matches!(err, crate::error::MindError::InvalidRoot { .. }),
        "an existing escaping root (canonicalize branch) must be InvalidRoot: {err}"
    );
    let _ = std::fs::remove_dir_all(&base);
}

/// dest_source_prefix with no melded source and no mind.toml yields None
/// (unprefixed install).
// spec: ABS-8
#[test]
fn dest_source_prefix_none_when_unset() {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("mind-abs-pfx-none-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let registry = crate::source::Registry::default();
    assert_eq!(
        dest_source_prefix(&dir, &registry),
        None,
        "no alias and no mind.toml prefix means no effective prefix"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// dest_source_prefix reads `[source].namespace` from the destination mind.toml
/// when the source is not yet melded (no alias to consult).
// spec: ABS-8
#[test]
fn dest_source_prefix_reads_mindfile_prefix() {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("mind-abs-pfx-toml-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("mind.toml"), "[source]\nnamespace = \"tomlpfx\"\n").unwrap();
    let registry = crate::source::Registry::default();
    assert_eq!(
        dest_source_prefix(&dir, &registry),
        Some("tomlpfx".to_string()),
        "an unmelded destination uses its mind.toml [source].namespace"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// When the destination is already melded with a recorded alias (`meld --namespace`),
/// the alias wins over the repo's own `[source].namespace` (namespacing.md).
// spec: ABS-8
#[test]
fn dest_source_prefix_alias_beats_mindfile_prefix() {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("mind-abs-pfx-alias-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // The repo declares namespace = "tomlpfx" ...
    std::fs::write(dir.join("mind.toml"), "[source]\nnamespace = \"tomlpfx\"\n").unwrap();
    // ... but the melded source records alias = "aliaspfx" (the consumer's --namespace).
    let mut src = crate::source::parse_spec(&dir.to_string_lossy()).unwrap();
    src.alias = Some("aliaspfx".to_string());
    let registry = crate::source::Registry { sources: vec![src] };
    assert_eq!(
        dest_source_prefix(&dir, &registry),
        Some("aliaspfx".to_string()),
        "the recorded alias must win over the repo's [source].namespace"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// An empty alias on a melded source is ignored and the mind.toml prefix is
/// used (an empty alias is not a meaningful namespace).
// spec: ABS-8
#[test]
fn dest_source_prefix_empty_alias_falls_through_to_mindfile() {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("mind-abs-pfx-empty-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("mind.toml"), "[source]\nnamespace = \"tomlpfx\"\n").unwrap();
    let mut src = crate::source::parse_spec(&dir.to_string_lossy()).unwrap();
    src.alias = Some(String::new()); // empty alias
    let registry = crate::source::Registry { sources: vec![src] };
    assert_eq!(
        dest_source_prefix(&dir, &registry),
        Some("tomlpfx".to_string()),
        "an empty alias must not suppress the mind.toml prefix"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

// ----- NS-30/CLI-161: set_source_namespace mutability lock -----

/// `offer_save_absorb_to(yes=true)` writes `absorb_to` into config.toml,
/// creating the config when absent (the ABS-4 save path, reachable headlessly
/// only via the --yes branch). This is the side of ABS-4 that does NOT need a
/// TTY; the interactive [y/N] save prompt is TTY-gated (see certification).
// spec: ABS-4
#[test]
fn offer_save_absorb_to_yes_writes_config() {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let base = std::env::temp_dir().join(format!("mind-abs-save-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let paths = Paths::new(base.join("mind"), base.join("claude"));
    // No config exists yet.
    assert!(
        !paths.config_file().exists(),
        "sanity: config.toml must not pre-exist"
    );
    let dest = base.join("personal");
    offer_save_absorb_to(&paths, &dest, true).expect("offer_save_absorb_to");

    // Config now exists and records absorb_to = the chosen dest.
    let cfg = paths.settings().config().expect("load config");
    assert_eq!(
        cfg.absorb_to.as_deref(),
        Some(dest.to_string_lossy().as_ref()),
        "the chosen destination must be saved as absorb_to"
    );
    let _ = std::fs::remove_dir_all(&base);
}

// ---- CLI-212/CLI-213: a single-source scan does not degrade ----
