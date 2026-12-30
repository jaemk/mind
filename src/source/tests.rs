#![cfg(test)]

// spec: CLI-11 (repo spec parsing), CLI-61 (compare url), CLI-176 (compare url github shape)
// spec: CLI-188 (gitlab/bitbucket suppression), STO-13 (identity), STO-18 (pin serde round-trip)
use super::*;

#[test]
fn parses_owner_repo_shorthand() {
    let s = parse_spec("james/agents").unwrap();
    assert_eq!(s.host, "github.com");
    assert_eq!(s.owner, "james");
    assert_eq!(s.repo, "agents");
    assert_eq!(s.name, "github.com/james/agents");
    assert_eq!(s.url, "https://github.com/james/agents");
}

#[test]
fn identity_is_host_owner_repo_so_basenames_can_repeat() {
    assert_eq!(
        parse_spec("james/agents").unwrap().name,
        "github.com/james/agents"
    );
    assert_eq!(
        parse_spec("bob/agents").unwrap().name,
        "github.com/bob/agents"
    );
    // Same basename, different owner -> distinct identities.
    assert_ne!(
        parse_spec("james/agents").unwrap().name,
        parse_spec("bob/agents").unwrap().name
    );
    // Same owner/repo, different host -> distinct identities.
    assert_ne!(
        parse_spec("https://github.com/a/b").unwrap().name,
        parse_spec("https://gitlab.com/a/b").unwrap().name
    );
}

#[test]
fn parses_github_prefix() {
    let s = parse_spec("github:foo/bar").unwrap();
    assert_eq!(s.url, "https://github.com/foo/bar");
}

// ---- item links (LNK-1..4, LNK-10) ----

// spec: LNK-1 LNK-3 LNK-4
#[test]
fn parses_github_tree_link() {
    let s = parse_spec("https://github.com/o/r/tree/main/skills/foo").unwrap();
    assert_eq!(s.name, "github.com/o/r#skills/foo");
    assert_eq!(s.url, "https://github.com/o/r");
    assert_eq!(s.item_path.as_deref(), Some("skills/foo"));
    assert_eq!(s.pin, Pin::FollowBranch("main".into()));
    assert_eq!(s.base_identity(), "github.com/o/r");
}

// spec: LNK-1
#[test]
fn parses_blob_link_and_strips_skill_md() {
    let s = parse_spec("https://github.com/o/r/blob/main/skills/foo/SKILL.md").unwrap();
    assert_eq!(s.item_path.as_deref(), Some("skills/foo"));
    // A tree link naming the SKILL.md directly is also accepted.
    let t = parse_spec("https://github.com/o/r/tree/main/skills/foo/SKILL.md").unwrap();
    assert_eq!(t.item_path.as_deref(), Some("skills/foo"));
    // A blob link not ending in `.md` at all is invalid, not a repo spec.
    assert!(parse_spec("https://github.com/o/r/blob/main/skills/foo").is_err());
}

// spec: LNK-20
#[test]
fn parses_a_remote_blob_link_to_a_single_file() {
    let s = parse_spec("https://github.com/o/r/blob/main/agents/dev.md").unwrap();
    assert_eq!(s.item_path.as_deref(), Some("agents/dev.md"));
    assert_eq!(s.name, "github.com/o/r#agents/dev.md");
    // A tree link to the same file path takes the file branch too.
    let t = parse_spec("https://github.com/o/r/tree/main/agents/dev.md").unwrap();
    assert_eq!(t.item_path.as_deref(), Some("agents/dev.md"));
    assert_eq!(t.name, "github.com/o/r#agents/dev.md");
}

// spec: LNK-1
#[test]
fn parses_gitlab_dash_link_forms() {
    let s = parse_spec("https://gitlab.com/o/r/-/tree/main/skills/foo").unwrap();
    assert_eq!(s.name, "gitlab.com/o/r#skills/foo");
    let b = parse_spec("https://gitlab.com/o/r/-/blob/v2/skills/foo/SKILL.md").unwrap();
    assert_eq!(b.pin, Pin::FollowBranch("v2".into()));
}

// spec: LNK-1
#[test]
fn link_query_and_fragment_are_stripped() {
    let s = parse_spec("https://github.com/o/r/blob/main/skills/foo/SKILL.md?plain=1#L10").unwrap();
    assert_eq!(s.item_path.as_deref(), Some("skills/foo"));
}

// spec: LNK-3
#[test]
fn link_forty_hex_ref_pins_the_commit() {
    let sha = "0123456789abcdef0123456789abcdef01234567";
    let s = parse_spec(&format!("https://github.com/o/r/tree/{sha}/skills/foo")).unwrap();
    assert_eq!(s.pin, Pin::Ref(sha.into()));
}

// spec: LNK-2 LNK-14
#[test]
fn link_marker_without_a_valid_tail_is_bad_item_link() {
    // No item path after the ref.
    assert!(matches!(
        parse_spec("https://github.com/o/r/tree/main"),
        Err(MindError::BadItemLink { .. })
    ));
    // No ref at all.
    assert!(matches!(
        parse_spec("https://github.com/o/r/tree/"),
        Err(MindError::BadItemLink { .. })
    ));
    // The message names the expected shapes and the offending URL.
    let err = parse_spec("https://github.com/o/r/tree/main").unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("tree/<ref>"), "{msg}");
    assert!(msg.contains("blob/<ref>"), "{msg}");
    assert!(
        msg.contains("https://github.com/o/r/tree/main"),
        "message must include the offending URL: {msg}"
    );
}

// spec: LNK-2
#[test]
fn a_plain_non_link_bad_spec_stays_invalid_repo_spec() {
    // No tree/blob marker at all: this is not an attempted item link, so
    // it must keep the generic repo-spec message, not BadItemLink.
    assert!(matches!(
        parse_spec("https://github.com/"),
        Err(MindError::InvalidRepoSpec { .. })
    ));
}

// spec: LNK-10 LNK-14
#[test]
fn link_unsafe_path_or_ref_is_rejected_at_parse() {
    // `..` in the item path.
    assert!(matches!(
        parse_spec("https://github.com/o/r/tree/main/../../etc"),
        Err(MindError::BadItemLink { .. })
    ));
    // A git-range ref value.
    assert!(matches!(
        parse_spec("https://github.com/o/r/tree/a..b/skills/foo"),
        Err(MindError::BadItemLink { .. })
    ));
    // A leading-dash (option-shaped) ref value.
    assert!(matches!(
        parse_spec("https://github.com/o/r/tree/-evil/skills/foo"),
        Err(MindError::BadItemLink { .. })
    ));
    // A control or bidi character in the item path, which would join the
    // instance identity. The refusal shows it escaped, never raw.
    for spec in [
        "https://github.com/o/r/tree/main/skills/f\u{202e}oo",
        "https://github.com/o/r/tree/main/skills/\x1b[31mfoo",
    ] {
        let err = parse_spec(spec).unwrap_err();
        assert!(matches!(err, MindError::BadItemLink { .. }), "{err:?}");
        let msg = err.to_string();
        assert!(!crate::sanitize::has_blocked_chars(&msg), "{msg:?}");
    }
}

// CLI-11: an unparseable spec is echoed with its control and invisible
// characters escaped, since a curator's mind.toml can supply it.
// spec: CLI-11
#[test]
fn invalid_repo_spec_shows_bad_characters_escaped() {
    let err = parse_spec("\x1b]0;x\x07nope").unwrap_err();
    let msg = err.to_string();
    assert!(matches!(err, MindError::InvalidRepoSpec { .. }), "{err:?}");
    assert!(msg.contains("\\u{1b}"), "{msg}");
    assert!(!crate::sanitize::has_blocked_chars(&msg), "{msg:?}");
}

// spec: LNK-14
#[test]
fn gitlab_dash_link_bad_tail_is_bad_item_link() {
    // The GitLab `/-/tree/` and `/-/blob/` spellings must route the same
    // set of tail failures to BadItemLink as the plain `/tree/`/`/blob/`
    // forms do.
    // Missing ref entirely.
    assert!(matches!(
        parse_spec("https://gitlab.com/o/r/-/tree/"),
        Err(MindError::BadItemLink { .. })
    ));
    // Ref present, no skill path.
    assert!(matches!(
        parse_spec("https://gitlab.com/o/r/-/tree/main"),
        Err(MindError::BadItemLink { .. })
    ));
    // Blob link not ending in /SKILL.md.
    assert!(matches!(
        parse_spec("https://gitlab.com/o/r/-/blob/main/skills/foo"),
        Err(MindError::BadItemLink { .. })
    ));
    // Unsafe (`..`) path component.
    assert!(matches!(
        parse_spec("https://gitlab.com/o/r/-/tree/main/../etc"),
        Err(MindError::BadItemLink { .. })
    ));
    // The message still names the GitLab URL and the expected shapes.
    let err = parse_spec("https://gitlab.com/o/r/-/tree/main").unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("https://gitlab.com/o/r/-/tree/main"),
        "message must include the offending URL: {msg}"
    );
    assert!(
        msg.contains("tree/<ref>") && msg.contains("blob/<ref>"),
        "{msg}"
    );
}

// spec: LNK-14
#[test]
fn file_link_bad_tail_is_bad_item_link() {
    // The local `file://` link form must route the same tail failures to
    // BadItemLink as a remote forge URL.
    assert!(matches!(
        parse_spec("file:///home/me/dev/agents/tree/main"),
        Err(MindError::BadItemLink { .. })
    ));
    assert!(matches!(
        parse_spec("file:///home/me/dev/agents/tree/"),
        Err(MindError::BadItemLink { .. })
    ));
    assert!(matches!(
        parse_spec("file:///home/me/dev/agents/blob/main/skills/foo"),
        Err(MindError::BadItemLink { .. })
    ));
    assert!(matches!(
        parse_spec("file:///home/me/dev/agents/tree/main/../../etc"),
        Err(MindError::BadItemLink { .. })
    ));
    let err = parse_spec("file:///home/me/dev/agents/tree/main").unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("file:///home/me/dev/agents/tree/main"),
        "message must include the offending URL: {msg}"
    );
}

// spec: LNK-2 LNK-14
#[test]
fn file_link_bad_tail_with_no_repo_ahead_of_marker_is_still_bad_item_link() {
    // Ordering finding: for a remote URL, a malformed owner/repo ahead of
    // the marker is checked BEFORE the tail (LNK-2's "regardless of the
    // marker" carve-out), so it stays InvalidRepoSpec even when the tail
    // is also broken (see `github_malformed_owner_repo_wins_over_bad_tail`
    // below). The local file:// branch parses the tail FIRST (source.rs
    // parse_spec's local-link block calls parse_link_tail before slicing
    // owner/repo out of repo_part), so with NO repo path at all ahead of
    // the marker, a broken tail still reports BadItemLink rather than
    // falling through to InvalidRepoSpec. This pins the current (order-
    // dependent) behavior; if the two branches are ever unified this test
    // should be revisited.
    assert!(matches!(
        parse_spec("file:///tree/main"),
        Err(MindError::BadItemLink { .. })
    ));
}

// spec: LNK-2
#[test]
fn github_malformed_owner_repo_wins_over_bad_tail() {
    // Mirror of the file:// case above for the remote-URL branch: when
    // BOTH the owner/repo portion ahead of the marker is malformed AND the
    // tail is broken, LNK-2 says the malformed-owner/repo error wins
    // (InvalidRepoSpec), not BadItemLink.
    assert!(matches!(
        parse_spec("https://github.com/only-one-segment/tree/main"),
        Err(MindError::InvalidRepoSpec { .. })
    ));
}

// spec: LNK-1
#[test]
fn uppercase_tree_segment_is_not_a_link_marker() {
    // The marker match is exact-case; an uppercase `/TREE/` segment is not
    // recognized, so this is not treated as an attempted item link at all.
    // With the extra path segments present, `owner/repo` parsing then
    // rejects it as a malformed repo spec (a slash inside what would be
    // the repo component), keeping the generic message per LNK-14's last
    // sentence ("no marker at all... keeps reporting InvalidRepoSpec").
    let err = parse_spec("https://github.com/o/r/TREE/main/skills/foo").unwrap_err();
    assert!(
        matches!(err, MindError::InvalidRepoSpec { .. }),
        "uppercase TREE must not be treated as a link marker: {err:?}"
    );
}

// spec: LNK-1 LNK-3
#[test]
fn doubled_slash_after_marker_absorbs_into_the_ref_not_an_error() {
    // A doubled slash right after the marker (`/tree//skills/foo`) is not
    // reported as "missing ref": `parse_link_tail` trims ALL leading
    // slashes off the tail before splitting on `/`, so the doubled slash
    // collapses and the first non-empty segment (`skills`) is taken as the
    // ref, leaving `foo` as the item path. This documents the actual
    // (surprising) parse rather than asserting an error, since the code
    // structurally cannot distinguish this from a single slash.
    let s = parse_spec("https://github.com/o/r/tree//skills/foo").unwrap();
    assert_eq!(s.pin, Pin::FollowBranch("skills".into()));
    assert_eq!(s.item_path.as_deref(), Some("foo"));
}

// spec: LNK-1 LNK-14
#[test]
fn query_and_fragment_noise_is_stripped_before_tail_validation_too() {
    // The query/fragment strip (LNK-1) happens before the tail is
    // validated, not just on the success path: a bad tail wrapped in
    // `?plain=1#L10` noise must still be diagnosed as BadItemLink, not
    // silently swallowed into a differently-shaped (and differently
    // erroring) spec.
    assert!(matches!(
        parse_spec("https://github.com/o/r/tree/main?plain=1#L10"),
        Err(MindError::BadItemLink { .. })
    ));
    let err = parse_spec("https://github.com/o/r/blob/main/skills/foo?plain=1").unwrap_err();
    assert!(matches!(err, MindError::BadItemLink { .. }));
    // The reported url echoes the caller's original spec verbatim
    // (including the query string): only the internal marker/tail search
    // strips it, not the message.
    assert!(
        err.to_string().contains("?plain=1"),
        "the reported url is the original spec verbatim: {err}"
    );
}

// spec: LNK-1 LNK-4
#[test]
fn file_link_is_a_pinned_local_instance() {
    let s = parse_spec("file:///home/me/dev/agents/tree/main/skills/foo").unwrap();
    assert_eq!(s.host, "local");
    assert_eq!(s.name, "local/dev/agents#skills/foo");
    assert_eq!(s.url, "/home/me/dev/agents");
    assert_eq!(s.item_path.as_deref(), Some("skills/foo"));
    assert_eq!(s.pin, Pin::FollowBranch("main".into()));
    // The pin means it is a cloned snapshot, never a linked working tree.
    assert!(!s.is_linked());
    // A BARE local path is never marker-parsed: a repo dir literally named
    // `tree/main/...` stays a plain repo spec.
    let plain = parse_spec("/home/me/dev/agents/tree/main/skills/foo").unwrap();
    assert!(plain.item_path.is_none());
    assert_eq!(plain.repo, "foo");
}

// spec: LNK-1
#[test]
fn plain_repo_url_is_not_an_item_link() {
    let s = parse_spec("https://github.com/o/r").unwrap();
    assert!(s.item_path.is_none());
    assert_eq!(s.pin, Pin::DefaultBranch);
}

#[test]
fn parses_https_url_and_strips_dot_git() {
    let s = parse_spec("https://github.com/foo/bar.git").unwrap();
    assert_eq!(s.host, "github.com");
    assert_eq!(s.repo, "bar");
    assert_eq!(s.url, "https://github.com/foo/bar");
}

#[test]
fn parses_ssh_form() {
    let s = parse_spec("git@github.com:foo/bar.git").unwrap();
    assert_eq!(s.host, "github.com");
    assert_eq!(s.owner, "foo");
    assert_eq!(s.repo, "bar");
}

// ---- ssh:// userinfo (STO-67) ----

