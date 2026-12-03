#![cfg(test)]

use super::*;
use std::sync::atomic::{AtomicU32, Ordering};

static COUNTER: AtomicU32 = AtomicU32::new(0);

struct TmpDir(PathBuf);
impl TmpDir {
    fn new() -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let p = std::env::temp_dir().join(format!("mind-review-checks-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        TmpDir(p)
    }
}
impl Drop for TmpDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const SOURCE: &str = "local/test/repo";

fn item(kind: ItemKind, name: &str, path: PathBuf) -> CatalogItem {
    CatalogItem {
        kind,
        name: name.to_string(),
        source: SOURCE.to_string(),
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

/// A rule item whose file holds `body`.
fn rule(tmp: &TmpDir, name: &str, body: &str) -> CatalogItem {
    let path = tmp.0.join(format!("{name}.md"));
    std::fs::write(&path, body).unwrap();
    item(ItemKind::Rule, name, path)
}

fn scan<'a>(items: &'a [CatalogItem], prefix: Option<&str>) -> Scan<'a> {
    Scan::new(
        Path::new("/nonexistent"),
        None,
        items,
        SOURCE,
        prefix.map(str::to_string),
        false,
    )
}

fn kinds(findings: &[Finding]) -> Vec<&'static str> {
    findings.iter().map(|f| f.kind).collect()
}

fn toml_error(msg: &str) -> MindError {
    MindError::MindToml {
        path: PathBuf::from("mind.toml"),
        msg: msg.to_string(),
    }
}

// spec: PROF-30 CLI-132
#[test]
fn mindfile_error_kind_separates_profile_errors() {
    assert_eq!(
        mindfile_error_kind(&toml_error("[profiles]: bad member")),
        "invalid-profile"
    );
    assert_eq!(
        mindfile_error_kind(&toml_error("bad [profiles]: later")),
        "toml-parse-error"
    );
}

// spec: CLI-132
#[test]
fn scan_error_finding_separates_unknown_kinds() {
    let (kind, msg) = scan_error_finding(&toml_error("unknown item kind 'gizmo'"));
    assert_eq!(kind, "unknown-kind");
    assert_eq!(msg, "mind.toml error: unknown item kind 'gizmo'");
    let (kind, msg) = scan_error_finding(&toml_error("something else"));
    assert_eq!(kind, "scan-error");
    assert!(msg.starts_with("scan error: "), "{msg}");
}

// spec: DSC-78
#[test]
fn deprecated_alias_flags_only_as_without_namespace() {
    let tmp = TmpDir::new();
    std::fs::write(
        tmp.0.join("mind.toml"),
        r#"
[[discover.sources]]
source = "only-as"
as = "a"

[[discover.sources]]
source = "both"
as = "b"
namespace = "b"

[[discover.sources]]
source = "only-namespace"
namespace = "c"

[[discover.sources]]
source = "neither"
"#,
    )
    .unwrap();
    let mf = MindToml::load(&tmp.0).unwrap().unwrap();
    let mut f = Findings::default();
    deprecated_alias_findings(&mf, &mut f);
    assert!(f.hard.is_empty());
    assert_eq!(kinds(&f.advisory), ["deprecated-field"]);
    assert!(f.advisory[0].message.contains("'only-as'"));
}

// spec: DEP-6
#[test]
fn requires_flags_missing_and_ambiguous_siblings() {
    let tmp = TmpDir::new();
    let mut needs = item(ItemKind::Rule, "needs", tmp.0.join("needs.md"));
    needs.requires = vec![
        "dup".into(),       // a rule and an agent: ambiguous
        "rule:dup".into(),  // narrowed: fine
        "agent:dup".into(), // narrowed: fine
        "skill:dup".into(), // wrong kind: missing
        "solo".into(),      // one match: fine
        "absent".into(),    // no match
        "other".into(),     // only in another source: missing
    ];
    let mut foreign = item(ItemKind::Rule, "other", tmp.0.join("other.md"));
    foreign.source = "local/test/elsewhere".into();
    let items = vec![
        needs,
        item(ItemKind::Rule, "dup", tmp.0.join("dup.md")),
        item(ItemKind::Agent, "dup", tmp.0.join("dup-agent.md")),
        item(ItemKind::Rule, "solo", tmp.0.join("solo.md")),
        foreign,
    ];
    let mut f = Findings::default();
    requires_findings(&scan(&items, None), &mut f);
    let messages: Vec<&str> = f.hard.iter().map(|f| f.message.as_str()).collect();
    assert_eq!(
        messages,
        [
            "rule:needs: requires: dup is ambiguous (matches 2 siblings); use kind:name to narrow",
            "rule:needs: requires: skill:dup does not resolve to any sibling in this source",
            "rule:needs: requires: absent does not resolve to any sibling in this source",
            "rule:needs: requires: other does not resolve to any sibling in this source",
        ]
    );
}

