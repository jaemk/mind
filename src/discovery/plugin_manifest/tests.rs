#![cfg(test)]

use super::*;
use std::sync::atomic::{AtomicU32, Ordering};

static COUNTER: AtomicU32 = AtomicU32::new(0);

/// Write `content` to a uniquely named temp file; return its path.
/// The caller is responsible for cleanup (or the OS reclaims it).
fn write_temp(content: &str, label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let path =
        std::env::temp_dir().join(format!("mind-pm-{}-{}-{n}.json", std::process::id(), label));
    std::fs::write(&path, content).expect("write temp file");
    path
}

// ---------------------------------------------------------------------------
// Path helpers
// ---------------------------------------------------------------------------

#[test]
fn plugin_manifest_path_appends_subpath() {
    let root = Path::new("/my/repo");
    assert_eq!(
        plugin_manifest_path(root),
        Path::new("/my/repo/.claude-plugin/plugin.json")
    );
}

#[test]
fn marketplace_manifest_path_appends_subpath() {
    let root = Path::new("/my/repo");
    assert_eq!(
        marketplace_manifest_path(root),
        Path::new("/my/repo/.claude-plugin/marketplace.json")
    );
}

#[test]
fn find_plugin_manifest_returns_none_when_absent() {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("mind-pm-find-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("mkdir");
    assert!(find_plugin_manifest(&dir).is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn find_plugin_manifest_returns_some_when_present() {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("mind-pm-find2-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let sub = dir.join(".claude-plugin");
    std::fs::create_dir_all(&sub).expect("mkdir");
    let manifest = sub.join("plugin.json");
    std::fs::write(&manifest, r#"{"name":"x"}"#).expect("write");
    assert_eq!(find_plugin_manifest(&dir), Some(manifest));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn find_marketplace_manifest_returns_none_when_absent() {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("mind-pm-mfind-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("mkdir");
    assert!(find_marketplace_manifest(&dir).is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn find_marketplace_manifest_returns_some_when_present() {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("mind-pm-mfind2-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let sub = dir.join(".claude-plugin");
    std::fs::create_dir_all(&sub).expect("mkdir");
    let manifest = sub.join("marketplace.json");
    std::fs::write(&manifest, r#"{"name":"M","plugins":[]}"#).expect("write");
    assert_eq!(find_marketplace_manifest(&dir), Some(manifest));
    let _ = std::fs::remove_dir_all(&dir);
}

// DSC-126: a `.claude-plugin/` manifest linking outside its repo, or to
// nothing, is found and then refused, never read or treated as absent.
#[cfg(unix)]
#[test]
fn a_plugin_manifest_linking_outside_the_repo_is_refused() {
    // spec: DSC-126
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let base = std::env::temp_dir().join(format!("mind-pm-link-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let repo = base.join("repo");
    std::fs::create_dir_all(repo.join(".claude-plugin")).unwrap();
    std::fs::write(base.join("outside.json"), r#"{"name":"leak"}"#).unwrap();
    let manifest = repo.join(".claude-plugin/plugin.json");
    for target in [base.join("outside.json"), base.join("absent.json")] {
        let _ = std::fs::remove_file(&manifest);
        std::os::unix::fs::symlink(&target, &manifest).unwrap();
        let found = find_plugin_manifest(&repo).expect("a link is found, dangling or not");
        let err = load_plugin_manifest(&found).unwrap_err();
        assert!(matches!(err, MindError::Io { .. }), "{target:?}: {err:?}");
    }
    let _ = std::fs::remove_dir_all(&base);
}

// ---------------------------------------------------------------------------
// is_safe_manifest_path
// ---------------------------------------------------------------------------

#[test]
fn safe_path_accepts_valid_paths() {
    for path in &[
        "foo",
        "a/b/c.md",
        "plugins/myplugin",
        "deep/nested/path/file.txt",
        "./relative",
    ] {
        assert!(is_safe_manifest_path(path), "expected safe for {path:?}");
    }
}

#[test]
fn safe_path_rejects_empty() {
    assert!(!is_safe_manifest_path(""), "empty string must be rejected");
}

#[test]
fn safe_path_rejects_absolute() {
    assert!(
        !is_safe_manifest_path("/abs/path"),
        "absolute path must be rejected"
    );
    assert!(!is_safe_manifest_path("/"), "root slash must be rejected");
}

#[test]
fn safe_path_rejects_tilde_root() {
    assert!(
        !is_safe_manifest_path("~/x"),
        "tilde-rooted path must be rejected"
    );
    assert!(!is_safe_manifest_path("~"), "bare tilde must be rejected");
}

#[test]
fn safe_path_rejects_dotdot() {
    assert!(!is_safe_manifest_path(".."), ".. must be rejected");
    assert!(!is_safe_manifest_path("../up"), "../up must be rejected");
    assert!(!is_safe_manifest_path("a/../b"), "a/../b must be rejected");
}

#[test]
fn safe_path_rejects_nul_byte() {
    assert!(!is_safe_manifest_path("a\0b"), "NUL byte must be rejected");
}

// ---------------------------------------------------------------------------
// load_plugin_manifest
// ---------------------------------------------------------------------------

#[test]
fn plugin_manifest_valid_full() {
    let path = write_temp(
        r#"{"name":"myplugin","version":"1.2.3","description":"A plugin"}"#,
        "pm-full",
    );
    let m = load_plugin_manifest(&path).expect("should parse");
    assert_eq!(m.name, "myplugin");
    assert_eq!(m.version.as_deref(), Some("1.2.3"));
    assert_eq!(m.description.as_deref(), Some("A plugin"));
    let _ = std::fs::remove_file(&path);
}

#[test]
fn plugin_manifest_valid_name_only() {
    let path = write_temp(r#"{"name":"minimal"}"#, "pm-min");
    let m = load_plugin_manifest(&path).expect("should parse");
    assert_eq!(m.name, "minimal");
    assert!(m.version.is_none());
    assert!(m.description.is_none());
    let _ = std::fs::remove_file(&path);
}

#[test]
fn plugin_manifest_missing_name_is_mind_toml_error() {
    let path = write_temp(r#"{"version":"1.0","description":"no name"}"#, "pm-noname");
    let err = load_plugin_manifest(&path).unwrap_err();
    match err {
        MindError::Manifest { msg, .. } => {
            assert!(
                msg.contains("invalid plugin.json") && msg.contains("name"),
                "error must mention the problem: {msg}"
            );
        }
        other => panic!("expected MindToml, got: {other:?}"),
    }
    let _ = std::fs::remove_file(&path);
}

#[test]
fn plugin_manifest_empty_name_is_mind_toml_error() {
    let path = write_temp(r#"{"name":""}"#, "pm-emptyname");
    let err = load_plugin_manifest(&path).unwrap_err();
    match err {
        MindError::Manifest { msg, .. } => {
            assert!(msg.contains("name"), "error must mention 'name': {msg}");
        }
        other => panic!("expected MindToml, got: {other:?}"),
    }
    let _ = std::fs::remove_file(&path);
}

#[test]
fn plugin_manifest_whitespace_name_is_mind_toml_error() {
    let path = write_temp(r#"{"name":"   "}"#, "pm-wsname");
    let err = load_plugin_manifest(&path).unwrap_err();
    assert!(
        matches!(err, MindError::Manifest { .. }),
        "whitespace-only name must be MindToml error: {err:?}"
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn plugin_manifest_malformed_json_is_mind_toml_error() {
    let path = write_temp(r#"{not valid json"#, "pm-badjson");
    let err = load_plugin_manifest(&path).unwrap_err();
    match err {
        MindError::Manifest { msg, .. } => {
            assert!(
                msg.contains("plugin.json"),
                "error should mention plugin.json: {msg}"
            );
        }
        other => panic!("expected MindToml for malformed JSON, got: {other:?}"),
    }
    let _ = std::fs::remove_file(&path);
}

/// A malformed `plugin.json` error must render naming the actual file, not
/// mislabel it as "mind.toml at ..." (the old `MindError::MindToml` Display).
#[test]
fn plugin_manifest_error_display_names_the_real_file() {
    let path = write_temp(r#"{not valid json"#, "pm-display");
    let msg = load_plugin_manifest(&path).unwrap_err().to_string();
    assert!(
        msg.contains("plugin.json") && !msg.contains("mind.toml"),
        "must name plugin.json and not claim mind.toml: {msg}"
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn plugin_manifest_extra_optional_keys_parse_ok() {
    // Claude's plugin.json legitimately carries many optional keys that mind
    // does not use. They must be silently ignored, not cause an error.
    let path = write_temp(
        r#"{
                "name": "rich-plugin",
                "version": "0.1.0",
                "description": "A rich plugin",
                "author": "Alice",
                "homepage": "https://example.com",
                "license": "MIT",
                "keywords": ["skill", "agent"],
                "mcpServers": { "tools": { "command": "npx" } },
                "hooks": { "install": "npm install" },
                "commands": ["cmd1", "cmd2"],
                "lineStyle": "round",
                "outputStyles": {}
            }"#,
        "pm-rich",
    );
    let m = load_plugin_manifest(&path).expect("extra optional keys must be ignored");
    assert_eq!(m.name, "rich-plugin");
    assert_eq!(m.version.as_deref(), Some("0.1.0"));
    assert_eq!(m.description.as_deref(), Some("A rich plugin"));
    let _ = std::fs::remove_file(&path);
}

// ---- DSC-91: capped manifest reads --------------------------------------

#[test]
fn plugin_manifest_oversized_file_is_refused_naming_it() {
    // spec: DSC-91
    // A plugin.json at (limit + 1) bytes is refused with MetadataTooLarge
    // naming the file. Built as a sparse file so the test does not itself
    // allocate the whole oversized buffer.
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let path =
        std::env::temp_dir().join(format!("mind-pm-oversized-{}-{n}.json", std::process::id()));
    let file = std::fs::File::create(&path).unwrap();
    file.set_len(crate::limits::METADATA_SIZE_LIMIT + 1)
        .unwrap();
    drop(file);
    let err = load_plugin_manifest(&path).expect_err("oversized plugin.json must be refused");
    match &err {
        MindError::MetadataTooLarge { path: p, .. } => {
            assert_eq!(p, &path, "error must name the offending file");
        }
        other => panic!("expected MetadataTooLarge, got: {other:?}"),
    }
    assert!(
        err.to_string().contains(&path.display().to_string()),
        "error message must name the file: {err}"
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn marketplace_manifest_oversized_file_is_refused_naming_it() {
    // spec: DSC-91
    // A marketplace.json at (limit + 1) bytes is refused with
    // MetadataTooLarge naming the file, same as load_plugin_manifest.
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let path = std::env::temp_dir().join(format!(
        "mind-mkt-oversized-{}-{n}.json",
        std::process::id()
    ));
    let file = std::fs::File::create(&path).unwrap();
    file.set_len(crate::limits::METADATA_SIZE_LIMIT + 1)
        .unwrap();
    drop(file);
    let err =
        load_marketplace_manifest(&path).expect_err("oversized marketplace.json must be refused");
    match &err {
        MindError::MetadataTooLarge { path: p, .. } => {
            assert_eq!(p, &path, "error must name the offending file");
        }
        other => panic!("expected MetadataTooLarge, got: {other:?}"),
    }
    let _ = std::fs::remove_file(&path);
}

// ---------------------------------------------------------------------------
// load_marketplace_manifest
// ---------------------------------------------------------------------------

fn make_marketplace(plugins_json: &str) -> String {
    format!(r#"{{"name":"Test Market","plugins":[{plugins_json}]}}"#)
}

#[test]
fn marketplace_in_repo_dotslash_string_source() {
    let json = make_marketplace(r#"{"name":"p1","source":"./plugins/p1"}"#);
    let path = write_temp(&json, "mkt-inrepo");
    let m = load_marketplace_manifest(&path).expect("should parse");
    assert_eq!(m.name, "Test Market");
    let entries = m.entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].name, "p1");
    assert!(
        matches!(&entries[0].source, PluginSource::InRepo { path } if path == "./plugins/p1"),
        "expected InRepo, got {:?}",
        entries[0].source
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn marketplace_in_repo_multisegment_path_source() {
    // A path with more than one '/' is treated as InRepo (not owner/repo).
    let json = make_marketplace(r#"{"name":"p1","source":"plugins/sub/p1"}"#);
    let path = write_temp(&json, "mkt-multiseg");
    let m = load_marketplace_manifest(&path).expect("should parse");
    assert!(
        matches!(&m.entries()[0].source, PluginSource::InRepo { path } if path == "plugins/sub/p1"),
        "multi-segment path must be InRepo, got {:?}",
        m.entries()[0].source
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn marketplace_external_url_string_source() {
    let json = make_marketplace(r#"{"name":"p2","source":"https://github.com/owner/plugin"}"#);
    let path = write_temp(&json, "mkt-url");
    let m = load_marketplace_manifest(&path).expect("should parse");
    assert!(
        matches!(
            &m.entries()[0].source,
            PluginSource::External { spec, .. } if spec == "https://github.com/owner/plugin"
        ),
        "URL source must be External, got {:?}",
        m.entries()[0].source
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn marketplace_external_owner_repo_string_source() {
    let json = make_marketplace(r#"{"name":"p3","source":"owner/plugin-repo"}"#);
    let path = write_temp(&json, "mkt-ownerrepo");
    let m = load_marketplace_manifest(&path).expect("should parse");
    assert!(
        matches!(
            &m.entries()[0].source,
            PluginSource::External { spec, .. } if spec == "owner/plugin-repo"
        ),
        "owner/repo must be External, got {:?}",
        m.entries()[0].source
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn marketplace_external_object_form_with_url() {
    let json =
        make_marketplace(r#"{"name":"p4","source":{"url":"https://github.com/owner/repo"}}"#);
    let path = write_temp(&json, "mkt-obj-url");
    let m = load_marketplace_manifest(&path).expect("should parse");
    assert!(
        matches!(
            &m.entries()[0].source,
            PluginSource::External { spec, .. } if spec == "https://github.com/owner/repo"
        ),
        "object with url must be External, got {:?}",
        m.entries()[0].source
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn marketplace_external_object_form_with_repo() {
    // Claude's { "source": "github", "repo": "owner/name" } pattern.
    let json =
        make_marketplace(r#"{"name":"p5","source":{"source":"github","repo":"owner/plugin"}}"#);
    let path = write_temp(&json, "mkt-obj-repo");
    let m = load_marketplace_manifest(&path).expect("should parse");
    assert!(
        matches!(
            &m.entries()[0].source,
            PluginSource::External { spec, .. } if spec == "owner/plugin"
        ),
        "object with repo must be External via owner/repo, got {:?}",
        m.entries()[0].source
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn marketplace_unsafe_in_repo_path_is_rejected() {
    // ../escape starts with '.' -> classified in-repo, then fails safety check.
    let json = make_marketplace(r#"{"name":"bad","source":"../escape"}"#);
    let path = write_temp(&json, "mkt-unsafe");
    let err = load_marketplace_manifest(&path).unwrap_err();
    match err {
        MindError::Manifest { msg, .. } => {
            assert!(
                msg.contains("in-repo plugin path \"../escape\" is unsafe"),
                "error must describe the safety violation: {msg}"
            );
        }
        other => panic!("expected MindToml for unsafe path, got: {other:?}"),
    }
    let _ = std::fs::remove_file(&path);
}

#[test]
fn marketplace_absolute_in_repo_path_is_rejected() {
    // /absolute starts with '/' -> is_external_string returns false,
    // then is_safe_manifest_path returns false (absolute path).
    let json = make_marketplace(r#"{"name":"bad","source":"/absolute/path"}"#);
    let path = write_temp(&json, "mkt-abs");
    let err = load_marketplace_manifest(&path).unwrap_err();
    assert!(
        matches!(err, MindError::Manifest { .. }),
        "absolute in-repo path must be MindToml error: {err:?}"
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn marketplace_garbage_external_spec_is_error() {
    // "github:badspec" starts with "github:" -> External, then parse_spec
    // returns InvalidRepoSpec because "badspec" has no '/'.
    let json = make_marketplace(r#"{"name":"bad","source":"github:badspec"}"#);
    let path = write_temp(&json, "mkt-garbage");
    let err = load_marketplace_manifest(&path).unwrap_err();
    assert!(
        matches!(err, MindError::InvalidRepoSpec { .. }),
        "garbage spec must bubble InvalidRepoSpec: {err:?}"
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn marketplace_entry_metadata_preserved() {
    let json =
        make_marketplace(r#"{"name":"p","source":"./p","version":"2.0","description":"A plugin"}"#);
    let path = write_temp(&json, "mkt-meta");
    let m = load_marketplace_manifest(&path).expect("should parse");
    let e = &m.entries()[0];
    assert_eq!(e.version.as_deref(), Some("2.0"));
    assert_eq!(e.description.as_deref(), Some("A plugin"));
    let _ = std::fs::remove_file(&path);
}

#[test]
fn marketplace_empty_plugins_list_is_ok() {
    let json = r#"{"name":"Empty Market","plugins":[]}"#;
    let path = write_temp(json, "mkt-empty");
    let m = load_marketplace_manifest(&path).expect("empty plugins list is valid");
    assert_eq!(m.name, "Empty Market");
    assert!(m.entries().is_empty());
    let _ = std::fs::remove_file(&path);
}

#[test]
fn marketplace_malformed_json_is_mind_toml_error() {
    let path = write_temp(r#"{not json"#, "mkt-badjson");
    let err = load_marketplace_manifest(&path).unwrap_err();
    assert!(
        matches!(err, MindError::Manifest { .. }),
        "malformed JSON must be MindToml error: {err:?}"
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn marketplace_object_source_bad_ref_pin_is_rejected() {
    // spec: MKT-9
    // DSC-66: a pin/ref value embedded in an external source OBJECT is run
    // through git::validate_ref_value. A `..` (ambiguous git range) must be
    // rejected so a melded marketplace cannot smuggle a dangerous ref. The
    // existing suite only covers a bad *string* spec (github:badspec); the
    // object-form pin-validation path was untested.
    let json = make_marketplace(r#"{"name":"p","source":{"url":"https://x/y.git","ref":"a..b"}}"#);
    let path = write_temp(&json, "mkt-obj-badref");
    let err = load_marketplace_manifest(&path).unwrap_err();
    assert!(
        matches!(err, MindError::InvalidRef { .. }),
        "an object source with a '..'-bearing ref must bubble InvalidRef: {err:?}"
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn marketplace_object_source_leading_dash_branch_is_rejected() {
    // spec: MKT-9
    // DSC-66: a `branch` value that looks like a git option (leading '-')
    // must be rejected by validate_object_pins, not passed through to a git
    // invocation. Covers a different pin key ("branch") and reject reason
    // than the `..` case above.
    let json =
        make_marketplace(r#"{"name":"p","source":{"repo":"owner/plugin","branch":"-evil"}}"#);
    let path = write_temp(&json, "mkt-obj-dashbranch");
    let err = load_marketplace_manifest(&path).unwrap_err();
    assert!(
        matches!(err, MindError::InvalidRef { .. }),
        "a branch beginning with '-' must bubble InvalidRef: {err:?}"
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn marketplace_object_source_valid_ref_pin_is_accepted() {
    // spec: MKT-9
    // The pin-validation guard must NOT reject a well-formed ref: a normal
    // tag/branch value passes and the entry resolves to External. This pins
    // that the guard is precise (rejects only bad values), not a blanket ban
    // on the pin keys.
    let json = make_marketplace(
        r#"{"name":"p","source":{"url":"https://github.com/owner/repo","ref":"v1.2.3"}}"#,
    );
    let path = write_temp(&json, "mkt-obj-goodref");
    let m = load_marketplace_manifest(&path).expect("a valid ref must parse");
    assert_eq!(
        m.entries()[0].source,
        PluginSource::External {
            spec: "https://github.com/owner/repo".into(),
            pin: Some(PluginPin::Named("v1.2.3".into())),
            subdir: None,
        },
        "the ref is carried as the entry's pin, not dropped"
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn marketplace_object_source_pin_keys_map_to_pins() {
    // spec: MKT-9 MKT-25
    use PluginPin::{Exact, Named};
    const SHA: &str = "0123456789abcdef0123456789abcdef01234567";
    let full_sha = format!(r#""ref":"{SHA}""#);
    let commit = |c: &str| Some(Exact(Pin::Ref(c.into())));
    let branch = |b: &str| Some(Exact(Pin::FollowBranch(b.into())));
    let tag = |t: &str| Some(Exact(Pin::Tag(t.into())));
    let cases: &[(&str, Option<PluginPin>)] = &[
        (r#""pin-tag":"v2""#, tag("v2")),
        (r#""branch":"dev""#, branch("dev")),
        (r#""follow-branch":"dev""#, branch("dev")),
        (r#""pin-ref":"abc1234""#, commit("abc1234")),
        (r#""ref":"main","sha":"abc1234""#, commit("abc1234")),
        (r#""ref":"main""#, Some(Named("main".into()))),
        (r#""ref":"2024""#, Some(Named("2024".into()))),
        (r#""ref":"refs/heads/main""#, branch("main")),
        (r#""ref":"refs/tags/v1""#, tag("v1")),
        (r#""ref":"refs/pull/1/head""#, commit("refs/pull/1/head")),
        (&full_sha, commit(SHA)),
        ("", None),
    ];
    for (i, (keys, want)) in cases.iter().enumerate() {
        let sep = if keys.is_empty() { "" } else { "," };
        let json = make_marketplace(&format!(
            r#"{{"name":"p","source":{{"repo":"owner/plugin"{sep}{keys}}}}}"#
        ));
        let path = write_temp(&json, &format!("mkt-obj-pinkeys-{i}"));
        let m = load_marketplace_manifest(&path).expect("parse");
        match &m.entries()[0].source {
            PluginSource::External { pin, .. } => assert_eq!(pin, want, "{keys}"),
            other => panic!("expected External, got {other:?}"),
        }
        let _ = std::fs::remove_file(&path);
    }
}

#[test]
fn marketplace_object_source_conflicting_or_non_string_pin_is_error() {
    // spec: MKT-9
    for (i, keys) in [r#""ref":"main","pin-tag":"v1""#, r#""ref":5"#]
        .iter()
        .enumerate()
    {
        let json = make_marketplace(&format!(
            r#"{{"name":"p","source":{{"repo":"owner/plugin",{keys}}}}}"#
        ));
        let path = write_temp(&json, &format!("mkt-obj-badpin-{i}"));
        let err = load_marketplace_manifest(&path).unwrap_err();
        assert!(matches!(err, MindError::Manifest { .. }), "{keys}: {err:?}");
        let _ = std::fs::remove_file(&path);
    }
}

#[test]
fn marketplace_object_source_missing_url_and_repo_is_error() {
    // An object without "url" or "repo" has no usable spec.
    let json = make_marketplace(r#"{"name":"p","source":{"kind":"git"}}"#);
    let path = write_temp(&json, "mkt-obj-bad");
    let err = load_marketplace_manifest(&path).unwrap_err();
    assert!(
        matches!(err, MindError::Manifest { .. }),
        "object source without url/repo must be MindToml: {err:?}"
    );
    let _ = std::fs::remove_file(&path);
}

// spec: MKT-19
#[test]
fn marketplace_git_subdir_source_names_the_plugin_directory() {
    let json = make_marketplace(
        r#"{"name":"p","source":{"source":"git-subdir","url":"https://github.com/o/r","path":"tools/p","ref":"v1"}}"#,
    );
    let path = write_temp(&json, "mkt-subdir");
    let m = load_marketplace_manifest(&path).expect("should parse");
    assert_eq!(
        m.entries()[0].source,
        PluginSource::External {
            spec: "https://github.com/o/r".into(),
            pin: Some(PluginPin::Named("v1".into())),
            subdir: Some("tools/p".into()),
        }
    );
    let _ = std::fs::remove_file(&path);
    for (i, bad) in [r#","path":"../x""#, r#","path":5"#, ""].iter().enumerate() {
        let json = make_marketplace(&format!(
            r#"{{"name":"p","source":{{"source":"git-subdir","url":"https://github.com/o/r"{bad}}}}}"#
        ));
        let path = write_temp(&json, &format!("mkt-subdir-bad-{i}"));
        let err = load_marketplace_manifest(&path).unwrap_err();
        assert!(matches!(err, MindError::Manifest { .. }), "{bad}: {err:?}");
        let _ = std::fs::remove_file(&path);
    }
}

// spec: MKT-20
#[test]
fn marketplace_source_of_another_kind_costs_only_its_entry() {
    let json = make_marketplace(
        r#"{"name":"n","source":{"source":"npm","package":"@acme/p"}},{"name":"p","source":"./p"}"#,
    );
    let path = write_temp(&json, "mkt-npm");
    let m = load_marketplace_manifest(&path).expect("should parse");
    assert_eq!(
        m.entries()[0].source,
        PluginSource::Unsupported { kind: "npm".into() }
    );
    assert_eq!(
        m.entries()[1].source,
        PluginSource::InRepo { path: "./p".into() }
    );
    let _ = std::fs::remove_file(&path);
}

// spec: MKT-21
#[test]
fn marketplace_plugin_root_starts_bare_paths() {
    let json = r#"{"name":"m","metadata":{"pluginRoot":"./plugins/","version":"1"},"plugins":[
        {"name":"a","source":"a"},{"name":"b","source":"./b"},{"name":"c","source":"owner/c"}]}"#;
    let path = write_temp(json, "mkt-root");
    let m = load_marketplace_manifest(&path).expect("should parse");
    let got: Vec<&PluginSource> = m.entries().iter().map(|e| &e.source).collect();
    assert_eq!(
        *got[0],
        PluginSource::InRepo {
            path: "./plugins/a".into()
        }
    );
    assert_eq!(*got[1], PluginSource::InRepo { path: "./b".into() });
    assert!(matches!(got[2], PluginSource::External { .. }), "{got:?}");
    let _ = std::fs::remove_file(&path);

    let path = write_temp(
        r#"{"name":"m","metadata":{"pluginRoot":"/etc"},"plugins":[]}"#,
        "mkt-root-bad",
    );
    let err = load_marketplace_manifest(&path).unwrap_err();
    assert!(matches!(err, MindError::Manifest { .. }), "{err:?}");
    let _ = std::fs::remove_file(&path);
}

// spec: MKT-14
#[test]
fn marketplace_skills_may_be_one_string() {
    let json = make_marketplace(r#"{"name":"p","source":"./p","skills":"./extra"}"#);
    let path = write_temp(&json, "mkt-skills-str");
    let m = load_marketplace_manifest(&path).expect("should parse");
    let skills = m.entries()[0].components();
    let skills = skills.of(crate::kind::ItemKind::Skill).expect("the key");
    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0].path, "./extra");
    let _ = std::fs::remove_file(&path);
}

#[test]
fn marketplace_into_entries_consumes() {
    let json = make_marketplace(r#"{"name":"p","source":"./p"}"#);
    let path = write_temp(&json, "mkt-consume");
    let m = load_marketplace_manifest(&path).expect("should parse");
    let entries = m.into_entries();
    assert_eq!(entries.len(), 1);
    let _ = std::fs::remove_file(&path);
}

// spec: MKT-9
// A marketplace entry with an empty name must be rejected with MindToml,
// matching the same guard applied by load_plugin_manifest. A valid sibling
// entry in the same list does not suppress the error.
#[test]
fn marketplace_entry_empty_name_is_rejected() {
    let json = format!(
        r#"{{"name":"Test Market","plugins":[{},{}]}}"#,
        r#"{"name":"good","source":"./good"}"#, r#"{"name":"","source":"./bad"}"#,
    );
    let path = write_temp(&json, "mkt-emptyname");
    let err = load_marketplace_manifest(&path).unwrap_err();
    match err {
        MindError::Manifest { msg, .. } => {
            assert!(msg.contains("name"), "error must mention 'name': {msg}");
        }
        other => panic!("expected MindToml for empty entry name, got: {other:?}"),
    }
    let _ = std::fs::remove_file(&path);
}

// spec: MKT-9
// A marketplace entry whose name is whitespace-only (e.g. "  ") must also be
// rejected; the trim() guard catches this case just as it does in
// load_plugin_manifest.
#[test]
fn marketplace_entry_whitespace_name_is_rejected() {
    let json = make_marketplace(r#"{"name":"  ","source":"./p"}"#);
    let path = write_temp(&json, "mkt-wsname");
    let err = load_marketplace_manifest(&path).unwrap_err();
    assert!(
        matches!(err, MindError::Manifest { .. }),
        "whitespace-only entry name must be MindToml error: {err:?}"
    );
    let _ = std::fs::remove_file(&path);
}

// ---------------------------------------------------------------------------
// SkippedComponents::summary
// ---------------------------------------------------------------------------

#[test]
fn skipped_none_returns_none() {
    let s = SkippedComponents::default();
    assert!(s.summary().is_none(), "no skipped -> None");
}

#[test]
fn skipped_one_hook_singular() {
    let s = SkippedComponents {
        hooks: 1,
        ..Default::default()
    };
    let summary = s.summary().expect("one hook -> Some");
    assert!(
        summary.contains("1 hook"),
        "should say '1 hook' (singular): {summary}"
    );
    assert!(
        !summary.contains("1 hooks"),
        "should NOT pluralize for count=1: {summary}"
    );
    assert!(
        summary.contains("not installed"),
        "should say 'not installed': {summary}"
    );
}

#[test]
fn skipped_multiple_hooks_plural() {
    let s = SkippedComponents {
        hooks: 3,
        ..Default::default()
    };
    let summary = s.summary().expect("3 hooks -> Some");
    assert!(
        summary.contains("3 hooks"),
        "should say '3 hooks' (plural): {summary}"
    );
}

#[test]
fn skipped_one_mcp_server_singular() {
    let s = SkippedComponents {
        mcp_servers: 1,
        ..Default::default()
    };
    let summary = s.summary().expect("one mcp server -> Some");
    assert!(
        summary.contains("1 mcp server"),
        "should say '1 mcp server' (singular): {summary}"
    );
    assert!(
        !summary.contains("1 mcp servers"),
        "should NOT pluralize mcp server for count=1: {summary}"
    );
}

#[test]
fn skipped_multiple_kinds_comma_joined() {
    let s = SkippedComponents {
        hooks: 1,
        mcp_servers: 3,
        themes: 2,
        ..Default::default()
    };
    let summary = s.summary().expect("multiple kinds -> Some");
    assert!(
        summary.contains("2 themes"),
        "should include themes: {summary}"
    );
    assert!(
        summary.contains("1 hook"),
        "should include hook (singular): {summary}"
    );
    assert!(
        summary.contains("3 mcp servers"),
        "should include mcp servers: {summary}"
    );
    assert!(
        summary.contains(", "),
        "multiple parts must be comma-joined: {summary}"
    );
    assert!(
        summary.contains("not installed (no mind equivalent)"),
        "must include standard suffix: {summary}"
    );
}

#[test]
fn skipped_unmapped_command_entries_are_counted_and_named() {
    // spec: MKT-4 MKT-18
    // A commands/ entry the flat `.md` scan does not map is a drop like any
    // other unsupported component, so it must reach the summary; the
    // installed `.md` commands never do.
    let one = SkippedComponents {
        commands: 1,
        ..Default::default()
    };
    assert_eq!(one.total(), 1, "an unmapped command entry counts");
    let summary = one.summary().expect("an unmapped command entry -> Some");
    assert!(
        summary.contains("1 unmapped commands/ entry"),
        "the singular must name the commands/ directory: {summary}"
    );
    let many = SkippedComponents {
        commands: 2,
        ..Default::default()
    };
    assert!(
        many.summary()
            .expect("two -> Some")
            .contains("2 unmapped commands/ entries"),
        "the plural form must be used for more than one"
    );
    assert!(
        SkippedComponents::default().summary().is_none(),
        "a plugin whose commands all mapped reports nothing skipped"
    );
}

#[test]
fn skipped_unmapped_workflows_alone_do_not_claim_no_mind_equivalent() {
    // spec: MKT-4
    let s = SkippedComponents {
        workflows: 2,
        ..Default::default()
    };
    let summary = s.summary().expect("unmapped workflows -> Some");
    assert!(
        !summary.contains("no mind equivalent"),
        "an unmapped entry is not an unsupported component: {summary}"
    );
    assert!(
        summary.contains("2 unmapped workflows/ entries"),
        "must name the entries: {summary}"
    );
    assert!(
        summary.contains("mind maps only top-level .md agents and commands, and .js workflows"),
        "must give the mapping reason: {summary}"
    );
    let both = SkippedComponents {
        hooks: 1,
        workflows: 1,
        ..Default::default()
    };
    let summary = both.summary().expect("both -> Some");
    assert!(
        summary.contains("1 hook not installed (no mind equivalent); 1 unmapped workflows/ entry"),
        "groups join with '; ': {summary}"
    );
}

#[test]
fn skipped_output_styles_plural() {
    let s = SkippedComponents {
        output_styles: 2,
        ..Default::default()
    };
    let summary = s.summary().expect("output styles -> Some");
    assert!(
        summary.contains("2 output styles"),
        "should say '2 output styles': {summary}"
    );
}

#[test]
fn skipped_all_kinds_renders_all() {
    let s = SkippedComponents {
        hooks: 1,
        mcp_servers: 1,
        lsp_servers: 1,
        monitors: 1,
        themes: 1,
        output_styles: 1,
        ..Default::default()
    };
    let summary = s.summary().expect("all kinds -> Some");
    // spec: MKT-18 WF-40 -- a MAPPED command or workflow is NOT among them:
    // a plugin's `commands/<name>.md` and `workflows/<name>.js` files are
    // installed, so the skipped-component summary never names them (only an
    // unmapped entry, MKT-4, and this plugin has none).
    assert!(
        !summary.contains("command") && !summary.contains("workflow"),
        "a command or workflow is not a skipped component: {summary}"
    );
    for expected in &[
        "hook",
        "mcp server",
        "lsp server",
        "monitor",
        "theme",
        "output style",
    ] {
        assert!(
            summary.contains(expected),
            "summary must contain {expected:?}: {summary}"
        );
    }
}

// spec: MKT-7 MKT-8 MKT-9
#[test]
fn an_external_entry_is_the_nested_source_it_registers() {
    let entry = |source: &str| {
        let json = format!(r#"{{"name":"m","plugins":[{{"name":"kit","source":{source}}}]}}"#);
        let path = write_temp(&json, "as-nested");
        let manifest = load_marketplace_manifest(&path).expect("a valid manifest");
        let _ = std::fs::remove_file(&path);
        manifest.into_entries().remove(0)
    };
    for (keys, pin) in [
        ("", None),
        (r#","sha":"abc1234""#, Some(Pin::Ref("abc1234".into()))),
        (r#","pin-tag":"v1""#, Some(Pin::Tag("v1".into()))),
        (
            r#","branch":"next""#,
            Some(Pin::FollowBranch("next".into())),
        ),
        // spec: MKT-25 -- not a directive: the source has it, as from a link.
        (r#","ref":"next""#, None),
    ] {
        let entry = entry(&format!(r#"{{"source":"github","repo":"acme/kit"{keys}}}"#));
        let mut source = crate::source::parse_spec_quiet("acme/kit").unwrap();
        entry.apply_to(&mut source);
        let named = keys
            .contains("ref")
            .then(|| Pin::FollowBranch("next".into()));
        assert_eq!(source.pin, named.unwrap_or_default(), "{keys}");
        let nested = entry.as_nested().expect("an external plugin");
        assert_eq!(nested.source, "acme/kit");
        assert_eq!(nested.namespace.as_deref(), Some("kit"));
        assert_eq!(nested.pin_directive(Path::new("m")).unwrap(), pin, "{keys}");
        assert!(!nested.install && nested.install_items.is_none() && nested.profiles.is_none());
        let policy = nested.on_auth_failure.expect("a policy");
        assert_eq!(policy.action, AuthFailureAction::Skip);
    }
    assert!(entry(r#""./plugins/kit""#).as_nested().is_none());
    assert!(
        entry(r#"{"source":"npm","package":"kit"}"#)
            .as_nested()
            .is_none()
    );
}