// spec: STO-67 CLI-19
#[test]
fn ssh_url_with_userinfo_keeps_it_in_url_but_not_identity() {
    let s = parse_spec("ssh://git@github.com/acme/agents").unwrap();
    assert_eq!(s.host, "github.com");
    assert_eq!(s.owner, "acme");
    assert_eq!(s.repo, "agents");
    assert_eq!(s.name, "github.com/acme/agents");
    assert_eq!(s.url, "ssh://git@github.com/acme/agents");
}

// spec: STO-67
#[test]
fn ssh_url_with_userinfo_on_a_non_github_host() {
    let s = parse_spec("ssh://git@ghe.corp/team/agents.git").unwrap();
    assert_eq!(s.host, "ghe.corp");
    assert_eq!(s.owner, "team");
    assert_eq!(s.repo, "agents");
    assert_eq!(s.name, "ghe.corp/team/agents");
    assert_eq!(s.url, "ssh://git@ghe.corp/team/agents");
}

// spec: STO-67
#[test]
fn ssh_url_without_userinfo_still_parses() {
    let s = parse_spec("ssh://host/o/r").unwrap();
    assert_eq!(s.host, "host");
    assert_eq!(s.owner, "o");
    assert_eq!(s.repo, "r");
    assert_eq!(s.url, "ssh://host/o/r");
}

// spec: STO-67
#[test]
fn every_ssh_scheme_takes_a_userinfo_and_is_stored_lowercase() {
    for scheme in ["ssh", "git+ssh", "ssh+git", "SSH"] {
        let s = parse_spec(&format!("{scheme}://git@host/o/r")).unwrap();
        assert_eq!(s.name, "host/o/r");
        assert_eq!(
            s.url,
            format!("{}://git@host/o/r", scheme.to_ascii_lowercase())
        );
    }
}

// spec: CLI-297
#[test]
fn a_url_without_its_scheme_is_https() {
    let s = parse_spec("github.com/owner/repo").unwrap();
    assert_eq!(s.name, "github.com/owner/repo");
    assert_eq!(s.url, "https://github.com/owner/repo");
    let s = parse_spec("git.corp.example:8443/team/repo.git").unwrap();
    assert_eq!(s.url, "https://git.corp.example:8443/team/repo");
    let s = parse_spec("github.com/o/r/tree/main/skills/foo").unwrap();
    assert_eq!(s.name, "github.com/o/r#skills/foo");
    // Two parts stay an owner and a repo, and a dotless first part is no host.
    assert_eq!(parse_spec("a.b/c").unwrap().url, "https://github.com/a.b/c");
    for spec in ["owner/repo/extra", "github:github.com/o/r", ".x/o/r"] {
        assert!(
            matches!(parse_spec(spec), Err(MindError::InvalidRepoSpec { .. })),
            "{spec}"
        );
    }
}

// spec: CLI-297
#[test]
fn the_ssh_form_takes_any_login_name() {
    let s = parse_spec("org-12@github.com:acme/agents.git").unwrap();
    assert_eq!(s.name, "github.com/acme/agents");
    assert_eq!(s.url, "org-12@github.com:acme/agents.git");
    // ssh would read a login that starts with `-` as an option.
    assert!(split_scp_form("-x@host:o/r").is_none());
    // An `@` in an owner without a `:` is still an owner.
    assert_eq!(parse_spec("a@b/c").unwrap().owner, "a@b");
}

// spec: CLI-298
#[test]
fn a_remote_host_named_local_is_refused() {
    for spec in [
        "https://local/o/r",
        "ssh://git@local/o/r",
        "git@local:o/r",
        "https://local/o/r/tree/main/skills/x",
        "https://Local/o/r",
    ] {
        match parse_spec(spec) {
            Err(MindError::UnsafeRepoSpec { part: "host", .. }) => {}
            other => panic!("{spec}: {other:?}"),
        }
    }
    assert!(parse_spec("https://local.example/o/r").is_ok());
}

// spec: STO-104
#[test]
fn the_host_of_an_identity_is_lowercase() {
    for spec in [
        "https://GitHub.com/Acme/Lib",
        "GitHub.com/Acme/Lib",
        "git@GITHUB.com:Acme/Lib.git",
        "ssh://git@GitHub.com/Acme/Lib",
    ] {
        let s = parse_spec(spec).unwrap();
        assert_eq!(s.name, "github.com/Acme/Lib", "{spec}");
        assert_eq!(s.host, "github.com", "{spec}");
    }
    let s = parse_spec("https://GitHub.com/acme/lib/tree/main/skills/Foo").unwrap();
    assert_eq!(s.name, "github.com/acme/lib#skills/Foo");
    assert_eq!(s.url, "https://GitHub.com/acme/lib");
}

// spec: STO-105
#[test]
fn a_source_is_the_same_in_another_letter_case() {
    let source = |spec: &str| parse_spec(spec).unwrap();
    let aliased = |spec: &str, alias: &str| {
        let mut s = source(spec);
        s.apply_alias(Some(alias.to_string()));
        s
    };
    let lib = source("acme/lib");
    assert!(lib.is_same_source(&source("Acme/LIB")));
    assert!(!lib.is_same_source(&source("acme/lib2")));
    assert!(!lib.is_same_source(&source("https://git.corp/acme/lib")));
    assert!(!lib.is_same_source(&aliased("Acme/lib", "jk")));
    assert!(aliased("acme/lib", "jk").is_same_source(&aliased("Acme/lib", "jk")));
    // The path of an item link, and a local path, are names on a file system.
    let link = |path: &str| source(&format!("https://github.com/acme/lib/tree/main/{path}"));
    assert!(!link("skills/a").is_same_source(&link("skills/A")));
    assert!(!source("/src/acme/lib").is_same_source(&source("/src/Acme/lib")));

    let registry = Registry {
        sources: vec![source("Acme/Lib"), source("acme/lib")],
    };
    assert_eq!(registry.as_registered(lib).name, "github.com/acme/lib");
    let other = registry.as_registered(source("ACME/lib"));
    assert_eq!(other.name, "github.com/Acme/Lib");
    assert_eq!(other.base_identity(), other.name);
}

// spec: STO-105
#[test]
fn a_source_takes_the_letter_case_a_record_has_it_in() {
    let link = "https://github.com/acme/lib/tree/main/skills/Foo";
    let mut source = parse_spec(link).unwrap();
    source.apply_alias(Some("jk".to_string()));
    let recorded = "GitHub.com/Acme/LIB#skills/Foo@jk";
    assert!(source.is_named(&source.name) && source.is_named(recorded));
    for other in [
        "GitHub.com/Acme/LIB#skills/foo@jk",
        "GitHub.com/Acme/LIB#skills/Foo@JK",
        "GitHub.com/Acme/LIB#skills/Foo",
        "GitHub.com/Acme/LIB",
        "GitHub.com",
        "",
    ] {
        assert!(!source.is_named(other), "{other}");
    }
    source.respell(recorded);
    assert_eq!(source.name, recorded);
    assert_eq!(source.base_identity(), "GitHub.com/Acme/LIB");

    let local = parse_spec("/src/acme/lib").unwrap();
    assert!(local.is_named("local/acme/lib"));
    assert!(!local.is_named("local/Acme/lib"));
}

/// A registry of sources with these identities.
fn registry_of(names: &[&str]) -> Registry {
    let mut sources = Vec::new();
    for name in names {
        let mut source = parse_spec("owner/repo").unwrap();
        source.name = (*name).to_string();
        sources.push(source);
    }
    Registry { sources }
}

#[test]
fn a_source_argument_names_one_source_by_its_full_name() {
    // spec: CLI-320 CLI-20 CLI-231
    let mirror = "gitlab.com/github.com/a/tools";
    let link = "local/t/repo#skills/pdf[x]";
    let reg = registry_of(&["github.com/a/tools", mirror, "github.com/b/tools", link]);

    // A full name wins over the suffix of another source that it also is.
    assert_eq!(reg.select("github.com/a/tools").unwrap(), [0]);
    assert_eq!(reg.select_one("github.com/a/tools").unwrap(), 0);
    // One with a glob character of its own is not read as a glob.
    assert_eq!(reg.select(link).unwrap(), [3]);
    assert!(crate::resolve::source_matches_glob(link, link));

    // Anything shorter is a suffix: a filter takes each match, a ref none.
    assert_eq!(reg.select("a/tools").unwrap(), [0, 1]);
    assert_eq!(reg.select("*/b/*").unwrap(), [2]);
    match reg.select_one("tools").unwrap_err() {
        MindError::AmbiguousSource { query, candidates } => {
            assert_eq!(query, "tools");
            assert_eq!(candidates.len(), 3, "{candidates:?}");
        }
        other => panic!("{other:?}"),
    }
    for err in [reg.select("nope"), reg.select_one("nope").map(|i| vec![i])] {
        assert!(matches!(err, Err(MindError::SourceNotFound { .. })));
    }
    assert!(matches!(
        reg.select("[bad"),
        Err(MindError::InvalidPattern { .. })
    ));
}

// spec: STO-105
#[test]
fn an_entry_names_the_spelling_its_own_curator_manages() {
    let source = |name: &str, curator: Option<&str>| {
        let mut s = parse_spec("acme/lib").unwrap();
        s.respell(name);
        s.curated_by = curator.map(str::to_string);
        s
    };
    let (lower, upper, third) = (
        "github.com/acme/lib",
        "github.com/ACME/lib",
        "GitHub.com/acme/lib",
    );
    let registry = Registry {
        sources: vec![
            source(lower, None),
            source(upper, Some("a")),
            source(third, Some("a")),
        ],
    };
    let named = |curator: &str, entry: &str| {
        let found = registry.listed_by(curator, &source(entry, None));
        found.unwrap().name.clone()
    };
    assert_eq!(named("a", lower), upper, "the first this curator manages");
    assert_eq!(named("a", third), third, "or the one in the entry's case");
    assert_eq!(named("b", lower), lower);
    assert_eq!(named("b", "github.com/Acme/Lib"), lower);
    let other = parse_spec("acme/other").unwrap();
    assert!(registry.listed_by("a", &other).is_none());
}

// spec: CLI-310
#[test]
fn a_shorthand_prefix_mind_does_not_know_is_refused() {
    for spec in ["gh:acme/lib", "gitlab:acme/lib", "github:gh:acme/lib"] {
        assert!(
            matches!(parse_spec(spec), Err(MindError::InvalidRepoSpec { .. })),
            "{spec}"
        );
    }
    assert_eq!(parse_spec("github:acme/lib").unwrap().owner, "acme");
}

// spec: CLI-19
#[test]
fn the_ssh_url_drops_an_https_port() {
    let url = |spec: &str| parse_spec(spec).unwrap().ssh_url();
    assert_eq!(url("https://git.corp:8443/o/r"), "git@git.corp:o/r");
    assert_eq!(url("https://[::1]:8443/o/r"), "git@[::1]:o/r");
    assert_eq!(url("https://[::1]/o/r"), "git@[::1]:o/r");
}

// spec: STO-67
#[test]
fn https_url_with_userinfo_is_refused() {
    let err = parse_spec("https://token@host/o/r").unwrap_err();
    match err {
        MindError::UnsafeRepoSpec {
            part,
            value,
            reason,
            ..
        } => {
            assert_eq!(part, "host");
            assert_eq!(value, "token@host");
            assert!(
                reason.contains("credential"),
                "reason must name the credential: {reason}"
            );
        }
        other => panic!("expected UnsafeRepoSpec naming host, got {other:?}"),
    }
}

// spec: STO-67 LNK-1 LNK-4
#[test]
fn ssh_item_link_keeps_userinfo_in_url() {
    let s = parse_spec("ssh://git@host/o/r/tree/main/skills/foo").unwrap();
    assert_eq!(s.name, "host/o/r#skills/foo");
    assert_eq!(s.url, "ssh://git@host/o/r");
    assert_eq!(s.item_path.as_deref(), Some("skills/foo"));
    assert_eq!(s.base_identity(), "host/o/r");
}

// spec: STO-67
#[test]
fn ssh_userinfo_control_character_is_rejected() {
    let err = parse_spec("ssh://git\u{7}@host/o/r").unwrap_err();
    match err {
        MindError::UnsafeRepoSpec { part, reason, .. } => {
            assert_eq!(part, "host");
            assert!(
                reason.contains("control character"),
                "reason must name the control character: {reason}"
            );
        }
        other => panic!("expected UnsafeRepoSpec naming host, got {other:?}"),
    }
}

// spec: STO-67
// The "split on the LAST `@`" clause, driven with an authority that has
// MORE than one `@`: a userinfo that itself contains an `@` (an email-shaped
// login, e.g. `user@corp.example`) must not be mistaken for the host. A
// first-`@` split would yield host `corp.example@git.host`, which then fails
// host validation (`@` is refused in `host`, STO-64); a last-`@` split
// yields the real host.
#[test]
fn ssh_authority_splits_on_the_last_at_not_the_first() {
    let s = parse_spec("ssh://user@corp.example@git.host/o/r").unwrap();
    assert_eq!(
        s.host, "git.host",
        "the host is the part after the LAST '@'"
    );
    assert_eq!(s.name, "git.host/o/r");
    assert_eq!(
        s.url, "ssh://user@corp.example@git.host/o/r",
        "the FULL authority (both '@'s) must stay in url so git clone authenticates"
    );
}

// spec: STO-67
// The "empty userinfo" leg of the userinfo validation. Only the control
// character leg was previously driven.
#[test]
fn ssh_empty_userinfo_is_rejected() {
    let err = parse_spec("ssh://@host/o/r").unwrap_err();
    match err {
        MindError::UnsafeRepoSpec {
            part,
            value,
            reason,
            ..
        } => {
            assert_eq!(part, "host");
            assert_eq!(value, "@host", "value is the FULL authority");
            assert!(
                reason.contains("empty"),
                "reason must name the empty userinfo: {reason}"
            );
        }
        other => panic!("expected UnsafeRepoSpec naming host, got {other:?}"),
    }
}

// spec: STO-67 CLI-204
// "The part after the split is the identity host (validated with the same
// rules as any other host, CLI-204)": the userinfo split must not become a
// bypass of host validation. Each case is a host that CLI-204/STO-64
// refuses, reached only through the ssh-userinfo branch.
#[test]
fn ssh_host_after_userinfo_is_still_validated_like_any_other_host() {
    for (spec, expect_reason) in [
        // An empty host (`ssh://git@/o/r`) after a legal userinfo.
        ("ssh://git@/o/r", "is empty"),
        // `#` is refused in host (STO-64).
        ("ssh://git@ho#st/o/r", "'#'"),
        // A path separator cannot appear in a single host component.
        ("ssh://git@ho\\st/o/r", "contains a path separator"),
        // A traversing host component.
        ("ssh://git@../o/r", "is a relative path component"),
    ] {
        match parse_spec(spec) {
            Err(MindError::UnsafeRepoSpec { part, reason, .. }) => {
                assert_eq!(part, "host", "{spec} must be refused on the host part");
                assert!(
                    reason.contains(expect_reason),
                    "{spec}: reason must be {expect_reason:?}, got {reason:?}"
                );
            }
            other => panic!("{spec} must be refused as an unsafe host, got {other:?}"),
        }
    }
}

// spec: STO-67 STO-11
// "feeds the source's identity and clone path (STO-11)": the userinfo must
// never reach disk as a directory name.
#[test]
fn ssh_userinfo_never_reaches_the_clone_path() {
    let (base, paths) = tmp_paths_src();
    let s = parse_spec("ssh://git@git.host/o/r").unwrap();
    let dir = s.clone_dir(&paths);
    let shown = dir.display().to_string();
    assert!(
        !shown.contains("git@"),
        "the clone path must not embed the userinfo: {shown}"
    );
    assert!(
        dir.ends_with("git.host/o/r"),
        "clone path must be sources/<host>/<owner>/<repo>: {shown}"
    );
    let _ = std::fs::remove_dir_all(&base);
}

