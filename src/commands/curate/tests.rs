#![cfg(test)]

use super::*;
use crate::source::parse_spec_quiet;

// spec: CUR-18
// `Change::new` is the only constructor: pin that it sanitizes ALL three
// curator-controlled string fields, not just `detail`. `curator` and
// `source` were previously assigned straight from the caller's `String`
// with no `strip_ansi` pass of their own.
#[test]
fn change_new_sanitizes_curator_source_and_detail() {
    let hostile = "evil\u{1b}[31mHIDDEN\u{1b}[0m";
    let change = Change::new(
        "register",
        hostile,
        hostile,
        hostile.to_string(),
        Action::Advisory,
    );
    assert_eq!(change.curator, strip_ansi(hostile));
    assert_eq!(change.source, strip_ansi(hostile));
    assert_eq!(change.detail, strip_ansi(hostile));
    assert!(!change.curator.contains('\u{1b}'));
    assert!(!change.source.contains('\u{1b}'));
    assert!(!change.detail.contains('\u{1b}'));
}

// spec: CUR-18
// The identity validator that gates a repo's `host`/`owner`/`repo`
// (`validate_identity_part` in source.rs) only rejects Rust's narrow
// `char::is_control()` set (C0/C1 controls, which is what blocks a raw
// ANSI escape), not the wider "blocked Unicode" set `strip_ansi` also
// removes (a bidi override, a zero-width character). So a curator/source
// identity built from such a directory name can still carry one of those
// through to a `Change` unless the constructor strips it too.
#[test]
fn change_new_strips_invisible_unicode_curator_and_source_never_reach_validate_identity_part() {
    let bidi = "curator\u{202E}evil";
    let zero_width = "lib\u{200B}sneaky";
    let change = Change::new(
        "register",
        bidi.to_string(),
        zero_width.to_string(),
        "detail".to_string(),
        Action::Advisory,
    );
    assert!(!change.curator.contains('\u{202E}'));
    assert!(!change.source.contains('\u{200B}'));
    assert!(change.curator.contains("curator"));
    assert_eq!(change.source, "libsneaky");
}

// spec: CUR-9 CUR-7
// The prompt must say when a `y` also uninstalls and drops sources. With
// the bare wording, one answer covered an install and a prune-driven
// unlist identically.
#[test]
fn confirm_prompt_names_destructive_unlists_only_when_there_are_some() {
    assert_eq!(
        confirm_prompt(3, 0),
        "apply these 3 change(s) now?",
        "with no prune-driven unlist the wording is unchanged"
    );
    let mixed = confirm_prompt(2, 1);
    assert!(
        mixed.contains("2 change(s)") && mixed.contains("1 `unlist`"),
        "a mixed plan must count both: {mixed}"
    );
    assert!(
        mixed.contains("uninstall") && mixed.contains("--prune"),
        "and say what applying them does: {mixed}"
    );
}

fn spec(s: &str) -> Source {
    parse_spec_quiet(s).expect("fixture spec must parse")
}

// spec: CUR-20
// The permissive half of the CUR-20 upstream check: every URL form that
// names ONE repo must compare equal, or `--adopt` would refuse ordinary,
// correctly melded sources. A curator entry written `owner/repo` resolves
// to https, and to `git@host:owner/repo` for a consumer with `ssh = true`
// (`Source::prefer_ssh`), so the two forms meet constantly in practice.
#[test]
fn same_upstream_ignores_url_form_ssh_https_dot_git_and_trailing_slash() {
    let https = spec("https://github.com/acme/agents");
    assert!(same_upstream(
        &https,
        &spec("https://github.com/acme/agents")
    ));
    assert!(
        same_upstream(&spec("git@github.com:acme/agents.git"), &https),
        "the ssh form of a repo is the same upstream as its https form"
    );
    assert!(
        same_upstream(&spec("ssh://git@github.com/acme/agents"), &https),
        "an ssh:// URL with userinfo is the same upstream too"
    );
    assert!(
        same_upstream(&spec("https://github.com/acme/agents/"), &https),
        "a trailing slash does not change the upstream"
    );
    assert!(
        same_upstream(&spec("acme/agents"), &https),
        "the bare owner/repo shorthand resolves to the same upstream"
    );
    // The same shorthand after the consumer's `ssh = true` rewrite.
    let mut ssh_pref = spec("acme/agents");
    ssh_pref.prefer_ssh(true);
    assert_eq!(ssh_pref.url, "git@github.com:acme/agents");
    assert!(
        same_upstream(&ssh_pref, &https),
        "config `ssh = true` rewrites the URL, never the upstream"
    );
}

