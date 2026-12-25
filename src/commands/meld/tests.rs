#![cfg(test)]

use super::*;
use crate::commands::test_support::*;
use crate::discovery::mindfile::AuthFailureAction;
use crate::discovery::plugin_manifest;
use crate::error::MindError;
use crate::manifest::Manifest;
use crate::paths::Paths;
use crate::source::ManifestOrigin;
use crate::source::Registry;

#[test]
fn auth_failure_skip_lines_no_message() {
    // spec: DSC-69 -- skip action produces standard line + " (skipping)"
    use crate::discovery::mindfile::OnAuthFailure;
    let cfg = OnAuthFailure {
        action: AuthFailureAction::Skip,
        message: None,
    };
    let lines = auth_failure_lines("owner/private-repo", &cfg);
    assert_eq!(lines.len(), 1);
    assert!(
        lines[0].contains("unable to meld source owner/private-repo"),
        "line: {}",
        lines[0]
    );
    assert!(
        lines[0].contains("(skipping)"),
        "must include (skipping) for skip action: {}",
        lines[0]
    );
}

#[test]
fn auth_failure_skip_lines_with_message() {
    // spec: DSC-69 -- message is printed on the line immediately following
    use crate::discovery::mindfile::OnAuthFailure;
    let cfg = OnAuthFailure {
        action: AuthFailureAction::Skip,
        message: Some("Configure credentials: https://example.com/auth".into()),
    };
    let lines = auth_failure_lines("owner/private-repo", &cfg);
    assert_eq!(lines.len(), 2);
    assert!(lines[0].contains("(skipping)"), "first line: {}", lines[0]);
    assert_eq!(lines[1], "Configure credentials: https://example.com/auth");
}

#[test]
fn auth_failure_error_lines_no_skipping_suffix() {
    // spec: DSC-69 -- error action does NOT have " (skipping)" in the message
    use crate::discovery::mindfile::OnAuthFailure;
    let cfg = OnAuthFailure {
        action: AuthFailureAction::Error,
        message: None,
    };
    let lines = auth_failure_lines("owner/private-repo", &cfg);
    assert_eq!(lines.len(), 1);
    assert!(
        lines[0].contains("unable to meld source"),
        "line: {}",
        lines[0]
    );
    assert!(
        !lines[0].contains("(skipping)"),
        "error action must NOT include (skipping): {}",
        lines[0]
    );
}

#[test]
fn auth_failure_error_lines_with_message_included() {
    // spec: DSC-69 -- message is printed before the process exits non-zero
    use crate::discovery::mindfile::OnAuthFailure;
    let cfg = OnAuthFailure {
        action: AuthFailureAction::Error,
        message: Some("Contact admin for access.".into()),
    };
    let lines = auth_failure_lines("owner/private-repo", &cfg);
    assert_eq!(lines.len(), 2);
    assert!(
        !lines[0].contains("(skipping)"),
        "error action must NOT include (skipping)"
    );
    assert_eq!(lines[1], "Contact admin for access.");
}

#[test]
fn auth_failure_lines_strips_ansi_escape() {
    // spec: DSC-69 -- ANSI escape bytes in message are stripped before output
    use crate::discovery::mindfile::OnAuthFailure;
    let cfg = OnAuthFailure {
        action: AuthFailureAction::Skip,
        message: Some("\x1b[2J hello\x1b[0m".into()),
    };
    let lines = auth_failure_lines("src", &cfg);
    assert_eq!(lines.len(), 2);
    // ANSI bytes are stripped; only printable characters remain.
    assert_eq!(
        lines[1], " hello",
        "expected printable portion only: {:?}",
        lines[1]
    );
    assert!(
        !lines[1].contains('\x1b'),
        "ANSI escape must be stripped: {:?}",
        lines[1]
    );
}

/// Build a source named `github.com/acme/<repo>` with the given alias and
/// persist a registry holding exactly it.
fn seed_source(paths: &Paths, repo: &str, alias: Option<&str>) -> String {
    let mut src = crate::source::parse_spec(&format!("github:acme/{repo}")).unwrap();
    src.apply_alias(alias.map(|s| s.to_string()));
    let name = src.name.clone();
    let registry = crate::source::Registry { sources: vec![src] };
    registry.save(paths).expect("save registry");
    name
}