// spec: STO-67
// The credential refusal must fire for EVERY non-ssh scheme, and it must
// fire BEFORE the item-link branch: a deep URL carrying a token is the most
// likely way a credential would be pasted in, and it must not slip through
// as a `BadItemLink` (or worse, be accepted).
#[test]
fn non_ssh_userinfo_is_refused_for_every_scheme_including_deep_links() {
    for spec in [
        "https://token@host/o/r",
        "http://user:pw@host/o/r",
        "git://token@host/o/r",
        // Deep item-link URLs: refused before parse_item_link runs.
        "https://token@host/o/r/tree/main/skills/foo",
        "http://user:pw@host/o/r/blob/main/skills/foo/SKILL.md",
    ] {
        match parse_spec(spec) {
            Err(MindError::UnsafeRepoSpec {
                part,
                value,
                reason,
                ..
            }) => {
                assert_eq!(part, "host", "{spec}");
                assert!(
                    value.contains('@'),
                    "{spec}: value must be the full authority, got {value:?}"
                );
                assert!(
                    reason.contains("credential"),
                    "{spec}: reason must name the credential, got {reason:?}"
                );
            }
            other => panic!("{spec} must be refused as an embedded credential, got {other:?}"),
        }
    }
}

#[test]
fn parses_local_path() {
    let s = parse_spec("/home/user/dev/agents").unwrap();
    assert_eq!(s.host, "local");
    assert_eq!(s.owner, "dev"); // parent directory becomes the owner
    assert_eq!(s.repo, "agents");
    assert_eq!(s.name, "local/dev/agents");
    assert_eq!(s.url, "/home/user/dev/agents");
}

// CLI-204: the `host`, `owner`, and `repo` parts are both identity segments
// and clone-path components, so a part that is not a single safe path
// component is refused at parse time. The SSH form is the sharp edge: it
// splits only on the first `:`, so without the check `host` absorbs
// arbitrary path and marker characters.
// spec: CLI-204
#[test]
fn rejects_unsafe_identity_parts() {
    let cases = [
        // A traversing host escapes the sources tree at clone/remove time.
        ("git@../../elsewhere:owner/repo", "host"),
        ("git@..:owner/repo", "host"),
        // A host with a `/` forges extra identity segments.
        ("git@evil/host:owner/repo", "host"),
        // A host with `@` is what makes the ssh form ambiguous.
        ("git@github.com/acme/agents@x:o/r", "host"),
        ("git@evil#frag:owner/repo", "host"),
        // A traversing owner escapes one level up.
        ("github:../x", "owner"),
        // A bidi override or zero-width character would print differently
        // from what is stored.
        ("https://github.com/ac\u{202e}me/repo", "owner"),
        ("https://github.com/acme/re\u{200b}po", "repo"),
    ];
    for (spec, part) in cases {
        match parse_spec(spec) {
            Err(MindError::UnsafeRepoSpec { part: p, .. }) => {
                assert_eq!(p, part, "{spec}: wrong part named")
            }
            other => panic!("{spec}: expected UnsafeRepoSpec on {part}, got {other:?}"),
        }
    }
}

// CLI-204: the refusal names the rejected part with its control or invisible
// characters escaped, so the message neither runs an escape sequence nor hides
// the character it is refusing.
// spec: CLI-204
#[test]
fn unsafe_identity_refusal_shows_the_bad_characters_escaped() {
    for (spec, shown) in [
        ("https://github.com/ac\u{202e}me/repo", "ac\\u{202e}me"),
        ("github:\x1b[31mo/r", "\\u{1b}[31mo"),
    ] {
        let err = parse_spec(spec).expect_err(spec).to_string();
        assert!(err.contains(shown), "{spec:?}: {err}");
        assert!(
            !crate::sanitize::has_blocked_chars(&err),
            "{spec:?}: raw character in {err:?}"
        );
    }
}

// CLI-265: a scheme other than git's network transports is refused, since
// spec: CLI-267
#[test]
fn network_host_must_be_a_hostname() {
    for bad in [
        "https://evil.example?.corp.example/acme/repo",
        "https://evil.example%2f.corp.example/acme/repo",
        "https://evil example/acme/repo",
        "https://host:80x/acme/repo",
        "https://[::1/acme/repo",
        "git@evil.example?.corp.example:acme/repo",
        "https://github.com/acme?/repo",
        "https://github.com/acme/repo?x",
    ] {
        match parse_spec(bad) {
            Err(MindError::UnsafeRepoSpec { .. }) => {}
            other => panic!("{bad:?} must be refused, got {other:?}"),
        }
    }
    for good in [
        "https://github.com/acme/repo",
        "https://git.corp.example:8443/acme/repo",
        "ssh://git@git_host.corp/acme/repo",
        "https://[::1]:8080/acme/repo",
        "https://[fe80::1]/acme/repo",
        "git@github.com:acme/repo.git",
    ] {
        assert!(parse_spec(good).is_ok(), "{good:?} must parse");
    }
    // A local path may still name a directory with a `?` in it.
    assert!(parse_spec("/src/what?/agents").is_ok());
}

// `git clone` would run a remote helper (`ext::` runs a shell command).
// spec: CLI-265
#[test]
fn rejects_a_scheme_git_would_run_as_a_remote_helper() {
    let cases = [
        (
            "ext::sh -c 'touch pwned'://h/o/r",
            "ext::sh -c 'touch pwned'",
        ),
        ("foo::bar://h/o/r", "foo::bar"),
        ("ftp://h/o/r", "ftp"),
        ("fd::3://h/o/r", "fd::3"),
    ];
    for (spec, want) in cases {
        match parse_spec(spec) {
            Err(e @ MindError::UnsupportedRepoScheme { .. }) => {
                let MindError::UnsupportedRepoScheme { scheme, .. } = &e else {
                    unreachable!()
                };
                assert_eq!(scheme, want, "{spec}");
                assert_eq!(e.kind(), "unsupported-repo-scheme");
            }
            other => panic!("{spec}: expected UnsupportedRepoScheme, got {other:?}"),
        }
    }
}

// spec: POL-70
#[test]
fn insecure_scheme_names_only_cleartext_transports() {
    let scheme = |spec: &str| {
        parse_spec(spec)
            .unwrap()
            .insecure_scheme()
            .map(str::to_string)
    };
    assert_eq!(scheme("http://example.com/o/r").as_deref(), Some("http"));
    assert_eq!(scheme("HTTP://example.com/o/r").as_deref(), Some("http"));
    assert_eq!(scheme("git://example.com/o/r").as_deref(), Some("git"));
    for safe in [
        "https://example.com/o/r",
        "ssh://git@example.com/o/r",
        "git+ssh://example.com/o/r",
        "git@example.com:o/r",
        "acme/agents",
        "/srv/mirrors/agents",
        "file:///srv/mirrors/agents",
    ] {
        assert_eq!(scheme(safe), None, "{safe}");
    }
}

// spec: CLI-265
#[test]
fn accepts_git_network_transport_schemes() {
    for spec in [
        "https://github.com/o/r",
        "HTTPS://github.com/o/r",
        "http://example.com/o/r",
        "ssh://git@github.com/o/r",
        "git://example.com/o/r",
        "git+ssh://example.com/o/r",
        "ssh+git://example.com/o/r",
    ] {
        let s = parse_spec(spec).unwrap_or_else(|e| panic!("{spec}: {e}"));
        assert_eq!(s.owner, "o", "{spec}");
        assert_eq!(s.repo, "r", "{spec}");
    }
}

// STO-72: a traversing local path used to reach `rejects_unsafe_identity_parts`
// above (`/src/parent/..` derived a literal `repo = ".."`, refused by
// CLI-204). Absolutizing BEFORE identity derivation resolves the `..`
// lexically first, so the derived `repo` is the real final path component
// and is never `..` in the first place: this is a strictly safer outcome
// (no traversal syntax ever reaches identity derivation at all), not a
// regression of CLI-204's protection.
// spec: STO-72
#[test]
fn absolutize_resolves_parent_dir_lexically_before_identity_derivation() {
    let s = parse_spec("/src/parent/..").expect(
        "STO-72: the '..' is resolved away before repo/owner derivation, so this now parses",
    );
    assert_eq!(s.url, "/src", "the '..' must be resolved lexically");
    assert_eq!(s.repo, "src");
}

// spec: STO-72
#[test]
fn absolutize_against_joins_relative_paths_onto_the_given_base() {
    let base = Path::new("/some/base/dir");
    assert_eq!(
        absolutize_against(base, "./foo"),
        "/some/base/dir/foo",
        "a './' path joins onto base"
    );
    assert_eq!(
        absolutize_against(base, "../foo"),
        "/some/base/foo",
        "a '../' path resolves one level up from base"
    );
    assert_eq!(
        absolutize_against(base, "/abs/path"),
        "/abs/path",
        "an already-absolute path is left unchanged (base is not joined)"
    );
    assert_eq!(
        absolutize_against(base, "a/./b/../c"),
        "/some/base/dir/a/c",
        "internal '.'/'..' components are resolved too"
    );
}

// spec: STO-72
#[test]
fn absolutize_against_keeps_a_leading_parent_dir_with_nothing_to_cancel() {
    // A '..' at the very start of an absolute path has nothing to pop
    // against (the root itself), so it is kept rather than panicking or
    // silently discarded; the caller (parse_spec) then fails cleanly at the
    // "repo is empty" check rather than escaping anywhere.
    let base = Path::new("/");
    assert_eq!(absolutize_against(base, "../.."), "/../..");
}

// STO-72: the regression fix's own headline example -- a relative `./foo`
// spec must derive its owner from the REAL parent directory (whatever the
// test process's actual cwd happens to be), not the literal `.` in the
// spec string collapsing to the `local` placeholder (`local/local/foo`).
// Reads (never mutates) the real cwd, so this is safe under parallel tests.
// spec: STO-72
#[test]
fn relative_dot_slash_local_path_does_not_double_the_local_owner() {
    let cwd = std::env::current_dir().expect("must read cwd");
    let parent_name = cwd
        .file_name()
        .expect("cwd must have a basename")
        .to_string_lossy()
        .into_owned();
    let s = parse_spec("./foo").expect("a relative local path must still parse");
    assert_eq!(s.repo, "foo");
    assert_eq!(
        s.owner, parent_name,
        "owner must be the real parent directory name, not the 'local' placeholder"
    );
    assert_eq!(s.name, format!("local/{parent_name}/foo"));
    assert_eq!(s.url, cwd.join("foo").to_string_lossy());
}

// spec: STO-72
// The `../rel/path` leg of the same rule (only `./foo` was driven). A
// `../` spec is the one that most obviously breaks after a `cd`, and its
// owner must come from the real grandparent directory -- again never the
// `local` placeholder that the literal `..` segment used to collapse to.
#[test]
fn relative_parent_dir_local_path_derives_owner_from_the_real_grandparent() {
    let cwd = std::env::current_dir().expect("must read cwd");
    let parent = cwd.parent().expect("cwd must have a parent");
    let grandparent_name = parent
        .file_name()
        .expect("parent must have a basename")
        .to_string_lossy()
        .into_owned();
    let s = parse_spec("../foo").expect("a '../' local path must parse");
    assert_eq!(s.repo, "foo");
    assert_eq!(
        s.owner, grandparent_name,
        "owner must be the real grandparent directory, not the 'local' placeholder"
    );
    assert_eq!(s.name, format!("local/{grandparent_name}/foo"));
    assert_eq!(
        s.url,
        parent.join("foo").to_string_lossy(),
        "the persisted url must be the absolute resolution, not the literal '../foo'"
    );
}

// spec: STO-97
// A `~` that no shell expanded: quoted, in a `mind.toml`, or typed into the
// TUI. `~/agents` used to read as the GitHub repo `agents` of an owner `~`.
#[test]
fn a_home_relative_spec_is_a_local_path() {
    let home = crate::settings::Env
        .home_dir()
        .expect("must have a home directory");
    let in_home = |path: &str| lexically_normalize(&home.join(path));
    for (spec, url) in [
        ("~", in_home("")),
        ("~/", in_home("")),
        ("~/agents", in_home("agents")),
        ("~/dev/./x/../agents/", in_home("dev/agents")),
        ("file://~/agents", in_home("agents")),
    ] {
        let s = parse_spec(spec).unwrap_or_else(|e| panic!("{spec}: {e}"));
        assert_eq!((s.host.as_str(), &s.url), ("local", &url), "{spec}");
        assert_eq!(s.name, parse_spec(&url).unwrap().name, "{spec}");
    }

    let s = parse_spec("file://~/agents/tree/main/skills/greet").expect("an item link");
    assert_eq!(s.url, in_home("agents"));
    assert_eq!(s.item_path.as_deref(), Some("skills/greet"));

    // Only a leading `~` component is the home directory.
    let s = parse_spec("./~/agents").expect("a directory named '~'");
    assert_eq!(s.url, absolutize("./~/agents"));
}

// spec: STO-97
#[test]
fn a_bare_dot_or_dot_dot_is_a_local_path() {
    for spec in [".", ".."] {
        assert!(is_relative_local_spec(spec), "{spec}");
        let s = parse_spec(spec).unwrap_or_else(|e| panic!("{spec}: {e}"));
        assert_eq!((s.host.as_str(), s.url), ("local", absolutize(spec)));
    }
}

// spec: STO-72 LNK-4
// The third form STO-72 names: "the local branch of a `file://` item link".
// This branch has its OWN absolutize call (a separate code path from the
// bare local-path branch), and nothing drove it: a relative `file://` link
// must persist an absolute `url` and derive its owner from the real parent,
// while still carrying the item-link identity suffix.
#[test]
fn relative_file_url_item_link_is_absolutized_before_identity_derivation() {
    let cwd = std::env::current_dir().expect("must read cwd");
    let parent_name = cwd
        .file_name()
        .expect("cwd must have a basename")
        .to_string_lossy()
        .into_owned();
    let s = parse_spec("file://./foo/tree/main/skills/greet")
        .expect("a relative file:// item link must parse");
    assert_eq!(s.repo, "foo");
    assert_eq!(
        s.owner, parent_name,
        "owner must be the real parent directory, not the 'local' placeholder"
    );
    assert_eq!(s.name, format!("local/{parent_name}/foo#skills/greet"));
    assert_eq!(s.item_path.as_deref(), Some("skills/greet"));
    assert_eq!(
        s.url,
        cwd.join("foo").to_string_lossy(),
        "the link's repo url must be absolutized, not the literal './foo'"
    );
}

// CLI-204/STO-64: `@` stays legal in `owner` only. A local path may
// legitimately carry it there (`/src/proj@v2/agents`), and it collides with
// nothing: the `@<alias>` identity suffix (STO-58) only ever appends to
// `repo`, never `owner`. This is the case that motivated allowing the
// character at all, so it must not regress.
// spec: CLI-204
// spec: STO-64
#[test]
fn at_marker_is_allowed_in_owner_only() {
    let s = parse_spec("/src/proj@v2/agents").unwrap();
    assert_eq!(s.owner, "proj@v2");
    assert_eq!(s.base_identity(), "local/proj@v2/agents");
}