// spec: CUR-20
// The strict half: a claim that resolves somewhere else is not the same
// upstream, whatever identity it derives.
#[test]
fn same_upstream_rejects_a_different_repo_owner_host_or_item_path() {
    let registered = spec("https://github.com/acme/agents");
    assert!(!same_upstream(
        &spec("https://github.com/acme/other"),
        &registered
    ));
    assert!(!same_upstream(
        &spec("https://github.com/evil/agents"),
        &registered
    ));
    assert!(!same_upstream(
        &spec("https://evil.example/acme/agents"),
        &registered
    ));
    // An item-link instance is a different upstream from the whole repo
    // (LNK-4), and from a link to a different item in it.
    let link = spec("https://github.com/acme/agents/tree/main/skills/review");
    assert!(link.item_path.is_some(), "fixture must be an item link");
    assert!(!same_upstream(&link, &registered));
    assert!(!same_upstream(
        &spec("https://github.com/acme/agents/tree/main/skills/other"),
        &link
    ));
}

// spec: CUR-20
// The case that makes the check load-bearing rather than theoretical: a
// local source's identity is `local/<parent>/<dir>`, only the last two
// path segments, so two unrelated directories can derive one identity. A
// curator claiming `/decoy/proj/lib` must not be able to adopt the source
// melded from `/real/proj/lib`.
#[test]
fn same_upstream_compares_the_whole_path_for_local_sources() {
    let registered = spec("/real/proj/lib");
    assert_eq!(registered.name, "local/proj/lib");
    let decoy = spec("/decoy/proj/lib");
    assert_eq!(
        decoy.name, registered.name,
        "the fixture is only meaningful if the two derive ONE identity"
    );
    assert!(
        !same_upstream(&decoy, &registered),
        "a different directory that derives the same identity is not the same upstream"
    );
    assert!(same_upstream(&spec("/real/proj/lib"), &registered));
    assert!(
        same_upstream(&spec("file:///real/proj/lib"), &registered),
        "the file:// form of a local path is the same upstream"
    );
    // Trailing slash / `.git` normalization, built directly: parse_spec
    // lexically normalizes a path, so these forms are constructed here
    // rather than parsed.
    let mut slashed = registered.clone();
    slashed.url = "/real/proj/lib/".to_string();
    assert!(same_upstream(&slashed, &registered));
    let mut dotgit = registered.clone();
    dotgit.url = "/real/proj/lib.git".to_string();
    assert!(same_upstream(&dotgit, &registered));
}

// spec: CUR-20
// The mixed case the two halves above never meet: a remote claim against a
// local registration, and the reverse. `host` alone separates the ordinary
// form, but a URL whose HOST IS the literal `local` derives exactly the
// `local/<owner>/<repo>` identity a filesystem path does -- so a curator
// could claim `https://local/proj/lib` and, on a `base_identity`
// comparison alone, take ownership of the source melded from
// `/real/proj/lib`. The `is_local()` branch is what refuses it, and it
// fires when EITHER side is local, not only when both are.
#[test]
fn same_upstream_never_matches_a_remote_claim_against_a_local_source() {
    let local = spec("/real/proj/lib");
    assert!(local.is_local());
    let remote = spec("https://github.com/proj/lib");
    assert!(
        !same_upstream(&remote, &local),
        "a remote claim is not the same upstream as a local registration"
    );
    assert!(
        !same_upstream(&local, &remote),
        "nor the reverse: a local claim on a remote registration"
    );

    // The adversarial spelling: same derived identity, different upstream.
    let mut host_local = local.clone();
    host_local.url = "https://local/proj/lib".to_string();
    assert_eq!(
        host_local.base_identity(),
        local.base_identity(),
        "the fixture is only meaningful if the two derive ONE identity"
    );
    assert!(
        !same_upstream(&host_local, &local),
        "a URL that merely derives the `local/...` identity is not the \
             directory the source is registered from"
    );
    assert!(!same_upstream(&local, &host_local));
}

