use super::*;

fn fake_git_ansi_bin_dir(dir: &std::path::Path) -> std::path::PathBuf {
    // Creates a fake git that emits ANSI escape codes and Unicode bidi-override
    // characters in stderr on clone, to test that strip_ansi sanitizes them.
    let real_git = String::from_utf8(
        std::process::Command::new("which")
            .arg("git")
            .output()
            .expect("which git")
            .stdout,
    )
    .expect("utf8")
    .trim()
    .to_string();

    let bin_dir = dir.join("fake-git-ansi-bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    // The ANSI sequence \033[31m is "red"; \xe2\x80\xae is a bidi-override char (U+202E).
    let script = format!(
        "#!/bin/sh\nif [ \"$1\" = \"clone\" ]; then\n  printf 'fatal: \\033[31mANSI\\033[0m injection \\xe2\\x80\\xae bidi\\n' >&2\n  exit 128\nfi\nexec \"{real_git}\" \"$@\"\n"
    );
    let script_path = bin_dir.join("git");
    std::fs::write(&script_path, &script).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&script_path, std::fs::Permissions::from_mode(0o755)).unwrap();
    bin_dir
}

#[test]
fn meld_clone_error_strips_ansi_from_git_stderr() {
    // spec: CLI-186 -- ANSI escape codes in git stderr are stripped before
    // being printed to prevent terminal spoofing by a hostile remote.
    let sb = Sandbox::bare("ansi-strip-test");
    let fake_dir = fake_git_ansi_bin_dir(&sb.base);
    let new_path = prepend_path(&fake_dir);
    let r = sb.mind_env(
        &["meld", "https://example.com/owner/repo", "--register-only"],
        &[("PATH", &new_path)],
    );
    assert!(!r.success, "meld must fail: {}", r.stderr);
    // The text must appear but stripped of ANSI escapes.
    assert!(
        r.stderr.contains("ANSI"),
        "the text content must still appear: {}",
        r.stderr
    );
    assert!(
        !has_ansi_escape(&r.stderr),
        "no ANSI escape sequence must appear in the printed stderr: {:?}",
        r.stderr
    );
}

fn fake_git_ansi_fetch_bin_dir(dir: &std::path::Path) -> std::path::PathBuf {
    // A fake git that fails on `fetch` with ANSI escape + bidi-override bytes in
    // stderr, passing every other subcommand (clone, rev-parse, ...) through to
    // real git. This lets a source be melded (clone) with real git and then fail
    // its per-source `sync` fetch with hostile output, exercising the CLI-186
    // strip_ansi on the sync path (a different code path from the meld top-level
    // clone path already covered above).
    let real_git = String::from_utf8(
        std::process::Command::new("which")
            .arg("git")
            .output()
            .expect("which git")
            .stdout,
    )
    .expect("utf8")
    .trim()
    .to_string();

    let bin_dir = dir.join("fake-git-ansi-fetch-bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    // \033[31m ... \033[0m is an ANSI color pair; \xe2\x80\xae is U+202E (bidi).
    let script = format!(
        "#!/bin/sh\nif [ \"$1\" = \"fetch\" ]; then\n  printf 'fatal: \\033[31mANSIFETCH\\033[0m injection \\xe2\\x80\\xae bidi\\n' >&2\n  exit 128\nfi\nexec \"{real_git}\" \"$@\"\n"
    );
    let script_path = bin_dir.join("git");
    std::fs::write(&script_path, &script).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&script_path, std::fs::Permissions::from_mode(0o755)).unwrap();
    bin_dir
}