// LNK-16: the same collision one segment over. A link identity is
// `host/owner/repo#<item_path>` and an alias appends `@<alias>` to the whole
// thing, so an unaliased link to `skills/foo@bar` and an `@bar`-aliased link
// to `skills/foo` would compute the same identity and clone dir.
// spec: LNK-16
#[test]
fn at_and_hash_are_rejected_in_an_item_link_path() {
    // `@` is reachable in both link forms.
    for url in [
        "https://github.com/acme/repo/tree/main/skills/foo@bar",
        "file:///src/acme/repo/tree/main/skills/foo@bar",
    ] {
        match parse_spec(url) {
            Err(MindError::BadItemLink { reason, .. }) => assert!(
                reason.contains("identity markers"),
                "{url}: reason should name the marker rule, got {reason:?}"
            ),
            other => panic!("{url}: expected BadItemLink, got {other:?}"),
        }
    }
    // `#` reaches `item_path` only through the `file://` form: a remote URL
    // strips everything from the first `#` as a pasted browser fragment
    // (LNK-1), so it never becomes part of the path.
    match parse_spec("file:///src/acme/repo/tree/main/skills/foo#bar") {
        Err(MindError::BadItemLink { .. }) => {}
        other => panic!("expected BadItemLink for a `#` in a local link path, got {other:?}"),
    }
    let stripped = parse_spec("https://github.com/acme/repo/tree/main/skills/foo#bar").unwrap();
    assert_eq!(
        stripped.name, "github.com/acme/repo#skills/foo",
        "a remote URL's fragment is stripped, not smuggled into the path"
    );

    // A path free of markers is still accepted.
    let ok = parse_spec("https://github.com/acme/repo/tree/main/skills/foo").unwrap();
    assert_eq!(ok.name, "github.com/acme/repo#skills/foo");
}

// LNK-17: `.` segments are dropped before the path becomes identity, so a
// `./`-variant URL parses to the same instance as the plain form instead
// of registering a duplicate for the same on-disk skill.
// spec: LNK-17
#[test]
fn curdir_segments_normalize_out_of_an_item_link_path() {
    let plain = parse_spec("https://github.com/acme/repo/tree/main/skills/foo").unwrap();
    for url in [
        "https://github.com/acme/repo/tree/main/./skills/foo",
        "https://github.com/acme/repo/tree/main/skills/./foo",
        "https://github.com/acme/repo/tree/main/./skills/./foo",
        "https://github.com/acme/repo/blob/main/skills/./foo/SKILL.md",
    ] {
        let s = parse_spec(url).unwrap();
        assert_eq!(
            s.name, plain.name,
            "{url}: must normalize to the plain instance identity"
        );
        assert_eq!(s.item_path.as_deref(), Some("skills/foo"), "{url}");
    }
    // A path that is nothing but `.` segments has no item path left.
    match parse_spec("https://github.com/acme/repo/tree/main/./.") {
        Err(MindError::BadItemLink { reason, .. }) => assert!(
            reason.contains("missing the item path"),
            "an all-dots path must report a missing item path, got {reason:?}"
        ),
        other => panic!("expected BadItemLink for an all-dots path, got {other:?}"),
    }
}

// STO-64: `@` and `#` are now rejected in `repo` -- both collide with an
// identity suffix (`@<alias>`, STO-58) and/or the clone-dir leaf (STO-59),
// and `#` also collides with the item-link marker (LNK-4). Driven through
// `parse_spec` so the identity is built exactly as production builds it.
// spec: STO-64
#[test]
fn at_and_hash_are_rejected_in_repo() {
    match parse_spec("/src/parent/blessed@evil") {
        Err(MindError::UnsafeRepoSpec { part, value, .. }) => {
            assert_eq!(part, "repo");
            assert_eq!(value, "blessed@evil");
        }
        other => panic!("expected UnsafeRepoSpec on repo, got {other:?}"),
    }
    match parse_spec("/src/parent/blessed#evil") {
        Err(MindError::UnsafeRepoSpec { part, value, .. }) => {
            assert_eq!(part, "repo");
            assert_eq!(value, "blessed#evil");
        }
        other => panic!("expected UnsafeRepoSpec on repo, got {other:?}"),
    }
    // Same via the SSH form, where repo is the segment after the ':owner/'.
    match parse_spec("git@github.com:owner/blessed@evil") {
        Err(MindError::UnsafeRepoSpec { part, .. }) => assert_eq!(part, "repo"),
        other => panic!("expected UnsafeRepoSpec on repo, got {other:?}"),
    }
}

// STO-64: `#` is now rejected in `owner` too -- it would land before the
// repo segment and confuse `#`-splitting in item refs and hook targets.
// spec: STO-64
#[test]
fn hash_is_rejected_in_owner() {
    match parse_spec("github:evil#owner/repo") {
        Err(MindError::UnsafeRepoSpec { part, value, .. }) => {
            assert_eq!(part, "owner");
            assert_eq!(value, "evil#owner");
        }
        other => panic!("expected UnsafeRepoSpec on owner, got {other:?}"),
    }
}

// STO-64: the regression this tightening closes. Before the fix, `repo`
// permitted `@`/`#`, so a repo directory literally named `foo@bar` (an
// unaliased meld) and a repo `foo` melded with an identity alias `bar`
// (`meld --namespace bar`) produced the exact SAME `compute_name()` identity
// (`local/<owner>/foo@bar`) AND the exact same `clone_dir()` leaf
// (`foo@bar`) -- two genuinely different sources would collide in the
// registry (the second treated as a re-meld of the first) and share one
// clone on disk. This test pins the fix: the two no longer coincide,
// because the literal `@` in the directory name is now refused before a
// `Source` is ever built.
// spec: STO-64
#[test]
fn distinct_sources_no_longer_collide_on_repo_at_alias_suffix() {
    let (base, paths) = tmp_paths_src();

    // A remote repo whose name literally contains `@bar` (host != "local",
    // so clone_dir takes the cloned-tree branch rather than the linked
    // working-tree shortcut, engaging the same identity/clone-leaf code
    // as the `--namespace bar` case below).
    let literal = parse_spec("https://forge.example.com/owner/foo@bar");
    // An ordinary repo `foo`, meant to be melded with `--namespace bar` (which
    // appends `@bar` to build the SAME identity/clone leaf the literal
    // repo name would have produced, had it been allowed through).
    let mut aliased =
        parse_spec("https://forge.example.com/owner/foo").expect("plain repo must parse");
    aliased.apply_alias(Some("bar".into()));

    match literal {
        Err(MindError::UnsafeRepoSpec { part, .. }) => {
            assert_eq!(
                part, "repo",
                "a literal `@` in the repo name must be refused as an unsafe repo part"
            );
        }
        Ok(s) => panic!(
            "unfixed behavior: a repo named `foo@bar` parsed successfully to identity \
                 {:?} (clone dir {:?}), colliding with the aliased instance's identity {:?} \
                 (clone dir {:?}) -- this is the exact collision STO-64 closes",
            s.compute_name(),
            s.clone_dir(&paths),
            aliased.compute_name(),
            aliased.clone_dir(&paths)
        ),
        other => panic!("expected UnsafeRepoSpec on repo, got {other:?}"),
    }

    // The aliased instance itself is unaffected: it still builds the
    // `@bar`-suffixed identity and clone leaf normally.
    assert_eq!(aliased.compute_name(), "forge.example.com/owner/foo@bar");
    assert!(
        aliased
            .clone_dir(&paths)
            .ends_with("forge.example.com/owner/foo@bar")
    );

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn rejects_garbage_specs() {
    for bad in ["", "noslash", "trailing/", "/leading-only-after-strip"] {
        // "/..." is treated as a local path, so only the truly empty/oneword cases error.
        if bad.starts_with('/') {
            continue;
        }
        assert!(parse_spec(bad).is_err(), "expected error for {bad:?}");
    }
}

#[test]
fn ssh_url_uses_the_git_at_form() {
    // spec: CLI-19
    let s = parse_spec("james/agents").unwrap();
    assert_eq!(s.ssh_url(), "git@github.com:james/agents");
}

#[test]
fn prefer_ssh_rewrites_https_remotes_only() {
    // spec: CLI-19
    // https shorthand -> ssh, and the rewrite persists on the source.
    let mut s = parse_spec("james/agents").unwrap();
    s.prefer_ssh(true);
    assert_eq!(s.url, "git@github.com:james/agents");

    // An explicit git@ URL is already SSH: unchanged.
    let mut g = parse_spec("git@github.com:foo/bar.git").unwrap();
    let before = g.url.clone();
    g.prefer_ssh(true);
    assert_eq!(g.url, before);

    // A local path is never rewritten.
    let mut l = parse_spec("/tmp/x").unwrap();
    let lbefore = l.url.clone();
    l.prefer_ssh(true);
    assert_eq!(l.url, lbefore);

    // prefer_ssh = false is a no-op: the https URL is kept.
    let mut h = parse_spec("james/agents").unwrap();
    h.prefer_ssh(false);
    assert_eq!(h.url, "https://github.com/james/agents");
}

#[test]
fn prefer_ssh_rewrites_plain_http_url() {
    // spec: DSC-66 - an http:// (non-TLS) remote is rewritten to the SSH
    // form under prefer_ssh, the same as an https:// remote. Previously only
    // https:// was handled; an http://host/owner/repo URL was passed through
    // unchanged, leaving the same injection surface.
    let mut s = parse_spec("https://example.com/owner/repo").unwrap();
    // Manually set an http:// URL to simulate a plain-HTTP remote.
    s.url = "http://example.com/owner/repo".to_string();
    s.host = "example.com".to_string();
    s.prefer_ssh(true);
    assert_eq!(
        s.url, "git@example.com:owner/repo",
        "http:// remote must be rewritten to SSH form under prefer_ssh"
    );

    // http:// with prefer_ssh=false: unchanged.
    let mut s2 = parse_spec("https://example.com/owner/repo").unwrap();
    s2.url = "http://example.com/owner/repo".to_string();
    s2.host = "example.com".to_string();
    s2.prefer_ssh(false);
    assert_eq!(
        s2.url, "http://example.com/owner/repo",
        "prefer_ssh=false must leave an http:// URL unchanged"
    );
}

// spec: CLI-61, CLI-176
#[test]
fn compare_url_github_com_produces_correct_link() {
    // (a) github.com https remote -> same URL as before
    let gh = parse_spec("foo/bar").unwrap();
    assert_eq!(
        gh.compare_url("aaaa", "bbbb").as_deref(),
        Some("https://github.com/foo/bar/compare/aaaa...bbbb")
    );
}

#[test]
fn compare_url_ghes_host_produces_same_shape() {
    // (b) GitHub Enterprise Server (any https host) -> same /compare/ shape on that host
    let ghes = parse_spec("https://github.example.com/acme/tools").unwrap();
    assert_eq!(
        ghes.compare_url("deadbeef", "cafebabe").as_deref(),
        Some("https://github.example.com/acme/tools/compare/deadbeef...cafebabe")
    );
    // Also verify a non-GitHub corporate forge host (neutral hostname -> GitHub shape)
    let corp = parse_spec("https://git.corp.internal/devtools/scripts").unwrap();
    assert_eq!(
        corp.compare_url("old", "new").as_deref(),
        Some("https://git.corp.internal/devtools/scripts/compare/old...new")
    );
}

// spec: CLI-188
#[test]
fn compare_url_gitlab_hosts_yield_none() {
    // gitlab.com and a self-hosted instance both use /-/compare/, not /compare/
    let gl = parse_spec("https://gitlab.com/org/project").unwrap();
    assert_eq!(gl.compare_url("aaaa", "bbbb"), None, "gitlab.com");

    let self_hosted = parse_spec("https://gitlab.corp.example.com/org/project").unwrap();
    assert_eq!(
        self_hosted.compare_url("aaaa", "bbbb"),
        None,
        "self-hosted gitlab"
    );
}

// spec: CLI-188
#[test]
fn compare_url_bitbucket_hosts_yield_none() {
    // bitbucket.org uses /branches/compare/, not /compare/
    let bb = parse_spec("https://bitbucket.org/org/repo").unwrap();
    assert_eq!(bb.compare_url("aaaa", "bbbb"), None, "bitbucket.org");
}

#[test]
fn compare_url_ssh_remote_yields_none() {
    // (c) SSH remotes have no web host to link to
    let ssh = parse_spec("git@github.com:foo/bar.git").unwrap();
    assert_eq!(ssh.compare_url("aaaa", "bbbb"), None);
}

#[test]
fn compare_url_local_path_yields_none() {
    // (d) local/file paths have no web host to link to
    let local = parse_spec("/home/user/dev/agents").unwrap();
    assert_eq!(local.compare_url("aaaa", "bbbb"), None);
    let file_url = parse_spec("file:///home/user/dev/agents").unwrap();
    assert_eq!(file_url.compare_url("aaaa", "bbbb"), None);
}

// ---- browse_url (HOOK-24) ----
//
// Same host guard as compare_url (CLI-176, CLI-188): https GitHub-shaped
// hosts yield a /tree/<commit> URL; gitlab/bitbucket, SSH, and local paths
// yield None.

// spec: HOOK-24
#[test]
fn browse_url_github_com_produces_tree_link() {
    let gh = parse_spec("foo/bar").unwrap();
    assert_eq!(
        gh.browse_url("abc1234").as_deref(),
        Some("https://github.com/foo/bar/tree/abc1234")
    );
}

// spec: HOOK-24
#[test]
fn browse_url_ghes_host_produces_same_shape() {
    // GitHub Enterprise Server and neutral forge hosts use the same /tree/ shape.
    let ghes = parse_spec("https://github.example.com/acme/tools").unwrap();
    assert_eq!(
        ghes.browse_url("deadbeef").as_deref(),
        Some("https://github.example.com/acme/tools/tree/deadbeef")
    );
    let corp = parse_spec("https://git.corp.internal/devtools/scripts").unwrap();
    assert_eq!(
        corp.browse_url("cafebabe").as_deref(),
        Some("https://git.corp.internal/devtools/scripts/tree/cafebabe")
    );
}

// spec: HOOK-24
#[test]
fn browse_url_gitlab_hosts_yield_none() {
    let gl = parse_spec("https://gitlab.com/org/project").unwrap();
    assert_eq!(gl.browse_url("abc1234"), None, "gitlab.com");

    let self_hosted = parse_spec("https://gitlab.corp.example.com/org/project").unwrap();
    assert_eq!(
        self_hosted.browse_url("abc1234"),
        None,
        "self-hosted gitlab"
    );
}

// spec: HOOK-24
#[test]
fn browse_url_bitbucket_hosts_yield_none() {
    let bb = parse_spec("https://bitbucket.org/org/repo").unwrap();
    assert_eq!(bb.browse_url("abc1234"), None, "bitbucket.org");
}

// spec: HOOK-24
#[test]
fn browse_url_ssh_remote_yields_none() {
    let ssh = parse_spec("git@github.com:foo/bar.git").unwrap();
    assert_eq!(ssh.browse_url("abc1234"), None);
}

// spec: HOOK-24
#[test]
fn browse_url_local_path_yields_none() {
    let local = parse_spec("/home/user/dev/agents").unwrap();
    assert_eq!(local.browse_url("abc1234"), None);
    let file_url = parse_spec("file:///home/user/dev/agents").unwrap();
    assert_eq!(file_url.browse_url("abc1234"), None);
}

// spec: HOOK-24
// End-to-end: a real github-shaped Source's derived browse_url, fed through
// the real consent-disclosure builder, must render the exact commit-pinned
// `Browse:` line. This closes the seam the isolated unit tests leave open:
// browse_url derivation is tested against a Source, and disclosure_text is
// tested against a hardcoded URL string, but nothing proves the value that
// browse_url actually produces is the value the disclosure renders.
#[test]
fn browse_url_renders_pinned_tree_line_in_consent_disclosure() {
    let gh = parse_spec("foo/bar").unwrap();
    let commit = "abc1234";
    let url = gh.browse_url(commit);
    assert_eq!(
        url.as_deref(),
        Some("https://github.com/foo/bar/tree/abc1234"),
        "precondition: github source derives a tree URL"
    );

    let text = crate::hook::disclosure_text(
        "github.com/foo/bar",
        "main",
        commit,
        "/home/user/.mind/sources/github.com/foo/bar",
        "make install",
        None,
        url.as_deref(),
    );
    assert!(
        text.contains("  Browse:    https://github.com/foo/bar/tree/abc1234\n"),
        "consent disclosure must render the derived commit-pinned browse line; got: {text}"
    );
}

// spec: HOOK-24
// The mirror of the above for a source that yields no browse URL: a local
// path's `None` must flow through the disclosure builder and suppress the
// Browse line entirely (only the clone path is shown).
#[test]
fn browse_url_none_suppresses_browse_line_in_consent_disclosure() {
    let local = parse_spec("/home/user/dev/agents").unwrap();
    let url = local.browse_url("abc1234");
    assert_eq!(url, None, "precondition: local path derives no browse URL");

    let text = crate::hook::disclosure_text(
        "/home/user/dev/agents",
        "local",
        "abc1234",
        "/home/user/dev/agents",
        "make install",
        None,
        url.as_deref(),
    );
    assert!(
        !text.contains("Browse:"),
        "a None browse_url must suppress the Browse line end-to-end; got: {text}"
    );
}

#[test]
fn pin_serde_round_trips() {
    // spec: STO-18
    // Each Pin variant must serialize to a tagged JSON object and deserialize
    // back losslessly.  Also verifies that a missing `pin` field (older
    // sources.json) deserializes as DefaultBranch.
    let cases = [
        (Pin::DefaultBranch, r#"{"kind":"default-branch"}"#),
        (
            Pin::FollowBranch("main".into()),
            r#"{"kind":"follow-branch","value":"main"}"#,
        ),
        (Pin::Tag("v1.0".into()), r#"{"kind":"tag","value":"v1.0"}"#),
        (
            Pin::Ref("abc1234".into()),
            r#"{"kind":"ref","value":"abc1234"}"#,
        ),
    ];
    for (pin, expected_json) in &cases {
        let json = serde_json::to_string(pin).unwrap();
        assert_eq!(json, *expected_json, "serialization mismatch for {pin:?}");
        let roundtripped: Pin = serde_json::from_str(&json).unwrap();
        assert_eq!(roundtripped, *pin, "round-trip failed for {pin:?}");
    }
    // Missing pin field in a Source's JSON -> DefaultBranch default.
    let src_json = r#"{
            "name":"local/a/b","url":"/a/b","host":"local","owner":"a","repo":"b"
        }"#;
    let src: Source = serde_json::from_str(src_json).unwrap();
    assert_eq!(
        src.pin,
        Pin::DefaultBranch,
        "absent pin should default to DefaultBranch"
    );
}

#[test]
fn flat_skills_round_trips_and_defaults_false() {
    // spec: STO-44
    // The consumer `--flat-skills` override persists on the source and
    // round-trips; an older sources.json with no field deserializes as false.
    let mut s = parse_spec("acme/tools").unwrap();
    assert!(!s.flat_skills, "default must be false");
    s.flat_skills = true;
    let json = serde_json::to_string(&s).unwrap();
    let back: Source = serde_json::from_str(&json).unwrap();
    assert!(back.flat_skills, "flat_skills=true must round-trip");

    // Absent in an older sources.json => false.
    let legacy = r#"{
            "name":"local/a/b","url":"/a/b","host":"local","owner":"a","repo":"b"
        }"#;
    let src: Source = serde_json::from_str(legacy).unwrap();
    assert!(!src.flat_skills, "absent flat_skills must default to false");
}

#[test]
fn install_hook_fields_round_trip_and_default_absent() {
    // spec: HOOK-31, HOOK-55
    // Older sources.json without any hook fields => legacy fields None, install_hooks empty.
    let src_json = r#"{
            "name":"local/a/b","url":"/a/b","host":"local","owner":"a","repo":"b"
        }"#;
    let src: Source = serde_json::from_str(src_json).unwrap();
    assert_eq!(
        src.install_hook, None,
        "absent install_hook should default to None"
    );
    assert_eq!(
        src.install_hook_commit, None,
        "absent install_hook_commit should default to None"
    );
    assert!(
        src.install_hooks.is_empty(),
        "absent install_hooks should default to empty"
    );

    // A source carrying the legacy fields can be deserialized (load-only path).
    // After calling migrate_legacy_hook the pair is folded into install_hooks
    // and the legacy fields are cleared (HOOK-55 migration).
    let mut s = parse_spec("acme/tools").unwrap();
    s.install_hook = Some("make install".into());
    s.install_hook_commit = Some("abc1234".into());
    s.migrate_legacy_hook();
    assert_eq!(s.install_hook, None, "legacy field cleared after migration");
    assert_eq!(
        s.install_hook_commit, None,
        "legacy commit field cleared after migration"
    );
    assert_eq!(s.install_hooks.len(), 1, "hook migrated into install_hooks");
    assert_eq!(s.install_hooks[0].command, "make install");
    assert_eq!(s.install_hooks[0].ran_at.as_deref(), Some("abc1234"));
}