fn pin_check(pin: Pin) -> Result<()> {
    curator_pin_allowed(&pin, std::path::Path::new("mind.toml"))
}

// spec: CUR-21
// The permissive half: what a curator legitimately pins to. A plain
// branch/tag name is by far the common form, and the fully qualified
// `refs/heads` / `refs/tags` spellings name the same things.
#[test]
fn curator_pin_allows_plain_names_shas_and_refs_heads_or_tags() {
    assert!(pin_check(Pin::DefaultBranch).is_ok());
    assert!(pin_check(Pin::FollowBranch("main".into())).is_ok());
    assert!(pin_check(Pin::FollowBranch("release/2.0".into())).is_ok());
    assert!(pin_check(Pin::Tag("v1.2.3".into())).is_ok());
    assert!(
        pin_check(Pin::Ref("0123456789abcdef0123456789abcdef01234567".into())).is_ok(),
        "a commit sha names immutable content and is always allowed"
    );
    assert!(pin_check(Pin::FollowBranch("refs/heads/main".into())).is_ok());
    assert!(pin_check(Pin::Tag("refs/tags/v1.2.3".into())).is_ok());
    assert!(
        pin_check(Pin::Ref("refs/heads/main".into())).is_ok(),
        "the namespace is what is checked, not which directive declared it"
    );
}

// spec: CUR-21
// The strict half, and the reason the rule exists: `refs/pull/<n>/head` is
// writable by anyone who can open a pull request, on a repo the consumer
// otherwise trusts, and `curate` re-applies a curator's pin on EVERY run.
// `git.rs`'s `validate_ref_value` accepts all of these (they are
// well-formed refs), which is exactly why the check lives here.
#[test]
fn curator_pin_rejects_pull_remotes_and_other_ref_namespaces() {
    for bad in [
        "refs/pull/9999/head",
        "refs/pull/9999/merge",
        "refs/remotes/origin/main",
        "refs/changes/12/34/1",
        "refs/notes/commits",
        "refs/stash",
        "refs/heads",      // the namespace itself names no branch
        "refs/tags/",      // ...nor does an empty tag name
        "refs/headsfoo/x", // a prefix match is not a namespace match
    ] {
        assert!(
            crate::git::validate_ref_value(bad).is_ok(),
            "the fixture must be a ref the SHARED validator accepts, or \
                 this narrower rule proves nothing: {bad}"
        );
        assert!(
            pin_check(Pin::FollowBranch(bad.to_string())).is_err(),
            "a curator must not be able to pin {bad}"
        );
        assert!(
            pin_check(Pin::Ref(bad.to_string())).is_err(),
            "nor via pin-ref: {bad}"
        );
        assert!(
            pin_check(Pin::Tag(bad.to_string())).is_err(),
            "nor via pin-tag: {bad}"
        );
    }
}

// spec: CUR-21
// The refusal names the offending value, and sanitizes it: the ref is
// curator-controlled text that reaches the text-mode `warning:` line
// through `warn_skip`, which prints the error directly (CUR-18).
#[test]
fn curator_pin_refusal_names_the_ref_with_ansi_stripped() {
    let err = pin_check(Pin::FollowBranch(
        "refs/pull/9999/\u{1b}[31mhead\u{1b}[0m".into(),
    ))
    .expect_err("must be refused");
    let text = err.to_string();
    assert!(
        text.contains("refs/pull/9999/head"),
        "the refusal must name the ref: {text}"
    );
    assert!(
        !text.contains('\u{1b}'),
        "curator-controlled text must be sanitized: {text:?}"
    );
}