/// Record an installed item attributed to `source` in the manifest.
fn seed_installed_item(paths: &Paths, source: &str, kind: ItemKind, name: &str) {
    let mut manifest = Manifest::load(paths).expect("load manifest");
    manifest.insert(InstalledItem {
        kind,
        name: name.to_string(),
        bare_name: name.to_string(),
        source: source.to_string(),
        plugin: None,
        commit: "deadbeef".to_string(),
        hash: "abc123".to_string(),
        store: format!("store/{name}"),
        links: vec![],
        description: None,
        install_hooks: Vec::new(),
        dropped_requires: Vec::new(),
        profiles: Vec::new(),
        explicit: false,
        version: None,
        lobe: None,
    });
    manifest.save(paths).expect("save manifest");
}

#[test]
fn set_source_namespace_source_not_found_is_noop() {
    // spec: NS-30 CLI-161 - an unknown source name is a safe no-op (Ok), not
    // an error, and writes nothing.
    let (paths, base) = ns_paths();
    seed_source(&paths, "agents", None);
    let r = set_source_namespace(&paths, "github.com/nope/missing", Some("jk".into()));
    assert!(r.is_ok(), "unknown source must be a no-op Ok: {r:?}");
    // The real source's alias is untouched.
    let reg = Registry::load(&paths).unwrap();
    assert_eq!(reg.sources[0].alias, None, "no alias should be written");
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn set_source_namespace_locked_when_items_installed_and_alias_differs() {
    // spec: NS-30 CLI-161 - changing the alias while items are installed is
    // refused with NamespaceLocked naming the installed item keys; nothing
    // is persisted.
    let (paths, base) = ns_paths();
    let name = seed_source(&paths, "agents", None);
    seed_installed_item(&paths, &name, ItemKind::Skill, "review");
    let r = set_source_namespace(&paths, &name, Some("jk".into()));
    match r {
        Err(MindError::NamespaceLocked { src_name, items }) => {
            assert_eq!(src_name, name);
            assert!(
                items.contains(&"skill:review".to_string()),
                "locked error must list the installed item key: {items:?}"
            );
        }
        other => panic!("expected NamespaceLocked, got {other:?}"),
    }
    // The alias must NOT have been persisted despite the requested change.
    let reg = Registry::load(&paths).unwrap();
    assert_eq!(
        reg.sources[0].alias, None,
        "a locked change must not write the new alias"
    );
    let _ = std::fs::remove_dir_all(&base);
}

/// DSC-95: `NamespaceLocked`'s `items` list (built from each locked item's
/// `key()`) must reach the caller already sanitized -- `MindError::
/// NamespaceLocked`'s `#[error(...)]` Display joins `items` verbatim into
/// the rejection message with no sanitizing step of its own, so a raw ESC
/// byte in an installed name would otherwise ride straight to a terminal
/// via `main.rs`'s `eprintln!("error: {err}")`.
// spec: DSC-95
#[test]
fn set_source_namespace_locked_message_sanitizes_installed_item_key() {
    let (paths, base) = ns_paths();
    let name = seed_source(&paths, "agents", None);
    seed_installed_item(&paths, &name, ItemKind::Skill, "evil\x1b[31mname");
    let r = set_source_namespace(&paths, &name, Some("jk".into()));
    let msg = match r {
        Err(e @ MindError::NamespaceLocked { .. }) => e.to_string(),
        other => panic!("expected NamespaceLocked, got {other:?}"),
    };
    assert!(!msg.contains('\x1b'), "must strip raw ESC: {msg:?}");
    assert!(msg.contains("evil"), "must still name the item: {msg}");
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn set_source_namespace_unchanged_alias_with_items_is_noop() {
    // spec: NS-30 CLI-161 - re-applying the SAME alias is allowed even with
    // items installed: the lock only guards an actual change.
    let (paths, base) = ns_paths();
    let name = seed_source(&paths, "agents", Some("jk"));
    seed_installed_item(&paths, &name, ItemKind::Skill, "jk:review");
    let r = set_source_namespace(&paths, &name, Some("jk".into()));
    assert!(
        r.is_ok(),
        "an unchanged alias must be a no-op even with items installed: {r:?}"
    );
    let reg = Registry::load(&paths).unwrap();
    assert_eq!(reg.sources[0].alias.as_deref(), Some("jk"));
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn set_source_namespace_allowed_and_persisted_when_no_items() {
    // spec: NS-30 CLI-161 - with zero installed items the alias changes and
    // is persisted to sources.json.
    let (paths, base) = ns_paths();
    let name = seed_source(&paths, "agents", None);
    set_source_namespace(&paths, &name, Some("jk".into())).expect("set namespace");
    let reg = Registry::load(&paths).unwrap();
    assert_eq!(
        reg.sources[0].alias.as_deref(),
        Some("jk"),
        "the new alias must be persisted"
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn set_source_namespace_never_sets_identity_alias() {
    // spec: STO-60 -- the fork note's guard checks ONLY `Source.as_alias`
    // (the pre-clone identity alias, STO-58), never the display `alias`.
    // `set_source_namespace` is the same kind of *display-only* prefix
    // mutation as an accepted `[source].namespace` (see its doc comment: "this
    // changes the source's effective display prefix (`alias`), not its
    // identity"). This locks in that `as_alias` stays untouched when the
    // display alias changes, so a source that only ever received a display
    // prefix can never spuriously satisfy the STO-60 fork-note guard
    // (`source.as_alias.as_deref().is_some_and(|a| !a.is_empty())`), no
    // matter how many other instances of the same repo are registered.
    let (paths, base) = ns_paths();
    let name = seed_source(&paths, "agents", None);
    set_source_namespace(&paths, &name, Some("jk".into())).expect("set namespace");
    let reg = Registry::load(&paths).unwrap();
    assert_eq!(
        reg.sources[0].alias.as_deref(),
        Some("jk"),
        "the display alias must change"
    );
    assert_eq!(
        reg.sources[0].as_alias, None,
        "the identity alias must stay None: a display-prefix-only change \
             must never satisfy the STO-60 fork-note guard"
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn set_source_namespace_empty_string_clears_consumer_prefix() {
    // spec: NS-30 CLI-161 - setting an empty alias (the "no prefix" override)
    // persists Some("") which the catalog treats as no consumer prefix.
    let (paths, base) = ns_paths();
    let name = seed_source(&paths, "agents", Some("jk"));
    set_source_namespace(&paths, &name, Some(String::new())).expect("clear namespace");
    let reg = Registry::load(&paths).unwrap();
    assert_eq!(
        reg.sources[0].alias.as_deref(),
        Some(""),
        "empty string override must persist as Some(\"\")"
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn set_source_namespace_none_equals_empty_is_noop() {
    // spec: NS-30 CLI-161 - None and Some("") are the same "no prefix" state,
    // so requesting None when the current alias is None changes nothing.
    let (paths, base) = ns_paths();
    let name = seed_source(&paths, "agents", None);
    set_source_namespace(&paths, &name, None).expect("noop");
    let reg = Registry::load(&paths).unwrap();
    assert_eq!(reg.sources[0].alias, None);
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn set_source_namespace_rejects_reserved_kind_word() {
    // spec: NS-25 NS-30 - validate_prefix rejects a reserved kind word before
    // any registry mutation, returning ReservedPrefix.
    let (paths, base) = ns_paths();
    let name = seed_source(&paths, "agents", None);
    let r = set_source_namespace(&paths, &name, Some("skill".into()));
    assert!(
        matches!(r, Err(MindError::ReservedPrefix { ref prefix }) if prefix == "skill"),
        "a reserved kind word must be rejected: {r:?}"
    );
    // The registry must be untouched.
    let reg = Registry::load(&paths).unwrap();
    assert_eq!(reg.sources[0].alias, None);
    let _ = std::fs::remove_dir_all(&base);
}

// ----- MKT-10: origin_label mapping -----

#[test]
fn origin_label_none_returns_empty() {
    assert_eq!(
        origin_label(None),
        "",
        "no origin -> empty string (no extra token)"
    );
}

#[test]
fn origin_label_claude_plugin_returns_token() {
    let label = origin_label(Some(ManifestOrigin::ClaudePlugin));
    assert_eq!(
        label, " origin:claude-plugin",
        "ClaudePlugin must produce the 'origin:claude-plugin' token with leading space"
    );
}

#[test]
fn origin_label_claude_marketplace_returns_token() {
    let label = origin_label(Some(ManifestOrigin::ClaudeMarketplace));
    assert_eq!(
        label, " origin:claude-marketplace",
        "ClaudeMarketplace must produce the 'origin:claude-marketplace' token with leading space"
    );
}

// ----- MKT-7: marketplace_entry_spec helper -----

#[test]
fn marketplace_entry_spec_external_passes_spec_through() {
    let entry = plugin_manifest::MarketplaceEntry {
        name: "my-plugin".to_string(),
        source: plugin_manifest::PluginSource::External {
            spec: "owner/my-plugin".to_string(),
            pin: None,
            subdir: None,
        },
        version: None,
        description: None,
        skills: vec![],
        declared: Default::default(),
    };
    let clone_dir = std::path::Path::new("/some/catalog/clone");
    let spec = marketplace_entry_spec(&entry, clone_dir);
    assert_eq!(
        spec.as_deref(),
        Some("owner/my-plugin"),
        "External spec must pass through verbatim"
    );
}

#[test]
fn marketplace_entry_spec_in_repo_joins_onto_clone_dir() {
    let entry = plugin_manifest::MarketplaceEntry {
        name: "embedded".to_string(),
        source: plugin_manifest::PluginSource::InRepo {
            path: "plugins/embedded".to_string(),
        },
        version: None,
        description: None,
        skills: vec![],
        declared: Default::default(),
    };
    let clone_dir = std::path::Path::new("/home/user/.mind/sources/local/owner/catalog");
    let spec = marketplace_entry_spec(&entry, clone_dir);
    assert_eq!(
        spec.as_deref(),
        Some("/home/user/.mind/sources/local/owner/catalog/plugins/embedded"),
        "InRepo spec must be clone_dir joined with the in-repo path"
    );
}

#[test]
fn marketplace_entry_spec_in_repo_dotslash_prefix() {
    // A relative path like "./plugins/p1" (validated safe by load_marketplace_manifest)
    // is joined onto clone_dir and the result is a usable local path.
    let entry = plugin_manifest::MarketplaceEntry {
        name: "p1".to_string(),
        source: plugin_manifest::PluginSource::InRepo {
            path: "./plugins/p1".to_string(),
        },
        version: None,
        description: None,
        skills: vec![],
        declared: Default::default(),
    };
    let clone_dir = std::path::Path::new("/repo");
    let spec = marketplace_entry_spec(&entry, clone_dir);
    // Path::join normalises "./" on the joined string; the key property is
    // that the spec resolves inside clone_dir.
    assert!(
        spec.as_deref().is_some_and(|s| s.starts_with("/repo")),
        "InRepo spec with ./ prefix must still be rooted inside clone_dir: {spec:?}"
    );
}

#[test]
fn collision_prompt_empty_accepts_suggested() {
    // spec: NS-44 — pressing Enter (empty answer) accepts the suggested prefix.
    match parse_collision_answer("", "myrepo") {
        CollisionAnswer::Prefix(p) => assert_eq!(p, "myrepo"),
        CollisionAnswer::Abort => panic!("empty must accept suggested, not abort"),
    }
    // Whitespace-only is also empty after trim.
    match parse_collision_answer("   ", "myrepo") {
        CollisionAnswer::Prefix(p) => assert_eq!(p, "myrepo"),
        CollisionAnswer::Abort => panic!("whitespace must accept suggested, not abort"),
    }
}

#[test]
fn collision_prompt_dot_aborts() {
    // spec: NS-44 — typing "." aborts the meld (same as non-interactive path).
    assert!(
        matches!(
            parse_collision_answer(".", "myrepo"),
            CollisionAnswer::Abort
        ),
        "dot must abort"
    );
    // Dot with surrounding whitespace is still the abort sentinel.
    assert!(
        matches!(
            parse_collision_answer("  .  ", "myrepo"),
            CollisionAnswer::Abort
        ),
        "dot with whitespace must abort"
    );
}

#[test]
fn collision_prompt_custom_prefix_is_preserved() {
    // spec: NS-44 — typing a custom prefix uses it verbatim (trimmed).
    match parse_collision_answer("mypfx", "suggested") {
        CollisionAnswer::Prefix(p) => assert_eq!(p, "mypfx"),
        CollisionAnswer::Abort => panic!("custom prefix must not abort"),
    }
    // Trimming applies.
    match parse_collision_answer("  mypfx  ", "suggested") {
        CollisionAnswer::Prefix(p) => assert_eq!(p, "mypfx"),
        CollisionAnswer::Abort => panic!("trimmed custom prefix must not abort"),
    }
}

#[test]
fn format_conflicts_display_strips_ansi_from_name_and_source() {
    // spec: NS-44 — ANSI escape sequences in item name or source name are
    // stripped so a malicious source cannot inject terminal control codes into
    // the interactive collision prompt.
    let conflicts = vec![(
        "skill".to_string(),
        "\x1b[31mreview\x1b[0m".to_string(), // ANSI-colored name
        "\x1b[32mevil/source\x1b[0m".to_string(), // ANSI-colored source
    )];
    let out = format_conflicts_display(&conflicts);
    assert!(
        out.contains("skill:review"),
        "bare name must appear without ANSI: {out}"
    );
    assert!(
        out.contains("evil/source"),
        "bare source must appear without ANSI: {out}"
    );
    assert!(
        !out.contains('\x1b'),
        "no ANSI escape bytes must appear in the output: {out}"
    );
}

// ----- STO-69: clone-path confinement -----