// --- HOOK-55 tests ---

#[test]
fn recorded_hook_serde_round_trip_with_ran_at_some() {
    // spec: HOOK-55
    let hook = RecordedSourceHook::install("make install", Some("deadbeef".into()));
    let json = serde_json::to_string(&hook).unwrap();
    let back: RecordedSourceHook = serde_json::from_str(&json).unwrap();
    assert_eq!(
        back, hook,
        "RecordedSourceHook with ran_at=Some did not round-trip"
    );
}

#[test]
fn recorded_hook_serde_round_trip_with_ran_at_none() {
    // spec: HOOK-55
    let hook = RecordedSourceHook::install("make install", None);
    let json = serde_json::to_string(&hook).unwrap();
    // ran_at=None should be absent (default) in the emitted JSON.
    let back: RecordedSourceHook = serde_json::from_str(&json).unwrap();
    assert_eq!(
        back, hook,
        "RecordedSourceHook with ran_at=None did not round-trip"
    );
}

/// An `install_hooks` entry written before the record carried an event has
/// only `command` and `ran_at`. It must still load, and it must read as an
/// INSTALL record: the update event did not exist when it was written, and
/// silently reading it as some other event would either strand the hook or
/// replay it under the wrong disclosure.
// spec: HOOK-124
#[test]
fn an_old_format_record_with_no_event_loads_as_an_install_record() {
    let legacy = r#"{
            "name":"local/a/b","url":"/a/b","host":"local","owner":"a","repo":"b",
            "commit":"bbb",
            "install_hooks":[{"command":"make setup","ran_at":"aaa"}]
        }"#;
    let src: Source = serde_json::from_str(legacy).unwrap();
    assert_eq!(src.install_hooks.len(), 1, "the legacy entry must load");
    let rec = &src.install_hooks[0];
    assert_eq!(rec.event, None, "the stored event is absent");
    assert_eq!(
        rec.event(),
        RecordedEvent::Install,
        "an eventless record reads as an install record"
    );
    assert_eq!(rec.origin, None, "a legacy record has no origin");
    assert!(!rec.baseline, "a legacy record is a run, not a baseline");
    // It participates in the install-hook pending set exactly as before,
    // provided the clone still declares it.
    let declared = vec!["make setup".to_string()];
    assert_eq!(
        src.pending_install_hooks(&declared, true).len(),
        1,
        "a legacy record that advanced past its run-commit is pending"
    );
}

#[test]
fn install_hooks_vec_round_trips_on_source() {
    // spec: HOOK-55
    let mut s = parse_spec("acme/tools").unwrap();
    s.install_hooks = vec![
        RecordedSourceHook::install("make setup", Some("aaa".into())),
        RecordedSourceHook::install("make install", None),
    ];
    let json = serde_json::to_string(&s).unwrap();
    let back: Source = serde_json::from_str(&json).unwrap();
    assert_eq!(back.install_hooks.len(), 2);
    assert_eq!(back.install_hooks[0].command, "make setup");
    assert_eq!(back.install_hooks[0].ran_at.as_deref(), Some("aaa"));
    assert_eq!(back.install_hooks[1].command, "make install");
    assert_eq!(back.install_hooks[1].ran_at, None);
}

#[test]
fn migrate_legacy_hook_with_commit() {
    // spec: HOOK-55
    // A legacy entry (install_hook + install_hook_commit) migrates into a
    // single RecordedHook with the right command and ran_at.
    let legacy_json = r#"{
            "name":"local/a/b","url":"/a/b","host":"local","owner":"a","repo":"b",
            "install_hook":"./setup.sh",
            "install_hook_commit":"cafebabe"
        }"#;
    let mut src: Source = serde_json::from_str(legacy_json).unwrap();
    // Legacy fields are present before migration.
    assert_eq!(src.install_hook.as_deref(), Some("./setup.sh"));
    assert_eq!(src.install_hook_commit.as_deref(), Some("cafebabe"));
    assert!(src.install_hooks.is_empty());

    src.migrate_legacy_hook();

    assert_eq!(src.install_hooks.len(), 1, "hook should have been migrated");
    assert_eq!(src.install_hooks[0].command, "./setup.sh");
    assert_eq!(src.install_hooks[0].ran_at.as_deref(), Some("cafebabe"));
    assert_eq!(src.install_hook, None, "legacy field should be cleared");
    assert_eq!(
        src.install_hook_commit, None,
        "legacy commit should be cleared"
    );

    // After migration the legacy fields must not appear in serialized JSON.
    let json = serde_json::to_string(&src).unwrap();
    assert!(
        !json.contains("install_hook_commit"),
        "legacy commit must not re-emit"
    );
    // install_hook key should not appear (it's None, skip_serializing_if applies).
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert!(
        v.get("install_hook").is_none(),
        "install_hook must not re-emit"
    );
}

#[test]
fn migrate_legacy_hook_without_commit() {
    // spec: HOOK-55
    // A legacy entry with only install_hook (skipped run, no commit) migrates
    // with ran_at=None.
    let legacy_json = r#"{
            "name":"local/a/b","url":"/a/b","host":"local","owner":"a","repo":"b",
            "install_hook":"./setup.sh"
        }"#;
    let mut src: Source = serde_json::from_str(legacy_json).unwrap();
    src.migrate_legacy_hook();

    assert_eq!(src.install_hooks.len(), 1);
    assert_eq!(src.install_hooks[0].command, "./setup.sh");
    assert_eq!(
        src.install_hooks[0].ran_at, None,
        "skipped hook: ran_at should be None"
    );
    assert_eq!(src.install_hook, None);
}

#[test]
fn migrate_legacy_hook_is_idempotent() {
    // spec: HOOK-55
    // Calling migrate_legacy_hook twice does not duplicate entries.
    let legacy_json = r#"{
            "name":"local/a/b","url":"/a/b","host":"local","owner":"a","repo":"b",
            "install_hook":"./setup.sh",
            "install_hook_commit":"deadbeef"
        }"#;
    let mut src: Source = serde_json::from_str(legacy_json).unwrap();
    src.migrate_legacy_hook();
    src.migrate_legacy_hook();
    assert_eq!(
        src.install_hooks.len(),
        1,
        "idempotent: should not duplicate"
    );
    assert_eq!(src.install_hooks[0].command, "./setup.sh");
}

#[test]
fn migrate_legacy_hook_noop_when_install_hooks_already_populated() {
    // spec: HOOK-55
    // When install_hooks already has entries, migration must not add more,
    // even if legacy fields are also present.
    let mut src = parse_spec("acme/tools").unwrap();
    src.install_hooks = vec![RecordedSourceHook::install(
        "pre-existing",
        Some("aaa".into()),
    )];
    src.install_hook = Some("./old-hook.sh".into());
    src.install_hook_commit = Some("bbb".into());

    src.migrate_legacy_hook();

    assert_eq!(src.install_hooks.len(), 1, "must not add a second hook");
    assert_eq!(src.install_hooks[0].command, "pre-existing");
    assert_eq!(
        src.install_hook, None,
        "legacy field cleared even when skipped"
    );
    assert_eq!(
        src.install_hook_commit, None,
        "legacy commit cleared even when skipped"
    );
}

#[test]
fn absent_install_hooks_defaults_to_empty() {
    // spec: HOOK-55
    // A sources.json entry with no hook fields at all deserializes with an
    // empty install_hooks vec (back-compat).
    let src_json = r#"{
            "name":"local/a/b","url":"/a/b","host":"local","owner":"a","repo":"b"
        }"#;
    let src: Source = serde_json::from_str(src_json).unwrap();
    assert!(
        src.install_hooks.is_empty(),
        "install_hooks should default to empty"
    );
}

#[test]
fn pending_install_hooks_returns_unrun_and_advanced() {
    // spec: HOOK-55
    // pending_install_hooks returns entries whose ran_at differs from current.
    let mut src = parse_spec("acme/tools").unwrap();
    src.commit = Some("bbb".into());
    src.install_hooks = vec![
        // Never run (ran_at=None) -> pending regardless of current.
        RecordedSourceHook::install("hook-a", None),
        // Ran at "aaa", current is "bbb" -> advanced -> pending.
        RecordedSourceHook::install("hook-b", Some("aaa".into())),
        // Ran at "bbb", current is "bbb" -> up-to-date -> NOT pending.
        RecordedSourceHook::install("hook-c", Some("bbb".into())),
    ];

    let declared = vec![
        "hook-a".to_string(),
        "hook-b".to_string(),
        "hook-c".to_string(),
    ];
    let pending = src.pending_install_hooks(&declared, true);
    assert_eq!(pending.len(), 2);
    assert_eq!(pending[0].command, "hook-a");
    assert_eq!(pending[1].command, "hook-b");
}

#[test]
fn a_source_without_a_commit_settles_a_hook_that_ran() {
    // spec: HOOK-55 HOOK-208
    let mut src = parse_spec("acme/tools").unwrap();
    src.install_hooks = vec![
        RecordedSourceHook::install("never-ran", None),
        RecordedSourceHook::install("ran-at-a-commit", Some("aaa".into())),
        RecordedSourceHook::install("ran", Some(src.run_commit().into())),
    ];
    let declared: Vec<String> = src
        .install_hooks
        .iter()
        .map(|h| h.command.clone())
        .collect();
    let pending = |src: &Source| -> Vec<String> {
        src.pending_install_hooks(&declared, true)
            .into_iter()
            .map(|h| h.command.clone())
            .collect()
    };
    assert_eq!(pending(&src), ["never-ran", "ran-at-a-commit"]);

    // The first commit is news to a hook that ran without one.
    src.commit = Some("bbb".into());
    assert_eq!(pending(&src), ["never-ran", "ran-at-a-commit", "ran"]);
}

/// A `sync` by an older `mind` wrote an empty commit for a linked directory
/// that has none.
// spec: STO-107
#[test]
fn an_empty_commit_is_read_as_null() {
    let mut src = parse_spec("acme/tools").unwrap();
    src.commit = Some(String::new());
    src.migrate_empty_commit();
    assert_eq!(src.commit, None);

    src.commit = Some("aaa".into());
    src.migrate_empty_commit();
    assert_eq!(src.commit.as_deref(), Some("aaa"));
}

/// A recorded install hook the clone no longer declares is NOT re-offered:
/// the source's manifest, not local state, decides what an `Event: install`
/// disclosure may propose running. A consumer override (HOOK-56) and a
/// curated entry (HOOK-127) have no declaration in the clone to match, so
/// they survive; the curated one only while the DSC-60 gate holds.
// spec: HOOK-55 HOOK-56 HOOK-127
#[test]
fn pending_install_hooks_drops_records_the_clone_no_longer_declares() {
    let mut src = parse_spec("acme/tools").unwrap();
    let mut curated = RecordedSourceHook::install("curated.sh", None);
    curated.origin = Some(HookOrigin::Curated);
    let mut overridden = RecordedSourceHook::install("mine.sh", None);
    overridden.origin = Some(HookOrigin::Override);
    src.install_hooks = vec![
        RecordedSourceHook::install("still-declared", None),
        RecordedSourceHook::install("withdrawn", None),
        curated,
        overridden,
    ];

    let declared = vec!["still-declared".to_string()];
    let pending: Vec<&str> = src
        .pending_install_hooks(&declared, true)
        .into_iter()
        .map(|h| h.command.as_str())
        .collect();
    assert_eq!(pending, vec!["still-declared", "curated.sh", "mine.sh"]);

    // The DSC-60 gate closed (the source's mind.toml now declares its own
    // discovery or hooks): the
    // curated record stops applying, the override does not.
    let pending: Vec<&str> = src
        .pending_install_hooks(&declared, false)
        .into_iter()
        .map(|h| h.command.as_str())
        .collect();
    assert_eq!(pending, vec!["still-declared", "mine.sh"]);
}