#[test]
fn sync_per_source_error_strips_ansi_from_git_stderr() {
    // spec: CLI-186 -- the per-source `sync` failure path also sanitizes git
    // stderr via strip_ansi. The dev flagged this path had no dedicated ANSI
    // test (only the top-level meld clone path was covered). Drive it by melding
    // a tag-pinned local source (a real clone) with real git, then running sync
    // with a fake git whose `fetch` fails with ANSI/bidi bytes.
    let (sb, _sha_v1, _sha_v2) = make_pinnable_repo("sync-ansi-strip-test");
    let spec = sb.source_spec();

    // Meld at a tag so the source is a clone (not a linked working tree): its
    // sync goes through git::sync_to_pin -> `git fetch`, which the fake fails.
    let melded = sb.mind(&["meld", &spec, "--pin", "tag=v1.0", "--register-only"]);
    assert!(melded.success, "meld --pin tag=v1.0: {}", melded.stderr);

    let fake_dir = fake_git_ansi_fetch_bin_dir(&sb.base);
    let new_path = prepend_path(&fake_dir);
    let r = sb.mind_env(&["sync"], &[("PATH", &new_path)]);
    // sync exits non-zero because the one source failed to fetch.
    assert!(
        !r.success,
        "sync must fail when the source's fetch fails: stdout={} stderr={}",
        r.stdout, r.stderr
    );
    // The sanitized error text must still carry the git message content.
    assert!(
        r.stderr.contains("ANSIFETCH"),
        "the git error text content must still appear: {}",
        r.stderr
    );
    // But every ANSI escape must have been stripped before printing.
    assert!(
        !has_ansi_escape(&r.stderr),
        "no ANSI escape sequence may appear in the printed sync stderr: {:?}",
        r.stderr
    );
    // The bidi-override control char (U+202E) is an ANSI/control byte the
    // strip_ansi filter also removes; assert it did not survive.
    assert!(
        !r.stderr.contains('\u{202e}'),
        "the U+202E bidi-override char must not survive into printed stderr: {:?}",
        r.stderr
    );
}

#[test]
fn no_sources_melded_phrasing_sync() {
    // spec: CLI-187 -- `sync` with no sources uses the standardized phrase
    // "no sources melded; run `mind meld <owner/repo>` to add one".
    let sb = Sandbox::bare("cli187-sync-test");
    let r = sb.mind(&["sync"]);
    assert!(r.success, "sync with no sources must succeed: {}", r.stderr);
    assert!(
        r.stdout.contains("no sources melded")
            && r.stdout.contains("mind meld <owner/repo>")
            && r.stdout.contains("to add one"),
        "sync empty message must match the standard phrasing: {}",
        r.stdout
    );
}

#[test]
fn no_sources_melded_phrasing_recall_sources() {
    // spec: CLI-187 -- `recall --sources` with no sources uses the same phrase.
    let sb = Sandbox::bare("cli187-recall-sources-test");
    let r = sb.mind(&["recall", "--sources"]);
    assert!(
        r.success,
        "recall --sources with no sources must succeed: {}",
        r.stderr
    );
    assert_eq!(
        r.stdout.trim(),
        "no sources melded; run `mind meld <owner/repo>` to add one",
        "recall --sources empty message must match the standard phrasing"
    );
}

#[test]
fn no_sources_melded_phrasing_recall() {
    // spec: CLI-187 -- `recall` with no sources uses the same phrase.
    let sb = Sandbox::bare("cli187-recall-test");
    let r = sb.mind(&["recall"]);
    assert!(
        r.success,
        "recall with no sources must succeed: {}",
        r.stderr
    );
    assert!(
        r.stdout.contains("no sources melded")
            && r.stdout.contains("mind meld <owner/repo>")
            && r.stdout.contains("to add one"),
        "recall empty message must match the standard phrasing: {}",
        r.stdout
    );
}

#[test]
fn no_sources_melded_phrasing_probe() {
    // spec: CLI-187 -- `probe` with no sources uses the same phrase.
    let sb = Sandbox::bare("cli187-probe-test");
    let r = sb.mind(&["probe", "anything"]);
    assert!(
        r.success,
        "probe with no sources must succeed: {}",
        r.stderr
    );
    assert_eq!(
        r.stdout.trim(),
        "no sources melded; run `mind meld <owner/repo>` to add one",
        "probe empty message must match the standard phrasing"
    );
}