// spec: CLI-137
#[test]
fn bare_tool_references_skip_self_and_repeat_once() {
    let tmp = TmpDir::new();
    let items = vec![
        rule(&tmp, "lint", "run fmt here, then fmt again; lint is me"),
        item(ItemKind::Tool, "fmt", tmp.0.join("fmt")),
        item(ItemKind::Tool, "lint", tmp.0.join("lint-tool")),
    ];
    let s = scan(&items, None);
    let mut f = Findings::default();
    item_file_findings(&s, &items[0], &mut f);
    let bare: Vec<&Finding> = f
        .advisory
        .iter()
        .filter(|f| f.kind == "bare-tool-reference")
        .collect();
    assert_eq!(bare.len(), 1, "{:?}", kinds(&f.advisory));
    assert!(
        bare[0]
            .message
            .starts_with("rule:lint: names tool item(s) in prose: fmt;"),
        "{}",
        bare[0].message
    );
}

// spec: CLI-139
#[test]
fn misplaced_ns_wording_follows_whether_the_file_expands() {
    let tmp = TmpDir::new();
    let it = item(ItemKind::Rule, "r", tmp.0.join("r.md"));
    let content = "```\n{{ns:other}}\n```\n";

    let mut f = Findings::default();
    misplaced_ns_findings(&it, content, true, &mut f);
    assert_eq!(kinds(&f.advisory), ["misplaced-reference"]);
    assert!(
        f.advisory[0].message.contains("in a code block;"),
        "{}",
        f.advisory[0].message
    );

    let mut f = Findings::default();
    misplaced_ns_findings(&it, content, false, &mut f);
    assert!(
        f.advisory[0].message.contains("will not expand here"),
        "{}",
        f.advisory[0].message
    );

    let mut f = Findings::default();
    misplaced_ns_findings(&it, "prose {{ns:other}}\n", true, &mut f);
    assert!(f.advisory.is_empty() && f.hard.is_empty());
}

// spec: CLI-192
#[test]
fn ns_tool_reference_needs_a_tool_and_no_other_kind() {
    let tmp = TmpDir::new();
    let items = vec![
        rule(
            &tmp,
            "r",
            "{{ns:onlytool}} and {{ns:shared}} and {{ns:onlytool}}",
        ),
        item(ItemKind::Tool, "onlytool", tmp.0.join("onlytool")),
        item(ItemKind::Tool, "shared", tmp.0.join("shared")),
        item(ItemKind::Agent, "shared", tmp.0.join("shared.md")),
    ];
    let mut f = Findings::default();
    ns_tool_reference_findings(&scan(&items, None), &mut f);
    assert_eq!(kinds(&f.advisory), ["ns-tool-reference"]);
    assert!(f.advisory[0].message.contains("'onlytool'"));
}

// spec: CLI-133
#[test]
fn unguarded_references_need_a_prefix() {
    let tmp = TmpDir::new();
    let items = vec![
        rule(&tmp, "a", "see b for details"),
        rule(&tmp, "b", "nothing"),
    ];
    let mut f = Findings::default();
    unguarded_reference_findings(&scan(&items, None), &mut f);
    assert!(f.advisory.is_empty());
    unguarded_reference_findings(&scan(&items, Some("p")), &mut f);
    assert_eq!(kinds(&f.advisory), ["unguarded-reference"]);
}