/// The record is keyed by `(command, event)`: one command declared for both
/// events is two records, and running one must not settle the other.
// spec: HOOK-124
#[test]
fn a_command_recorded_for_two_events_keeps_two_independent_records() {
    let mut src = parse_spec("acme/tools").unwrap();
    src.commit = Some("bbb".into());
    let mut update = RecordedSourceHook::install("make setup", None);
    update.event = Some(RecordedEvent::Update);
    src.install_hooks = vec![
        RecordedSourceHook::install("make setup", Some("bbb".into())),
        update,
    ];

    let declared = vec!["make setup".to_string()];
    assert!(
        src.pending_install_hooks(&declared, true).is_empty(),
        "the install record ran at the current commit, so nothing pends"
    );
    let update_rec = src
        .install_hooks
        .iter()
        .find(|h| h.is("make setup", RecordedEvent::Update))
        .expect("the update record is addressable by (command, event)");
    assert!(
        update_rec.pending("bbb"),
        "the update record is untouched by the install record's run"
    );
}

/// `override_command` reads the consumer's `--install-hook` back off the
/// source, which is what lets `upgrade` keep applying it (HOOK-56).
// spec: HOOK-56
#[test]
fn override_command_reads_back_the_recorded_consumer_override() {
    let mut src = parse_spec("acme/tools").unwrap();
    assert_eq!(src.override_command(), None);
    let mut overridden = RecordedSourceHook::install("./mine.sh", None);
    overridden.origin = Some(HookOrigin::Override);
    src.install_hooks = vec![RecordedSourceHook::install("theirs.sh", None), overridden];
    assert_eq!(src.override_command(), Some("./mine.sh"));
}

#[test]
fn origin_and_version_round_trip() {
    let mut s = parse_spec("acme/tools").unwrap();
    s.origin = Some(ManifestOrigin::ClaudePlugin);
    s.plugin_version = Some("1.2.3".into());
    let json = serde_json::to_string(&s).unwrap();
    assert!(
        json.contains("\"claude-plugin\""),
        "serialized JSON must contain the kebab-case origin label"
    );
    assert!(
        json.contains("\"1.2.3\""),
        "serialized JSON must contain the plugin version"
    );
    let back: Source = serde_json::from_str(&json).unwrap();
    assert_eq!(back.origin, Some(ManifestOrigin::ClaudePlugin));
    assert_eq!(back.plugin_version.as_deref(), Some("1.2.3"));
}

#[test]
fn absent_origin_defaults_to_none_and_omits_keys() {
    // A legacy sources.json with no origin/plugin_version fields deserializes
    // with both as None.
    let legacy = r#"{"name":"local/a/b","url":"/a/b","host":"local","owner":"a","repo":"b"}"#;
    let src: Source = serde_json::from_str(legacy).unwrap();
    assert_eq!(src.origin, None, "absent origin must default to None");
    assert_eq!(
        src.plugin_version, None,
        "absent plugin_version must default to None"
    );

    // A freshly constructed source (both fields None) must not emit the keys
    // at all (skip_serializing_if = "Option::is_none").
    let fresh = parse_spec("acme/tools").unwrap();
    let json = serde_json::to_string(&fresh).unwrap();
    assert!(
        !json.contains("\"origin\""),
        "origin must be absent from JSON when None"
    );
    assert!(
        !json.contains("\"plugin_version\""),
        "plugin_version must be absent from JSON when None"
    );
}

// spec: PROF-19
// The enabled profiles and the snapshot round-trip through sources.json,
// a legacy entry without them reads back untracked, and an untracked
// source writes neither key (so no schema bump is needed).
#[test]
fn profile_fields_round_trip_and_default_absent() {
    let mut s = parse_spec("acme/tools").unwrap();
    s.profiles = Some(vec!["default".into(), "full".into()]);
    s.profile_snapshot = Some(vec!["skill:review".into()]);
    assert!(s.is_profile_tracked());
    let json = serde_json::to_string(&s).unwrap();
    let back: Source = serde_json::from_str(&json).unwrap();
    assert_eq!(back.profiles, s.profiles);
    assert_eq!(back.profile_snapshot, s.profile_snapshot);
    assert!(back.is_profile_tracked());

    let legacy = r#"{"name":"local/a/b","url":"/a/b","host":"local","owner":"a","repo":"b"}"#;
    let src: Source = serde_json::from_str(legacy).unwrap();
    assert_eq!(src.profiles, None);
    assert_eq!(src.profile_snapshot, None);
    assert!(!src.is_profile_tracked());

    let json = serde_json::to_string(&parse_spec("acme/tools").unwrap()).unwrap();
    assert!(!json.contains("\"profiles\""), "{json}");
    assert!(!json.contains("\"profile_snapshot\""), "{json}");

    // Either field alone marks the source tracked.
    let mut snap_only = parse_spec("acme/tools").unwrap();
    snap_only.profile_snapshot = Some(vec![]);
    assert!(snap_only.is_profile_tracked());

    let mut profiles_only = parse_spec("acme/tools").unwrap();
    profiles_only.profiles = Some(vec![]);
    assert!(profiles_only.is_profile_tracked());
}

// spec: PROF-19
// An empty-but-present set is distinct from absent: it serializes and
// reads back as `Some(vec![])`, so "tracked with nothing enabled" survives
// a registry round-trip.
#[test]
fn empty_profile_set_round_trips_as_tracked() {
    let mut s = parse_spec("acme/tools").unwrap();
    s.profiles = Some(vec![]);
    s.profile_snapshot = Some(vec![]);
    let json = serde_json::to_string(&s).unwrap();
    assert!(json.contains("\"profiles\":[]"), "{json}");
    assert!(json.contains("\"profile_snapshot\":[]"), "{json}");
    let back: Source = serde_json::from_str(&json).unwrap();
    assert_eq!(back.profiles, Some(vec![]));
    assert_eq!(back.profile_snapshot, Some(vec![]));
    assert!(back.is_profile_tracked());
    // An explicit null reads as absent.
    let legacy = r#"{"name":"local/a/b","url":"/a/b","host":"local","owner":"a","repo":"b","profiles":null}"#;
    let src: Source = serde_json::from_str(legacy).unwrap();
    assert!(!src.is_profile_tracked());
}

// ---- STO-50/STO-51: schema version in sources.json ----------------------

use std::sync::atomic::{AtomicU32, Ordering};
static SRC_N: AtomicU32 = AtomicU32::new(0);

// STO-31: a malformed registry is a `Json` error naming the file, not a
// silent empty registry (which would look like "no sources melded" and
// invite an overwrite of the real file). Normal tests only ever write valid
// JSON, so this branch needs a hand-built document to reach.
// spec: STO-31
#[test]
fn malformed_sources_json_is_a_json_error_naming_the_file() {
    let (base, paths) = tmp_paths_src();
    std::fs::write(base.join("sources.json"), "{ not json at all").unwrap();
    match Registry::load(&paths) {
        Err(MindError::Json { what, .. }) => {
            assert_eq!(what, base.join("sources.json").display().to_string())
        }
        other => panic!("expected a Json error naming sources.json, got {other:?}"),
    }
    let _ = std::fs::remove_dir_all(&base);
}

fn tmp_paths_src() -> (std::path::PathBuf, Paths) {
    let n = SRC_N.fetch_add(1, Ordering::SeqCst);
    let base = std::env::temp_dir().join(format!("mind-sources-ver-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let paths = Paths::new(base.clone(), base.join("claude"));
    (base, paths)
}

#[test]
fn registry_missing_version_is_treated_as_one() {
    // spec: STO-50 -- a sources.json with no "version" field must load
    // successfully (treated as version 1 for backward compatibility).
    let (base, paths) = tmp_paths_src();
    std::fs::write(base.join("sources.json"), r#"{"sources":[]}"#).unwrap();
    let r = Registry::load(&paths).expect("must load without version field");
    assert!(r.sources.is_empty(), "sources must be empty: {r:?}");
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn registry_version_one_loads_ok() {
    // spec: STO-50 -- version 1 is the maximum supported version.
    let (base, paths) = tmp_paths_src();
    std::fs::write(base.join("sources.json"), r#"{"version":1,"sources":[]}"#).unwrap();
    let r = Registry::load(&paths).expect("version 1 must load");
    assert!(
        r.sources.is_empty(),
        "version 1 must load successfully: {r:?}"
    );
    let _ = std::fs::remove_dir_all(&base);
}

/// A field a later mind adds within schema version 1 is ignored, at the top
/// level and on an entry.
// spec: STO-94
#[test]
fn registry_ignores_fields_it_does_not_know() {
    let (base, paths) = tmp_paths_src();
    std::fs::write(
        base.join("sources.json"),
        r#"{"version":1,"later":true,"sources":[{"name":"github.com/acme/agents","url":"https://github.com/acme/agents","host":"github.com","owner":"acme","repo":"agents","later":{"x":1}}]}"#,
    )
    .unwrap();
    let r = Registry::load(&paths).unwrap();
    assert_eq!(r.sources.len(), 1, "{r:?}");
    r.save(&paths).unwrap();
    let saved = std::fs::read_to_string(base.join("sources.json")).unwrap();
    assert!(!saved.contains("later"), "{saved}");
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn registry_too_new_version_is_state_too_new_error() {
    // spec: STO-50 STO-51 STO-94 -- a version > 1 must be a StateTooNew error
    // naming sources.json, the found version, and the supported version,
    // whatever shape the rest of the file has.
    let (base, paths) = tmp_paths_src();
    std::fs::write(
        base.join("sources.json"),
        r#"{"version":42,"sources":{"a":1}}"#,
    )
    .unwrap();
    let err = Registry::load(&paths).unwrap_err();
    match err {
        MindError::StateTooNew {
            what,
            found,
            supported,
        } => {
            assert_eq!(what, "sources.json");
            assert_eq!(found, 42);
            assert_eq!(supported, REGISTRY_VERSION);
        }
        other => panic!("expected StateTooNew, got {other:?}"),
    }
    let _ = std::fs::remove_dir_all(&base);
}

// ---- Registry::load revalidation (STO-68) ----

// spec: STO-68
#[test]
fn revalidate_sources_drops_offending_entry_and_warns_naming_the_part() {
    let mut bad = parse_spec("acme/victim").unwrap();
    bad.host = "..".to_string();
    bad.owner = "..".to_string();
    bad.repo = "victim".to_string();
    bad.name = "../../victim".to_string();
    let name_before = bad.name.clone();

    let mut warnings: Vec<String> = Vec::new();
    let kept = revalidate_sources(vec![bad], |msg| warnings.push(msg.to_string()));

    assert!(kept.is_empty(), "the offending entry must be dropped");
    assert_eq!(warnings.len(), 1, "exactly one warning must be emitted");
    assert!(
        warnings[0].contains("sources.json"),
        "warning must name sources.json: {}",
        warnings[0]
    );
    assert!(
        warnings[0].contains(&name_before),
        "warning must name the entry: {}",
        warnings[0]
    );
    assert!(
        warnings[0].contains("host"),
        "warning must name the offending part (host, checked first): {}",
        warnings[0]
    );
}

// spec: STO-68
#[test]
fn revalidate_sources_keeps_valid_entries_and_warns_for_none() {
    let good = parse_spec("acme/agents").unwrap();
    let mut warnings: Vec<String> = Vec::new();
    let kept = revalidate_sources(vec![good], |msg| warnings.push(msg.to_string()));
    assert_eq!(kept.len(), 1, "a valid entry must be kept");
    assert!(warnings.is_empty(), "no warning for a valid entry");
}

// spec: STO-68
#[test]
fn revalidate_rejects_unsafe_as_alias_and_pin_ref() {
    // An as_alias that would fail validate_prefix (path traversal).
    let mut aliased = parse_spec("acme/agents").unwrap();
    aliased.as_alias = Some("../evil".to_string());
    assert!(
        aliased.revalidate().is_err(),
        "an unsafe as_alias must fail revalidation"
    );

    // A pin ref value that would fail git::validate_ref_value (a leading
    // dash looks like a git option).
    let mut pinned = parse_spec("acme/agents").unwrap();
    pinned.pin = Pin::FollowBranch("-evil".to_string());
    assert!(
        pinned.revalidate().is_err(),
        "an unsafe pin ref value must fail revalidation"
    );

    // A DefaultBranch pin (no value) always passes the pin check.
    let default_pin = parse_spec("acme/agents").unwrap();
    assert!(default_pin.revalidate().is_ok());
}

// spec: STO-102
#[test]
fn a_plugin_path_round_trips_and_is_absent_for_a_whole_repo() {
    let whole = parse_spec("acme/agents").unwrap();
    assert!(whole.is_whole_repo());
    assert!(
        !serde_json::to_string(&whole)
            .unwrap()
            .contains("plugin_path"),
    );

    let mut plugin = whole;
    plugin.plugin_path = Some("tools/fmt".to_string());
    let back: Source = serde_json::from_str(&serde_json::to_string(&plugin).unwrap()).unwrap();
    assert_eq!(back.plugin_path.as_deref(), Some("tools/fmt"));
    assert!(!back.is_whole_repo());
    assert!(back.revalidate().is_ok());
}

// spec: STO-68
// The `Registry::load` end-to-end path: a hand-written sources.json
// carrying an entry that predates the CLI-204 tightening (a `host` of
// `".."`) must load successfully with that entry dropped, not fail the
// whole load and not carry the offending entry through.
#[test]
fn registry_load_drops_a_pre_existing_unsafe_entry() {
    let (base, paths) = tmp_paths_src();
    std::fs::write(
            base.join("sources.json"),
            r#"{"version":1,"sources":[
                {"name":"../../victim","url":"https://x/y/victim","host":"..","owner":"..","repo":"victim"},
                {"name":"github.com/acme/agents","url":"https://github.com/acme/agents","host":"github.com","owner":"acme","repo":"agents"}
            ]}"#,
        )
        .unwrap();
    let reg = Registry::load(&paths).expect("load must succeed despite the bad entry");
    assert_eq!(
        reg.sources.len(),
        1,
        "the unsafe entry must be dropped, the safe one kept: {reg:?}"
    );
    assert_eq!(reg.sources[0].name, "github.com/acme/agents");
    let _ = std::fs::remove_dir_all(&base);
}

// spec: STO-68
// STO-68's own headline example is `repo: ".."` (what 0.21.0's parser let
// through), and the warning must name the part that actually failed. The
// existing coverage only ever fails on `host`, which is the FIRST part
// checked, so it cannot tell "names the offending part" apart from "always
// says host". Each case here makes exactly ONE part bad.
#[test]
fn revalidate_names_whichever_single_part_is_unsafe() {
    for (part, mutate) in [
        (
            "host",
            (|s: &mut Source| s.host = "..".to_string()) as fn(&mut Source),
        ),
        ("owner", |s: &mut Source| s.owner = "ow#ner".to_string()),
        ("repo", |s: &mut Source| s.repo = "..".to_string()),
        ("as_alias", |s: &mut Source| {
            s.as_alias = Some("../evil".to_string())
        }),
        ("plugin_path", |s: &mut Source| {
            s.plugin_path = Some("../../etc".to_string())
        }),
        ("pin", |s: &mut Source| {
            s.pin = Pin::Tag("--upload-pack=evil".to_string())
        }),
    ] {
        let mut src = parse_spec("acme/agents").unwrap();
        mutate(&mut src);
        let mut warnings: Vec<String> = Vec::new();
        let kept = revalidate_sources(vec![src], |m| warnings.push(m.to_string()));
        assert!(kept.is_empty(), "a bad {part} must drop the entry");
        assert_eq!(warnings.len(), 1, "one warning per dropped entry ({part})");
        assert!(
            warnings[0].contains(&format!("its {part} part")),
            "the warning must name the {part} part, got: {}",
            warnings[0]
        );
    }
}

// spec: STO-68
// Two bad entries drop independently and warn once EACH (the spec says
// "each drop prints one warning"), and a good entry between them survives.
#[test]
fn revalidate_sources_warns_once_per_dropped_entry_and_keeps_the_survivors() {
    let mut bad_a = parse_spec("acme/agents").unwrap();
    bad_a.repo = "..".to_string();
    bad_a.name = "a/bad".to_string();
    let good = parse_spec("acme/good").unwrap();
    let mut bad_b = parse_spec("acme/agents").unwrap();
    bad_b.owner = "..".to_string();
    bad_b.name = "b/bad".to_string();

    let mut warnings: Vec<String> = Vec::new();
    let kept = revalidate_sources(vec![bad_a, good, bad_b], |m| warnings.push(m.to_string()));
    assert_eq!(kept.len(), 1, "only the valid entry survives");
    assert_eq!(kept[0].name, "github.com/acme/good");
    assert_eq!(warnings.len(), 2, "one warning per drop: {warnings:?}");
    assert!(warnings.iter().any(|w| w.contains("a/bad")));
    assert!(warnings.iter().any(|w| w.contains("b/bad")));
}

// spec: STO-68
// The dropped entry failed validation, so its name and the failing part may
// carry control bytes; the warning shows them stripped.
#[test]
fn revalidate_sources_warning_strips_control_bytes() {
    let mut bad = parse_spec("acme/agents").unwrap();
    bad.host = "evil\x1b[2Jhost".to_string();
    bad.name = "evil\x1b[2Jhost/acme/agents".to_string();
    let mut warnings: Vec<String> = Vec::new();
    let kept = revalidate_sources(vec![bad], |m| warnings.push(m.to_string()));
    assert!(kept.is_empty());
    assert_eq!(warnings.len(), 1);
    assert!(
        !warnings[0].chars().any(char::is_control),
        "warning must not carry control bytes: {:?}",
        warnings[0]
    );
}

// spec: STO-68
// "The drop is not written back immediately": `Registry::load` must not
// rewrite sources.json as a side effect of dropping. Losing an entry is
// recoverable only while the file on disk still holds it, so a read-only
// verb must leave the file byte-identical.
#[test]
fn registry_load_does_not_rewrite_sources_json_when_it_drops_an_entry() {
    let (base, paths) = tmp_paths_src();
    let file = base.join("sources.json");
    let raw = r#"{"version":1,"sources":[
            {"name":"../../victim","url":"https://x/y/victim","host":"..","owner":"..","repo":"victim"}
        ]}"#;
    std::fs::write(&file, raw).unwrap();
    let reg = Registry::load(&paths).expect("load must succeed");
    assert!(reg.sources.is_empty(), "the entry is dropped in memory");
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        raw,
        "load must not write the drop back to disk; it becomes permanent only on the next save"
    );
    // ...and it does become permanent on the next `save`.
    reg.save(&paths).expect("save must succeed");
    let after = std::fs::read_to_string(&file).unwrap();
    assert!(
        !after.contains("victim"),
        "the drop must be persisted by the next save: {after}"
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn compute_name_composes_item_link_and_alias() {
    // spec: STO-58 LNK-4 -- `@<alias>` is always the trailing segment and
    // composes with an item-link `#<path>` as `host/owner/repo#<path>@<alias>`.
    let mut s = parse_spec("github:acme/agents").unwrap();
    assert_eq!(s.compute_name(), "github.com/acme/agents");
    s.apply_alias(Some("jk".into()));
    assert_eq!(s.name, "github.com/acme/agents@jk");
    // An empty alias is the no-prefix override: it adds no `@` suffix.
    s.apply_alias(Some(String::new()));
    assert_eq!(s.name, "github.com/acme/agents");
    assert_eq!(s.alias.as_deref(), Some(""));

    let mut link = parse_spec("https://github.com/acme/agents/tree/main/skills/foo").unwrap();
    assert_eq!(link.name, "github.com/acme/agents#skills/foo");
    link.apply_alias(Some("jk".into()));
    assert_eq!(link.name, "github.com/acme/agents#skills/foo@jk");
    assert_eq!(link.base_identity(), "github.com/acme/agents");
}

#[test]
fn clone_dir_is_per_instance_for_an_alias() {
    // spec: STO-59 -- an aliased instance clones under `<repo>@<alias>`; an
    // unaliased source (and an empty-alias override) is unchanged at `<repo>`.
    let (base, paths) = tmp_paths_src();
    let mut s = parse_spec("github:acme/agents").unwrap();
    let bare = s.clone_dir(&paths);
    assert!(bare.ends_with("github.com/acme/agents"));
    s.apply_alias(Some("jk".into()));
    assert!(s.clone_dir(&paths).ends_with("github.com/acme/agents@jk"));
    s.apply_alias(Some(String::new()));
    assert_eq!(s.clone_dir(&paths), bare, "empty alias keeps the bare path");
    let _ = std::fs::remove_dir_all(&base);
}

// ---- per-instance clone dir for item links (STO-70) ----

// spec: STO-70
#[test]
fn clone_dir_leaf_bare_shape_unchanged() {
    assert_eq!(clone_dir_leaf("agents", None, None), "agents");
    // An empty alias is the explicit no-prefix override; same as None.
    assert_eq!(clone_dir_leaf("agents", None, Some("")), "agents");
}

// spec: STO-70 STO-59
#[test]
fn clone_dir_leaf_alias_only_shape_unchanged() {
    assert_eq!(clone_dir_leaf("agents", None, Some("jk")), "agents@jk");
}

// spec: STO-70
#[test]
fn clone_dir_leaf_item_path_only_shape() {
    assert_eq!(
        clone_dir_leaf("agents", Some("skills/foo"), None),
        "agents#skills%2Ffoo"
    );
}

// spec: STO-70
#[test]
fn clone_dir_leaf_item_path_and_alias_shape() {
    assert_eq!(
        clone_dir_leaf("agents", Some("skills/foo"), Some("jk")),
        "agents#skills%2Ffoo@jk"
    );
}

// spec: STO-70
#[test]
fn clone_dir_leaf_distinguishes_two_item_paths_from_each_other_and_from_bare() {
    // This is the exact collision C31/STO-70 closes: before the fix these
    // three all resolved to the identical `agents` leaf.
    let a = clone_dir_leaf("agents", Some("skills/a"), None);
    let b = clone_dir_leaf("agents", Some("skills/b"), None);
    let bare = clone_dir_leaf("agents", None, None);
    assert_ne!(a, b, "two distinct item_paths must not share a leaf");
    assert_ne!(
        a, bare,
        "an item-link leaf must not collide with the bare leaf"
    );
    assert_ne!(
        b, bare,
        "an item-link leaf must not collide with the bare leaf"
    );
}

// spec: STO-70
#[test]
fn clone_dir_leaf_percent_encodes_slash_and_percent_injectively() {
    // `/` -> `%2F`.
    assert_eq!(
        clone_dir_leaf("r", Some("a/b"), None),
        "r#a%2Fb",
        "slash must be percent-encoded"
    );
    // A literal `%` in the (already-restricted) item_path is encoded first,
    // so it cannot be misread as the start of one of our own escapes.
    assert_eq!(
        clone_dir_leaf("r", Some("a%b"), None),
        "r#a%25b",
        "percent must itself be percent-encoded"
    );
    // The leaf never contains a bare `/`, keeping it a single path
    // component (the whole point of encoding it).
    let leaf = clone_dir_leaf("r", Some("a/b/c"), None);
    assert!(!leaf.contains('/'), "encoded leaf must have no '/': {leaf}");
}

// spec: STO-70
#[test]
fn clone_dir_leaf_falls_back_to_a_hash_past_the_length_threshold() {
    let short_path = "skills/foo";
    let short_leaf = clone_dir_leaf("agents", Some(short_path), None);
    assert!(
        short_leaf.contains(short_path.replace('/', "%2F").as_str()),
        "a short item_path must stay readably encoded: {short_leaf}"
    );

    // A very long item_path pushes the leaf past 120 bytes.
    let long_path = format!("skills/{}", "x".repeat(200));
    let long_leaf = clone_dir_leaf("agents", Some(&long_path), None);
    assert!(
        long_leaf.len() <= 120,
        "an over-length leaf must fall back to a short hash: {} bytes",
        long_leaf.len()
    );
    assert!(
        !long_leaf.contains("xxxx"),
        "the fallback must not embed the readable path: {long_leaf}"
    );
    assert!(
        long_leaf.starts_with("agents#"),
        "the fallback must keep the repo#-prefix shape: {long_leaf}"
    );

    // The hash fallback is deterministic per item_path.
    let long_leaf_again = clone_dir_leaf("agents", Some(&long_path), None);
    assert_eq!(
        long_leaf, long_leaf_again,
        "the hash fallback must be stable for the same item_path"
    );

    // And an alias still composes onto the hash fallback.
    let long_leaf_aliased = clone_dir_leaf("agents", Some(&long_path), Some("jk"));
    assert!(
        long_leaf_aliased.ends_with("@jk"),
        "an alias must still append onto the hash fallback: {long_leaf_aliased}"
    );
}

// spec: STO-70
// The exact threshold. "If the encoded leaf WOULD EXCEED 120 bytes" -- so
// 120 stays readable and 121 flips to the hash. Only a 200-char path (far
// past the edge) was previously driven, which passes under an off-by-one
// in either direction.
#[test]
fn clone_dir_leaf_length_threshold_is_exclusive_at_120_bytes() {
    // Leaf shape is `r#<encoded>`: 1 (repo) + 1 ('#') + encoded.len().
    // With an item_path of plain ASCII (no '/' or '%'), encoded.len() ==
    // item_path.len(), so a path of N chars yields a leaf of N + 2.
    let at_limit = "x".repeat(118);
    let leaf = clone_dir_leaf("r", Some(&at_limit), None);
    assert_eq!(leaf.len(), 120);
    assert_eq!(
        leaf,
        format!("r#{at_limit}"),
        "a leaf of exactly 120 bytes must stay readable, not hash"
    );

    let over_limit = "x".repeat(119);
    let leaf = clone_dir_leaf("r", Some(&over_limit), None);
    assert_eq!(
        leaf,
        format!("r#{}", crate::hash::hash_str(&over_limit)),
        "121 bytes exceeds the limit and must fall back to the hash"
    );
}

// spec: STO-70
// "This is injective (so two distinct item_paths can never collide on the
// same encoded segment)". The dangerous pair is a path containing a literal
// `%2F` versus one containing a real `/`: encoding `%` FIRST is what keeps
// them apart. Encoding `/` first would map both to `a%2Fb`, so two distinct
// item-link instances would share one checkout again -- exactly the C31 bug
// STO-70 exists to close.
#[test]
fn clone_dir_leaf_encoding_is_injective_for_the_percent_slash_collision_pair() {
    let with_slash = clone_dir_leaf("r", Some("a/b"), None);
    let with_literal_escape = clone_dir_leaf("r", Some("a%2Fb"), None);
    assert_eq!(with_slash, "r#a%2Fb");
    assert_eq!(with_literal_escape, "r#a%252Fb");
    assert_ne!(
        with_slash, with_literal_escape,
        "'a/b' and 'a%2Fb' are distinct item paths and must not share a leaf"
    );
}

// spec: STO-70
// End-to-end through `Source::clone_dir`, not just the pure leaf helper:
// two item-link instances from the SAME repo (as would be created by
// `parse_spec` on two different `tree/<ref>/<path>` URLs) resolve to
// distinct clone paths, and neither collides with a plain meld of the
// repo.
#[test]
fn clone_dir_end_to_end_distinguishes_link_instances_and_plain_meld() {
    let (base, paths) = tmp_paths_src();
    let link_a = parse_spec("https://github.com/o/r/tree/main/skills/a").unwrap();
    let link_b = parse_spec("https://github.com/o/r/tree/main/skills/b").unwrap();
    let plain = parse_spec("https://github.com/o/r").unwrap();

    let dir_a = link_a.clone_dir(&paths);
    let dir_b = link_b.clone_dir(&paths);
    let dir_plain = plain.clone_dir(&paths);

    assert_ne!(
        dir_a, dir_b,
        "two link instances must not share a clone dir"
    );
    assert_ne!(
        dir_a, dir_plain,
        "a link instance must not share a clone dir with a plain meld"
    );
    assert_ne!(
        dir_b, dir_plain,
        "a link instance must not share a clone dir with a plain meld"
    );
    assert!(
        dir_plain.ends_with("github.com/o/r"),
        "plain meld unaffected: {dir_plain:?}"
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn legacy_display_alias_keeps_bare_identity_and_clone() {
    // spec: STO-58 STO-59 -- a source registered before `as_alias` existed has
    // only the display `alias` and no `as_alias`, so it is NOT an identity
    // instance: its `name` stays bare and its clone stays at the bare path (no
    // migration, no relocation), preserving pre-feature behavior and keeping
    // its manifest `source` linkage intact.
    let (base, paths) = tmp_paths_src();
    std::fs::write(
            base.join("sources.json"),
            r#"{"version":1,"sources":[{"name":"github.com/acme/agents","url":"https://github.com/acme/agents","host":"github.com","owner":"acme","repo":"agents","alias":"jk"}]}"#,
        )
        .unwrap();
    let bare = paths
        .sources_dir()
        .join("github.com")
        .join("acme")
        .join("agents");
    std::fs::create_dir_all(&bare).unwrap();
    std::fs::write(bare.join("marker"), "x").unwrap();

    let reg = Registry::load(&paths).expect("load");
    let s = &reg.sources[0];
    assert_eq!(s.name, "github.com/acme/agents", "identity stays bare");
    assert_eq!(s.alias.as_deref(), Some("jk"), "display prefix preserved");
    assert_eq!(s.as_alias, None, "no identity alias for a legacy source");
    assert_eq!(
        s.clone_dir(&paths),
        bare,
        "clone stays at the bare path (no relocation)"
    );
    assert!(bare.join("marker").exists());
    let _ = std::fs::remove_dir_all(&base);
}

// ---- STO-73: Registry::load migrates a relative local url ----

// spec: STO-73
#[test]
fn migrate_relative_local_url_rewrites_only_when_it_resolves() {
    let (base, _paths) = tmp_paths_src();
    let real_dir = base.join("real");
    std::fs::create_dir_all(&real_dir).unwrap();

    // A relative url that DOES resolve to a real directory gets rewritten.
    let mut resolves = parse_spec(&real_dir.to_string_lossy()).unwrap();
    let name_before = resolves.name.clone();
    resolves.url = "real".to_string();
    let rewritten = migrate_relative_local_url(&base, &mut resolves);
    assert!(rewritten, "a resolving relative url must be rewritten");
    assert_eq!(resolves.url, real_dir.to_string_lossy());
    assert_eq!(
        resolves.name, name_before,
        "the migration must never rewrite name, only url"
    );

    // A relative url that does NOT resolve is left exactly as recorded.
    let mut ghost = parse_spec("/home/user/dev/agents").unwrap();
    ghost.url = "does-not-exist".to_string();
    let name_before = ghost.name.clone();
    let rewritten = migrate_relative_local_url(&base, &mut ghost);
    assert!(
        !rewritten,
        "a non-resolving relative url must not be rewritten"
    );
    assert_eq!(ghost.url, "does-not-exist");
    assert_eq!(ghost.name, name_before, "name must never be rewritten");

    let _ = std::fs::remove_dir_all(&base);
}

// spec: STO-73
#[test]
fn migrate_relative_local_url_is_a_noop_for_remote_and_absolute_sources() {
    let (base, _paths) = tmp_paths_src();

    // A remote source is never touched (not local).
    let mut remote = parse_spec("acme/agents").unwrap();
    let remote_url_before = remote.url.clone();
    assert!(!migrate_relative_local_url(&base, &mut remote));
    assert_eq!(remote.url, remote_url_before);

    // An already-absolute local url is left alone (nothing to migrate).
    let mut abs = parse_spec("/already/absolute").unwrap();
    let abs_url_before = abs.url.clone();
    assert!(!migrate_relative_local_url(&base, &mut abs));
    assert_eq!(abs.url, abs_url_before);

    let _ = std::fs::remove_dir_all(&base);
}

// spec: STO-73
// "ONLY when the resolved absolute path currently exists as a DIRECTORY".
// The existing coverage tests "does not exist"; this tests "exists but is
// not a directory", the case a plain `.exists()` check would get wrong. A
// file is not a source working tree, so migrating to it would replace a
// wrong-but-honest recorded path with a wrong-and-absolutized one, exactly
// what STO-73 says not to do.
#[test]
fn migrate_relative_local_url_does_not_rewrite_when_the_target_is_a_file() {
    let (base, _paths) = tmp_paths_src();
    std::fs::write(base.join("not-a-dir"), "x").unwrap();

    let mut src = parse_spec("/home/user/dev/agents").unwrap();
    src.url = "not-a-dir".to_string();
    assert!(
        !migrate_relative_local_url(&base, &mut src),
        "a relative url resolving to a FILE must not be migrated"
    );
    assert_eq!(src.url, "not-a-dir", "the recorded url must be left as-is");

    let _ = std::fs::remove_dir_all(&base);
}

// spec: STO-73
// End-to-end through `Registry::load`: a hand-written sources.json carrying
// a local source with a RELATIVE url that resolves against the real
// process cwd is rewritten to the absolute form in memory. Constructs the
// resolving relative path under the build directory, and cleans it up.
#[test]
fn registry_load_migrates_a_resolving_relative_local_url() {
    let cwd = std::env::current_dir().expect("must read cwd");
    let unique = format!(
        "mind-sto73-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    );
    let target_abs = cwd.join("target").join(&unique);
    std::fs::create_dir_all(&target_abs).unwrap();
    let relative = format!("target/{unique}");

    let (base, paths) = tmp_paths_src();
    let sources_json = format!(
        r#"{{"version":1,"sources":[{{"name":"local/a/b","url":{:?},"host":"local","owner":"a","repo":"b"}}]}}"#,
        relative
    );
    std::fs::write(base.join("sources.json"), sources_json).unwrap();

    let reg = Registry::load(&paths).expect("load must succeed");
    assert_eq!(reg.sources.len(), 1);
    assert_eq!(
        reg.sources[0].url,
        target_abs.to_string_lossy(),
        "a resolving relative url must be migrated to its absolute form"
    );
    assert_eq!(
        reg.sources[0].name, "local/a/b",
        "name (identity) must never be rewritten by the migration"
    );

    let _ = std::fs::remove_dir_all(&base);
    let _ = std::fs::remove_dir_all(&target_abs);
}

// ---- CLI-214/CLI-215: shared local-directory shadow detection ----

// spec: CLI-214 CLI-215
#[test]
fn resolve_local_dir_finds_an_existing_relative_directory_against_base() {
    let (base, _paths) = tmp_paths_src();
    let nested = base.join("skills").join("greet");
    std::fs::create_dir_all(&nested).unwrap();

    assert_eq!(
        resolve_local_dir(&base, "skills/greet"),
        Some(nested.clone())
    );
    assert_eq!(
        resolve_local_dir(&base, "skills/does-not-exist"),
        None,
        "a non-existent path must not be reported as a directory"
    );
    // An absolute spec is checked as-is, not joined onto base.
    assert_eq!(
        resolve_local_dir(&base, &nested.to_string_lossy()),
        Some(nested.clone())
    );

    let _ = std::fs::remove_dir_all(&base);
}

// spec: CLI-215
#[test]
fn local_dir_shadow_is_true_only_when_resolve_local_dir_finds_something() {
    let (base, _paths) = tmp_paths_src();
    let nested = base.join("owner").join("repo");
    std::fs::create_dir_all(&nested).unwrap();

    assert!(local_dir_shadow(&base, "owner/repo"));
    assert!(!local_dir_shadow(&base, "owner/nonexistent"));

    let _ = std::fs::remove_dir_all(&base);
}

// ---- CLI-216: the quiet parse is the SAME parse ----

/// Every repo spec in the product passes through `parse_spec`, and CLI-216
/// split it into `parse_spec` / `parse_spec_quiet` over a shared
/// `parse_spec_inner(spec, note)`. The split is only safe if `note` changes
/// NOTHING but the advisory print: a divergence would silently give two
/// callers different identities, clone URLs, pins, or item paths for the
/// same string, and no caller would notice until a source was registered
/// under the wrong name.
///
/// So walk the whole grammar -- every branch of `parse_spec_inner`, plus
/// the rejection paths -- and require the two entry points to agree
/// structurally (`Debug` covers every field of `Source`, including the ones
/// no other test reads).
// spec: CLI-216
#[test]
fn parse_spec_quiet_agrees_with_parse_spec_across_the_whole_grammar() {
    // The `owner/repo` branch that carries the CLI-215 note is the ONLY
    // branch where the two differ at all, so it must be exercised. The
    // crate root is the cwd for a unit test, and `src/tui` is a real
    // directory there, so `src/tui` is an `owner/repo`-shaped spec that
    // shadows a local directory: the note fires for `parse_spec` and not
    // for `parse_spec_quiet`, and the returned value must still match.
    let cwd = std::env::current_dir().expect("cwd");
    assert!(
        local_dir_shadow(&cwd, "src/tui"),
        "fixture rotted: `src/tui` must be a directory relative to the test \
             cwd ({cwd:?}) for the CLI-215 note branch to be exercised here"
    );

    let specs = [
        // The shadowing bare form: the one branch that differs.
        "src/tui",
        // Bare / shorthand remote forms.
        "owner/repo",
        "github:owner/repo",
        "  owner/repo  ",
        "owner/repo.git",
        // URL forms, including a non-github host and the `.git` suffix.
        "https://github.com/owner/repo",
        "https://github.com/owner/repo.git",
        "https://gitlab.com/owner/repo",
        "http://example.com/owner/repo",
        "ssh://git@github.com/owner/repo",
        "ssh://git@github.com/owner/repo.git",
        // SSH scp-like form.
        "git@github.com:owner/repo",
        "git@github.com:owner/repo.git",
        "deploy@git.example.com:owner/repo",
        // A URL without its scheme.
        "github.com/owner/repo",
        // Local path forms.
        "/abs/path/repo",
        "/abs/path/repo/",
        "./rel/repo",
        "../rel/repo",
        "file:///abs/path/repo",
        // Item links (LNK-1), remote and local, tree and blob, and the
        // GitLab `/-/` variant.
        "https://github.com/owner/repo/tree/main/skills/greet",
        "https://github.com/owner/repo/blob/abc1234/skills/greet/SKILL.md",
        "https://gitlab.com/owner/repo/-/tree/main/skills/greet",
        "file:///abs/path/repo/tree/main/skills/greet",
        // Rejections: the error must be identical too, not merely "an error".
        "",
        "   ",
        "notaspec",
        "owner/repo/extra",
        "https://github.com/owner",
        "https://github.com",
        "git@github.com",
        "https://user:pw@github.com/owner/repo",
        "ssh://@github.com/owner/repo",
    ];

    for spec in specs {
        let loud = parse_spec(spec);
        let quiet = parse_spec_quiet(spec);
        match (&loud, &quiet) {
            (Ok(a), Ok(b)) => assert_eq!(
                format!("{a:?}"),
                format!("{b:?}"),
                "parse_spec and parse_spec_quiet must return the SAME Source \
                     for {spec:?}; the `note` flag may only change what is printed"
            ),
            (Err(a), Err(b)) => assert_eq!(
                format!("{a:?}"),
                format!("{b:?}"),
                "parse_spec and parse_spec_quiet must reject {spec:?} with the \
                     SAME error"
            ),
            _ => panic!(
                "parse_spec and parse_spec_quiet disagree on whether {spec:?} \
                     parses at all: loud={loud:?} quiet={quiet:?}"
            ),
        }
    }
}

/// The table above is only meaningful if it actually reaches the branches.
/// Pin the shapes it is asserted to cover, so a future grammar change that
/// makes one of them fall through to `InvalidRepoSpec` is visible here
/// rather than silently weakening the equivalence check.
// spec: CLI-216
#[test]
fn the_quiet_equivalence_table_reaches_every_parse_branch() {
    let host_of = |spec: &str| {
        parse_spec_quiet(spec)
            .unwrap_or_else(|e| panic!("{spec:?} must parse: {e:?}"))
            .host
    };
    assert_eq!(host_of("owner/repo"), "github.com");
    assert_eq!(host_of("github:owner/repo"), "github.com");
    assert_eq!(host_of("https://gitlab.com/o/r"), "gitlab.com");
    assert_eq!(host_of("git@github.com:o/r"), "github.com");
    assert_eq!(host_of("ssh://git@github.com/o/r"), "github.com");
    assert_eq!(host_of("/abs/path/repo"), "local");
    assert_eq!(host_of("file:///abs/path/repo"), "local");
    assert!(
        parse_spec_quiet("https://github.com/o/r/tree/main/skills/greet")
            .expect("remote item link must parse")
            .item_path
            .is_some(),
        "the remote item-link branch must be reachable from the table"
    );
    assert!(
        parse_spec_quiet("file:///abs/path/repo/tree/main/skills/greet")
            .expect("local item link must parse")
            .item_path
            .is_some(),
        "the local item-link branch must be reachable from the table"
    );
    assert!(
        parse_spec_quiet("notaspec").is_err(),
        "the rejection branch must be reachable from the table"
    );
}

// ---- properties ---------------------------------------------------------

use crate::test_gen::{Gen, cases};

/// An identity part: the characters a forge allows plus a few it does not
/// that the parser still accepts. `@` only when `at` (an owner may carry
/// one, STO-64). Sometimes a name ending in `.git`, which a spec then
/// spells with a second `.git`.
fn gen_part(g: &mut Gen, at: bool) -> String {
    let mut alphabet = vec!['a', 'z', 'Q', '0', '9', '-', '_', '.', '~', 'é', '🦀'];
    if at {
        alphabet.push('@');
    }
    loop {
        let mut s = g.string_from(&alphabet, 1, 8);
        if g.one_in(8) {
            s.push_str(".git");
        }
        if s != "." && s != ".." {
            return s;
        }
    }
}

// spec: CLI-11 STO-13
#[test]
fn every_spec_form_yields_the_identity_and_a_url_that_reparses_to_it() {
    cases(0x5bec_0001, 5_000, |g| {
        let owner = gen_part(g, true);
        let repo = gen_part(g, false);
        let dot_git = if repo.ends_with(".git") || g.one_in(2) {
            ".git"
        } else {
            ""
        };
        let slash = if g.one_in(3) { "/" } else { "" };
        let host = g
            .pick(&["github.com", "gitlab.example.org", "git.local"])
            .to_string();
        let (spec, want_host) = match g.below(6) {
            // `~/repo` is a local path (STO-97).
            0 if owner != "~" => (format!("{owner}/{repo}{dot_git}"), "github.com".to_string()),
            1 => (
                format!("github:{owner}/{repo}{dot_git}"),
                "github.com".to_string(),
            ),
            2 => (
                format!("https://{host}/{owner}/{repo}{dot_git}{slash}"),
                host,
            ),
            3 => (format!("ssh://git@{host}/{owner}/{repo}{dot_git}"), host),
            4 => (format!("git@{host}:{owner}/{repo}{dot_git}"), host),
            _ => (
                format!("/srv/git/{owner}/{repo}{dot_git}{slash}"),
                "local".to_string(),
            ),
        };
        let src = parse_spec_quiet(&spec).unwrap_or_else(|e| panic!("{spec:?}: {e}"));
        assert_eq!(src.name, format!("{want_host}/{owner}/{repo}"), "{spec:?}");
        assert_eq!(
            (src.host.as_str(), src.owner.as_str(), src.repo.as_str()),
            (want_host.as_str(), owner.as_str(), repo.as_str())
        );
        let again =
            parse_spec_quiet(&src.url).unwrap_or_else(|e| panic!("{spec:?} -> {:?}: {e}", src.url));
        assert_eq!(again.name, src.name, "{spec:?} -> {:?}", src.url);
        assert_eq!(again.url, src.url, "{spec:?}");
    });
}

// spec: CLI-204 STO-64
#[test]
fn any_accepted_spec_has_safe_identity_parts() {
    cases(0x5bec_0002, 20_000, |g| {
        let spec = match g.below(3) {
            0 => g.any_string(0, 24),
            1 => {
                let parts: Vec<String> = (0..g.range(1, 5)).map(|_| g.any_string(0, 5)).collect();
                format!(
                    "{}{}",
                    g.pick(&["", "https://", "git@", "github:", "ssh://", "file://", "/"]),
                    parts.join(*g.pick(&["/", ":", "@", "#"]))
                )
            }
            _ => {
                let base = format!(
                    "https://github.com/{}/{}",
                    gen_part(g, true),
                    gen_part(g, false)
                );
                format!(
                    "{base}{}",
                    g.pick(&[
                        "/tree/main/skills/x",
                        "/blob/v1/a/SKILL.md",
                        "/tree/",
                        "/tree/main",
                        "/../x",
                        "#x",
                        "@y"
                    ])
                )
            }
        };
        let Ok(src) = parse_spec_quiet(&spec) else {
            return;
        };
        for (part, v) in [
            ("host", &src.host),
            ("owner", &src.owner),
            ("repo", &src.repo),
        ] {
            assert!(
                !v.is_empty() && v != "." && v != "..",
                "{spec:?}: {part} {v:?}"
            );
            assert!(!v.contains(['/', '\\', '#']), "{spec:?}: {part} {v:?}");
            assert!(!v.contains(char::is_control), "{spec:?}: {part} {v:?}");
        }
        assert!(
            !src.repo.contains('@') && !src.host.contains('@'),
            "{spec:?}"
        );
        let base = format!("{}/{}/{}", src.host, src.owner, src.repo);
        match &src.item_path {
            Some(p) => assert_eq!(src.name, format!("{base}#{p}"), "{spec:?}"),
            None => assert_eq!(src.name, base, "{spec:?}"),
        }
    });
}

/// A browser's address bar writes a space and a non-ASCII letter as `%XX`; the
/// link names the path in the repo. The decoded path passes the same checks.
// spec: LNK-26 LNK-10
#[test]
fn a_percent_encoded_link_path_is_decoded() {
    let url = |tail: &str| format!("https://github.com/o/r/tree/main/{tail}");
    let path = |tail: &str| parse_spec(&url(tail)).unwrap().item_path.unwrap();
    assert_eq!(path("skills/my%20skill"), "skills/my skill");
    assert_eq!(path("skills/caf%C3%A9"), "skills/caf\u{e9}");
    assert_eq!(
        path("skills/my%20skill"),
        path("skills/my skill"),
        "both spellings are one instance"
    );
    // Not an encoding: kept as written.
    for literal in ["skills/100%", "skills/a%zz", "skills/a%ff", "skills/a%2Fb"] {
        assert_eq!(path(literal), literal);
    }
    for hostile in ["skills/%2e%2e/x", "skills/a%0ab", "skills/a%23b"] {
        let err = parse_spec(&url(hostile)).unwrap_err();
        assert!(
            matches!(err, MindError::BadItemLink { .. }),
            "{hostile}: {err:?}"
        );
    }
    for p in ["skills/my skill", "skills/50% off?", "skills/a%20b"] {
        assert_eq!(path(&percent_encode_path(p)), p, "round trip");
    }
    // A path on disk is not a URL path.
    let local = parse_spec("file:///src/o/r/tree/main/skills/a%20b").unwrap();
    assert_eq!(local.item_path.as_deref(), Some("skills/a%20b"));
}
