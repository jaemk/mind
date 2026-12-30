//! Integration tests for update hooks and for an item's own hook declaration
//! sites.
//!
//! Each test drives the real `mind` binary against a hermetic, network-free
//! fixture (local git repo, isolated MIND_HOME/CLAUDE_HOME).
//!
//! Spec coverage:
//!   HOOK-121: a source's update hooks run at `upgrade`, never at `meld`, and
//!             are baselined at the meld commit so an unmoved source runs none
//!   HOOK-122: update hooks supersede install hooks on an update; a source that
//!             declares none re-runs its install hooks unchanged
//!   HOOK-124: an update hook's run is recorded under its own event, so it is
//!             not re-offered at the same commit and does not alias the install
//!             hook's record
//!   HOOK-55:  a recorded install hook the source no longer declares is not
//!             replayed from local state
//!   HOOK-56:  a consumer `--install-hook` override covers the update event too
//!   HOOK-206, HOOK-207: `hooks list`, `hooks run`, and a re-meld use the
//!             recorded override and curated hooks
//!   HOOK-125: an item's update hooks replace its install hooks on a re-install
//!   HOOK-130: `install:`/`update:`/`uninstall:` frontmatter on any kind
//!   HOOK-131: a scoped `mind.toml` in a skill's own directory
//!   HOOK-133: an item manifest is item content: copied into the store, hashed
//!   CLI-250:  `--accept-hooks=<events>` gates install and update separately

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;

use crate::common;
use common::{git, write};

use crate::COUNTER;

struct Sandbox {
    base: PathBuf,
    source: PathBuf,
    mind_home: PathBuf,
    claude_home: PathBuf,
}

struct Run {
    stdout: String,
    stderr: String,
    success: bool,
}

impl Sandbox {
    fn new(name: &str) -> Sandbox {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let base = std::env::temp_dir().join(format!("mind-uh-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let source = base.join(name);
        let sb = Sandbox {
            base: base.clone(),
            source: source.clone(),
            mind_home: base.join("mind"),
            claude_home: base.join("claude"),
        };
        write(&source.join("README.md"), "# fixture\n");
        git(&source, &["-c", "init.defaultBranch=main", "init", "-q"]);
        git(&source, &["config", "user.email", "t@t"]);
        git(&source, &["config", "user.name", "t"]);
        git(&source, &["add", "-A"]);
        git(&source, &["commit", "-qm", "initial"]);
        sb
    }

    fn mind(&self, args: &[&str]) -> Run {
        let out = Command::new(env!("CARGO_BIN_EXE_mind"))
            .args(args)
            .env("MIND_HOME", &self.mind_home)
            .env("CLAUDE_HOME", &self.claude_home)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(Stdio::null())
            .output()
            .expect("run mind");
        Run {
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
            success: out.status.success(),
        }
    }

    fn write_and_commit(&self, rel: &str, contents: &str) {
        write(&self.source.join(rel), contents);
        git(&self.source, &["add", "-A"]);
        git(&self.source, &["commit", "-qm", "fixture"]);
    }

    fn source_spec(&self) -> String {
        self.source.to_string_lossy().into_owned()
    }

    /// The registry identity a local-path meld gives this fixture:
    /// `local/<parent dir>/<repo dir>` (STO-13).
    fn source_id(&self) -> String {
        let owner = self
            .base
            .file_name()
            .expect("base has a name")
            .to_string_lossy();
        let repo = self
            .source
            .file_name()
            .expect("source has a name")
            .to_string_lossy();
        format!("local/{owner}/{repo}")
    }

    /// A shell command appending one line to an absolute sandbox path, so a
    /// test can count how many times a hook ran (not just whether it ran).
    fn tally(&self, name: &str) -> String {
        format!("echo ran >> {}", self.base.join(name).display())
    }

    /// How many times the hook writing `name` has run.
    fn runs(&self, name: &str) -> usize {
        std::fs::read_to_string(self.base.join(name))
            .map(|s| s.lines().count())
            .unwrap_or(0)
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

// ---------------------------------------------------------------------------
// Source update hooks (HOOK-121, HOOK-122, HOOK-124)
// ---------------------------------------------------------------------------

/// A source that declares an update hook runs it at `upgrade` INSTEAD of
/// re-running its install hook, and does not run it at `meld`.
#[test]
fn source_update_hook_replaces_the_install_rerun_at_upgrade() {
    // spec: HOOK-121 HOOK-122
    let sb = Sandbox::new("update-src");
    let install = sb.tally("install.log");
    let update = sb.tally("update.log");
    sb.write_and_commit(
        "mind.toml",
        &format!(
            "[[hooks]]\nrun = \"{install}\"\n\n[[hooks]]\nrun = \"{update}\"\nevent = \"update\"\n"
        ),
    );

    let r = sb.mind(&[
        "meld",
        &sb.source_spec(),
        "--accept-hooks=install,update,uninstall",
        "--register-only",
    ]);
    assert!(r.success, "meld: {}", r.stderr);
    assert_eq!(sb.runs("install.log"), 1, "meld runs the install hook");
    assert_eq!(
        sb.runs("update.log"),
        0,
        "an update hook must not run at meld: {}",
        r.stdout
    );

    // The source advances.
    sb.write_and_commit("README.md", "# fixture v2\n");
    assert!(sb.mind(&["sync"]).success, "sync must succeed");

    let r = sb.mind(&[
        "upgrade",
        "--yes",
        "--accept-hooks=install,update,uninstall",
    ]);
    assert!(r.success, "upgrade: {}\n{}", r.stdout, r.stderr);
    assert_eq!(
        sb.runs("update.log"),
        1,
        "the update hook must run at upgrade: {}",
        r.stdout
    );
    assert_eq!(
        sb.runs("install.log"),
        1,
        "the install hook must NOT be re-run when an update hook exists: {}",
        r.stdout
    );
}

/// `--accept-hooks=<events>` accepts only the named events: `install` alone
/// leaves an update hook to the non-TTY skip, and `update` then runs it.
#[test]
fn accept_hooks_events_gate_install_and_update_separately() {
    // spec: CLI-250 HOOK-150
    let sb = Sandbox::new("accept-src");
    let install = sb.tally("install.log");
    let update = sb.tally("update.log");
    sb.write_and_commit(
        "mind.toml",
        &format!(
            "[[hooks]]\nrun = \"{install}\"\n\n[[hooks]]\nrun = \"{update}\"\nevent = \"update\"\n"
        ),
    );

    let r = sb.mind(&[
        "meld",
        &sb.source_spec(),
        "--accept-hooks=update",
        "--register-only",
    ]);
    assert!(r.success, "meld: {}", r.stderr);
    assert_eq!(
        sb.runs("install.log"),
        0,
        "--accept-hooks=update must not accept an install hook: {}",
        r.stdout
    );
    let r = sb.mind(&[
        "meld",
        &sb.source_spec(),
        "--accept-hooks=install",
        "--register-only",
    ]);
    assert!(r.success, "re-meld: {}", r.stderr);
    assert_eq!(
        sb.runs("install.log"),
        1,
        "the install hook runs: {}",
        r.stdout
    );

    sb.write_and_commit("README.md", "# fixture v2\n");
    let r = sb.mind(&["upgrade", "--yes", "--accept-hooks=install"]);
    assert!(r.success, "upgrade: {}\n{}", r.stdout, r.stderr);
    assert_eq!(
        sb.runs("update.log"),
        0,
        "--accept-hooks=install must not accept an update hook: {}",
        r.stdout
    );

    let r = sb.mind(&["upgrade", "--yes", "--accept-hooks=update"]);
    assert!(r.success, "upgrade: {}\n{}", r.stdout, r.stderr);
    assert_eq!(
        sb.runs("update.log"),
        1,
        "--accept-hooks=update runs the pending update hook: {}",
        r.stdout
    );
    assert_eq!(sb.runs("install.log"), 1);
}

/// A source that declares no update hook keeps the unchanged behavior: its
/// install hook is re-offered when the source advances.
#[test]
fn source_without_an_update_hook_reruns_its_install_hook() {
    // spec: HOOK-122 HOOK-11
    let sb = Sandbox::new("plain-src");
    let install = sb.tally("install.log");
    sb.write_and_commit("mind.toml", &format!("[[hooks]]\nrun = \"{install}\"\n"));

    let r = sb.mind(&[
        "meld",
        &sb.source_spec(),
        "--accept-hooks=install,update,uninstall",
        "--register-only",
    ]);
    assert!(r.success, "meld: {}", r.stderr);
    assert_eq!(sb.runs("install.log"), 1);

    sb.write_and_commit("README.md", "# fixture v2\n");
    assert!(sb.mind(&["sync"]).success, "sync must succeed");
    let r = sb.mind(&[
        "upgrade",
        "--yes",
        "--accept-hooks=install,update,uninstall",
    ]);
    assert!(r.success, "upgrade: {}\n{}", r.stdout, r.stderr);
    assert_eq!(
        sb.runs("install.log"),
        2,
        "an advanced source re-runs its install hook: {}",
        r.stdout
    );
}

/// An update hook's run is recorded against the commit it ran at, so a second
/// `upgrade` at the same commit does not run it again.
#[test]
fn source_update_hook_is_recorded_and_not_rerun_at_the_same_commit() {
    // spec: HOOK-124
    let sb = Sandbox::new("recorded-src");
    let update = sb.tally("update.log");
    sb.write_and_commit(
        "mind.toml",
        &format!("[[hooks]]\nrun = \"{update}\"\nevent = \"update\"\n"),
    );

    assert!(
        sb.mind(&[
            "meld",
            &sb.source_spec(),
            "--accept-hooks=install,update,uninstall",
            "--register-only",
        ])
        .success
    );
    sb.write_and_commit("README.md", "# fixture v2\n");
    assert!(sb.mind(&["sync"]).success);
    assert!(
        sb.mind(&[
            "upgrade",
            "--yes",
            "--accept-hooks=install,update,uninstall"
        ])
        .success
    );
    assert_eq!(sb.runs("update.log"), 1);

    // Nothing advanced: the recorded run-commit is current, so nothing pends.
    let r = sb.mind(&[
        "upgrade",
        "--yes",
        "--accept-hooks=install,update,uninstall",
    ]);
    assert!(r.success, "second upgrade: {}\n{}", r.stdout, r.stderr);
    assert_eq!(
        sb.runs("update.log"),
        1,
        "an update hook recorded at the current commit must not re-run: {}",
        r.stdout
    );
}

/// `meld` then `upgrade` with the source sitting on the very commit it was
/// melded at runs NO update hook: the update event means the source has moved,
/// and it has not. Only once it advances does the hook become pending.
#[test]
fn an_unmoved_source_runs_no_update_hook_on_the_first_upgrade() {
    // spec: HOOK-121
    let sb = Sandbox::new("baseline-src");
    let update = sb.tally("update.log");
    sb.write_and_commit(
        "mind.toml",
        &format!("[[hooks]]\nrun = \"{update}\"\nevent = \"update\"\n"),
    );

    let r = sb.mind(&[
        "meld",
        &sb.source_spec(),
        "--accept-hooks=install,update,uninstall",
        "--register-only",
    ]);
    assert!(r.success, "meld: {}", r.stderr);
    assert_eq!(
        sb.runs("update.log"),
        0,
        "an update hook must not run at meld"
    );

    // Nothing moved. `sync` records the same commit; `upgrade` must find the
    // update hook settled at it.
    assert!(sb.mind(&["sync"]).success, "sync must succeed");
    let r = sb.mind(&[
        "upgrade",
        "--yes",
        "--accept-hooks=install,update,uninstall",
    ]);
    assert!(r.success, "upgrade: {}\n{}", r.stdout, r.stderr);
    assert_eq!(
        sb.runs("update.log"),
        0,
        "an unmoved source must not run its update hook: {}\n{}",
        r.stdout,
        r.stderr
    );

    // `hooks list` reports the baseline as such, not as a run that happened.
    let r = sb.mind(&["hooks", "list", &sb.source_id()]);
    assert!(r.success, "hooks list: {}\n{}", r.stdout, r.stderr);
    assert!(
        r.stdout.contains("recorded at meld"),
        "the baseline must not be reported as a run: {}",
        r.stdout
    );

    // The source advances: now it is pending and runs.
    sb.write_and_commit("README.md", "# fixture v2\n");
    assert!(sb.mind(&["sync"]).success);
    let r = sb.mind(&[
        "upgrade",
        "--yes",
        "--accept-hooks=install,update,uninstall",
    ]);
    assert!(r.success, "upgrade: {}\n{}", r.stdout, r.stderr);
    assert_eq!(
        sb.runs("update.log"),
        1,
        "an advanced source runs its update hook: {}",
        r.stdout
    );
}

/// One command declared for BOTH events is two records, keyed by event. An
/// install run at the current commit must not settle the update hook: keyed by
/// command alone, `hooks run --event update` would exit 0 having run nothing.
#[test]
fn an_install_run_does_not_settle_the_same_command_on_the_update_event() {
    // spec: HOOK-124
    let sb = Sandbox::new("aliased-src");
    let both = sb.tally("both.log");
    sb.write_and_commit(
        "mind.toml",
        &format!(
            "[[hooks]]\nrun = \"{both}\"\n\n[[hooks]]\nrun = \"{both}\"\nevent = \"update\"\n"
        ),
    );

    let r = sb.mind(&[
        "meld",
        &sb.source_spec(),
        "--accept-hooks=install,update,uninstall",
        "--register-only",
    ]);
    assert!(r.success, "meld: {}", r.stderr);
    assert_eq!(sb.runs("both.log"), 1, "the install hook ran at meld");

    // Advance, then run the INSTALL hook on demand at the new commit, so its
    // record sits exactly at the source's current commit.
    sb.write_and_commit("README.md", "# fixture v2\n");
    assert!(sb.mind(&["sync"]).success);
    let r = sb.mind(&[
        "hooks",
        "run",
        &sb.source_id(),
        "--event",
        "install",
        "--accept-hooks=install,update,uninstall",
    ]);
    assert!(r.success, "hooks run install: {}\n{}", r.stdout, r.stderr);
    assert_eq!(
        sb.runs("both.log"),
        2,
        "the install hook ran at the new commit"
    );

    // The update hook's own record is still the meld baseline, so it is pending
    // at this commit and must run.
    let r = sb.mind(&[
        "hooks",
        "run",
        &sb.source_id(),
        "--event",
        "update",
        "--accept-hooks=install,update,uninstall",
    ]);
    assert!(r.success, "hooks run update: {}\n{}", r.stdout, r.stderr);
    assert_eq!(
        sb.runs("both.log"),
        3,
        "the update hook is not settled by the install hook's run: {}\n{}",
        r.stdout,
        r.stderr
    );
}

/// A linked directory that is not a git repository has no commit to compare a
/// hook's run with, before and after a `sync` alike.
#[test]
fn hooks_of_a_directory_without_a_commit_run_once() {
    // spec: HOOK-208 STO-107 CLI-314
    let sb = Sandbox::new("plain-src");
    std::fs::remove_dir_all(sb.source.join(".git")).expect("drop the repository");
    let install = sb.tally("install.log");
    let update = sb.tally("update.log");
    write(
        &sb.source.join("mind.toml"),
        &format!(
            "[[hooks]]\nrun = \"{install}\"\n\n[[hooks]]\nrun = \"{update}\"\nevent = \"update\"\n"
        ),
    );
    write(
        &sb.source.join("rules/r.md"),
        "---\ndescription: r\n---\n# r\n",
    );
    let id = sb.source_id();
    let ok = |args: &[&str]| {
        let r = sb.mind(args);
        assert!(r.success, "{args:?}: {}\n{}", r.stdout, r.stderr);
        r.stdout
    };
    let commits = || -> [serde_json::Value; 4] {
        let json = |args: &[&str]| -> serde_json::Value {
            serde_json::from_str(&ok(args)).expect("one JSON document")
        };
        let all = json(&["recall", "--json"]);
        [
            all["items"][0]["commit"].clone(),
            all["items"][0]["items"][0]["commit"].clone(),
            json(&["recall", "--sources", "--json"])["items"][0]["commit"].clone(),
            json(&["recall", "rule:r", "--json"])["commit"].clone(),
        ]
    };

    ok(&["meld", &sb.source_spec(), "--yes", "--accept-hooks"]);
    for step in ["after meld", "after sync"] {
        let list = ok(&["hooks", "list", &id]);
        assert!(
            list.contains("  ran\n") && list.contains("  not pending (recorded at meld)\n"),
            "{step}: {list}"
        );
        assert_eq!(
            commits(),
            [const { serde_json::Value::Null }; 4],
            "{step}: every commit is null"
        );
        let sources = ok(&["recall", "--sources"]);
        assert!(sources.contains("[- "), "{step}: {sources}");
        ok(&["upgrade", "--no-sync", "--yes", "--accept-hooks"]);
        let sync = ok(&["sync"]);
        assert!(sync.contains("up to date (-)"), "{step}: {sync}");
    }
    assert_eq!((sb.runs("install.log"), sb.runs("update.log")), (1, 0));

    // On demand the update hook runs, and then it is settled too.
    ok(&["hooks", "run", &id, "--event", "update", "--accept-hooks"]);
    ok(&["hooks", "run", &id, "--event", "update", "--accept-hooks"]);
    assert_eq!(sb.runs("update.log"), 1);

    // The first commit makes it pending.
    git(&sb.source, &["-c", "init.defaultBranch=main", "init", "-q"]);
    git(&sb.source, &["config", "user.email", "t@t"]);
    git(&sb.source, &["config", "user.name", "t"]);
    git(&sb.source, &["add", "-A"]);
    git(&sb.source, &["commit", "-qm", "initial"]);
    ok(&["sync"]);
    let list = ok(&["hooks", "list", &id]);
    assert_eq!(
        list.matches("pending (last ran without a commit)").count(),
        2,
        "{list}"
    );
    ok(&["upgrade", "--yes", "--accept-hooks"]);
    assert_eq!((sb.runs("install.log"), sb.runs("update.log")), (1, 2));
}

/// A home written by an older `mind` may hold an empty commit.
#[test]
fn an_empty_commit_in_sources_json_is_shown_as_none() {
    // spec: STO-107 CLI-314
    let sb = Sandbox::new("old-plain-src");
    std::fs::remove_dir_all(sb.source.join(".git")).expect("drop the repository");
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);
    let file = sb.mind_home.join("sources.json");
    let state = std::fs::read_to_string(&file).expect("read sources.json");
    let mut state: serde_json::Value = serde_json::from_str(&state).expect("sources.json parses");
    state["sources"][0]["commit"] = "".into();
    write(&file, &state.to_string());

    let r = sb.mind(&["recall", "--sources", "--json"]);
    let doc: serde_json::Value = serde_json::from_str(&r.stdout).expect("one JSON document");
    assert_eq!(doc["items"][0]["commit"], serde_json::Value::Null);
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(
        r.stdout.contains("(source @ -)"),
        "{} {}",
        r.stdout,
        r.stderr
    );
}

/// A `hooks run` whose every hook is held back by the pending filter says so,
/// names the commit, and prints the `--force` invocation, instead of exiting 0
/// in silence (which reads as "this source declares no hooks").
#[test]
fn hooks_run_reports_nothing_pending_instead_of_exiting_silently() {
    // spec: HOOK-126
    let sb = Sandbox::new("settled-src");
    let install = sb.tally("install.log");
    sb.write_and_commit("mind.toml", &format!("[[hooks]]\nrun = \"{install}\"\n"));

    assert!(
        sb.mind(&[
            "meld",
            &sb.source_spec(),
            "--accept-hooks=install,update,uninstall",
            "--register-only",
        ])
        .success
    );
    assert_eq!(sb.runs("install.log"), 1);

    let r = sb.mind(&[
        "hooks",
        "run",
        &sb.source_id(),
        "--accept-hooks=install,update,uninstall",
    ]);
    assert!(r.success, "hooks run: {}\n{}", r.stdout, r.stderr);
    assert_eq!(sb.runs("install.log"), 1, "nothing pending, so nothing ran");
    let out = format!("{}{}", r.stdout, r.stderr);
    assert!(
        out.contains("nothing pending") && out.contains("--force"),
        "a run with nothing pending must say so and name --force: {out}"
    );

    // And `--force` does run it, which is what the note advertises.
    let r = sb.mind(&[
        "hooks",
        "run",
        &sb.source_id(),
        "--force",
        "--accept-hooks=install,update,uninstall",
    ]);
    assert!(r.success, "forced hooks run: {}\n{}", r.stdout, r.stderr);
    assert_eq!(
        sb.runs("install.log"),
        2,
        "--force re-runs the settled hook"
    );
}

/// A recorded install hook the source has since WITHDRAWN is not re-offered at
/// the next `upgrade`: the record says the command ran, never that the source
/// still stands behind it.
#[test]
fn a_withdrawn_install_hook_is_not_replayed_at_upgrade() {
    // spec: HOOK-55
    let sb = Sandbox::new("withdrawn-src");
    let install = sb.tally("install.log");
    sb.write_and_commit("mind.toml", &format!("[[hooks]]\nrun = \"{install}\"\n"));

    assert!(
        sb.mind(&[
            "meld",
            &sb.source_spec(),
            "--accept-hooks=install,update,uninstall",
            "--register-only",
        ])
        .success
    );
    assert_eq!(sb.runs("install.log"), 1);

    // The source withdraws the hook and advances.
    sb.write_and_commit("mind.toml", "[source]\ndescription = \"no hooks\"\n");
    assert!(sb.mind(&["sync"]).success);
    let r = sb.mind(&[
        "upgrade",
        "--yes",
        "--accept-hooks=install,update,uninstall",
    ]);
    assert!(r.success, "upgrade: {}\n{}", r.stdout, r.stderr);
    assert_eq!(
        sb.runs("install.log"),
        1,
        "a command the source no longer declares must not be replayed: {}\n{}",
        r.stdout,
        r.stderr
    );
}

/// A curator's `[[discover.sources.hooks]]` update entry (DSC-61) is recorded
/// on the nested source at `meld` and offered at `upgrade`. It is declared in
/// the parent's manifest, so without the record it is invisible to the upgrade
/// selector and can never run at all.
#[test]
fn a_curated_update_hook_runs_at_upgrade_and_not_at_meld() {
    // spec: HOOK-127 HOOK-121
    let nested = Sandbox::new("curated-nested");
    let registry = Sandbox::new("curated-registry");
    let update = registry.tally("curated-update.log");
    registry.write_and_commit(
        "mind.toml",
        &format!(
            "[[discover.sources]]\nsource = \"{}\"\n\n\
             [[discover.sources.hooks]]\nrun = \"{update}\"\nevent = \"update\"\n",
            nested.source_spec()
        ),
    );

    let r = registry.mind(&[
        "meld",
        &registry.source_spec(),
        "--accept-hooks=install,update,uninstall",
        "--register-only",
    ]);
    assert!(r.success, "meld: {}\n{}", r.stdout, r.stderr);
    assert_eq!(
        registry.runs("curated-update.log"),
        0,
        "an update hook must not run at meld: {}",
        r.stdout
    );

    // The nested source advances.
    nested.write_and_commit("README.md", "# fixture v2\n");
    assert!(registry.mind(&["sync"]).success, "sync must succeed");
    let r = registry.mind(&[
        "upgrade",
        "--yes",
        "--accept-hooks=install,update,uninstall",
    ]);
    assert!(r.success, "upgrade: {}\n{}", r.stdout, r.stderr);
    assert_eq!(
        registry.runs("curated-update.log"),
        1,
        "the curated update hook must run at upgrade: {}\n{}",
        r.stdout,
        r.stderr
    );
}

/// A consumer who melded with `--install-hook` keeps their command on the
/// update path too: a source that moves its command to `event = "update"` does
/// not slip past the override, and the consumer's own command still runs.
#[test]
fn a_meld_install_hook_override_covers_the_update_event() {
    // spec: HOOK-56 HOOK-122
    let sb = Sandbox::new("override-src");
    let theirs = sb.tally("theirs.log");
    let mine = sb.tally("mine.log");
    sb.write_and_commit("mind.toml", &format!("[[hooks]]\nrun = \"{theirs}\"\n"));

    let r = sb.mind(&[
        "meld",
        &sb.source_spec(),
        "--install-hook",
        &mine,
        "--accept-hooks=install,update,uninstall",
        "--register-only",
    ]);
    assert!(r.success, "meld: {}\n{}", r.stdout, r.stderr);
    assert_eq!(sb.runs("mine.log"), 1, "the consumer's command ran");
    assert_eq!(
        sb.runs("theirs.log"),
        0,
        "the author's command was replaced"
    );

    // The source moves the same command to the update event and advances.
    sb.write_and_commit(
        "mind.toml",
        &format!("[[hooks]]\nrun = \"{theirs}\"\nevent = \"update\"\n"),
    );
    assert!(sb.mind(&["sync"]).success);
    let r = sb.mind(&[
        "upgrade",
        "--yes",
        "--accept-hooks=install,update,uninstall",
    ]);
    assert!(r.success, "upgrade: {}\n{}", r.stdout, r.stderr);
    assert_eq!(
        sb.runs("theirs.log"),
        0,
        "the override must cover the update event: {}\n{}",
        r.stdout,
        r.stderr
    );
    assert_eq!(
        sb.runs("mine.log"),
        2,
        "the consumer's command is what runs on the update path: {}\n{}",
        r.stdout,
        r.stderr
    );
}

/// The replaced hook stays replaced on a re-meld, whose hook pass runs before
/// the install step.
#[test]
fn a_remeld_runs_the_override_and_not_the_replaced_hook() {
    // spec: HOOK-207 HOOK-56
    let sb = Sandbox::new("remeld-override");
    let theirs = sb.tally("theirs.log");
    let mine = sb.tally("mine.log");
    sb.write_and_commit("mind.toml", &format!("[[hooks]]\nrun = \"{theirs}\"\n"));
    let spec = sb.source_spec();
    let r = sb.mind(&[
        "meld",
        &spec,
        "--install-hook",
        &mine,
        "--accept-hooks",
        "--register-only",
    ]);
    assert!(r.success, "meld: {}\n{}", r.stdout, r.stderr);
    assert_eq!(sb.runs("mine.log"), 1);

    // Nothing moved: the override already ran at this commit.
    let r = sb.mind(&["meld", &spec, "--yes", "--accept-hooks"]);
    assert!(r.success, "re-meld: {}\n{}", r.stdout, r.stderr);
    assert_eq!((sb.runs("mine.log"), sb.runs("theirs.log")), (1, 0));

    // `--force` offers it again.
    let r = sb.mind(&["meld", &spec, "--yes", "--accept-hooks", "--force"]);
    assert!(r.success, "forced re-meld: {}\n{}", r.stdout, r.stderr);
    assert_eq!((sb.runs("mine.log"), sb.runs("theirs.log")), (2, 0));
}

/// An override stands in for the update hooks too, so it is recorded at the
/// meld commit as they are: an unmoved source has nothing pending.
#[test]
fn an_override_is_not_pending_for_the_update_event_at_the_meld_commit() {
    // spec: HOOK-121 HOOK-56
    let sb = Sandbox::new("override-baseline");
    let theirs = sb.tally("theirs.log");
    let mine = sb.tally("mine.log");
    sb.write_and_commit(
        "mind.toml",
        &format!(
            "[[hooks]]\nrun = \"{theirs}\"\n\n[[hooks]]\nrun = \"{theirs}\"\nevent = \"update\"\n"
        ),
    );
    let r = sb.mind(&[
        "meld",
        &sb.source_spec(),
        "--install-hook",
        &mine,
        "--accept-hooks",
        "--register-only",
    ]);
    assert!(r.success, "meld: {}\n{}", r.stdout, r.stderr);

    let r = sb.mind(&["upgrade", "--yes", "--accept-hooks"]);
    assert!(r.success, "upgrade: {}\n{}", r.stdout, r.stderr);
    assert_eq!((sb.runs("mine.log"), sb.runs("theirs.log")), (1, 0));

    sb.write_and_commit("README.md", "# fixture v2\n");
    let r = sb.mind(&["upgrade", "--yes", "--accept-hooks"]);
    assert!(r.success, "upgrade: {}\n{}", r.stdout, r.stderr);
    assert_eq!((sb.runs("mine.log"), sb.runs("theirs.log")), (2, 0));
}

/// `hooks list` shows the override as the hook in effect, and the declared
/// hooks it replaced as replaced.
#[test]
fn hooks_list_shows_an_override_and_what_it_replaced() {
    // spec: HOOK-206 CLI-220
    let sb = Sandbox::new("override-list");
    sb.write_and_commit(
        "mind.toml",
        "[[hooks]]\nrun = \"echo theirs\"\noptional = true\n\n\
         [[hooks]]\nrun = \"echo gone\"\nevent = \"uninstall\"\n",
    );
    let r = sb.mind(&[
        "meld",
        &sb.source_spec(),
        "--install-hook",
        "echo mine",
        "--accept-hooks",
        "--register-only",
    ]);
    assert!(r.success, "meld: {}\n{}", r.stdout, r.stderr);

    let r = sb.mind(&["hooks", "list", "override-list"]);
    assert!(r.success, "{}", r.stderr);
    assert!(
        r.stdout
            .contains("[install] required  \"echo mine\"  ran at "),
        "{}",
        r.stdout
    );
    assert!(
        r.stdout
            .contains("[install] optional  \"echo theirs\"  replaced by --install-hook"),
        "{}",
        r.stdout
    );

    let r = sb.mind(&["hooks", "list", "override-list", "--json"]);
    let doc: serde_json::Value = serde_json::from_str(&r.stdout).unwrap();
    let hooks = doc["sources"][0]["hooks"].as_array().unwrap();
    assert_eq!(hooks.len(), 3, "no update row, none is declared: {doc}");
    assert_eq!(hooks[0]["command"], "echo mine", "{doc}");
    assert!(hooks[0].get("replaced_by").is_none(), "{doc}");
    assert_eq!(hooks[1]["command"], "echo theirs", "{doc}");
    assert_eq!(hooks[1]["replaced_by"], "echo mine", "{doc}");
    assert!(hooks[2].get("replaced_by").is_none(), "{doc}");
}

/// A curator's hooks for a source are declared in the curator's `mind.toml`.
/// `hooks list`, `hooks run`, and a re-meld read them from the record, so one
/// skipped at `meld` can still be run.
#[test]
fn a_skipped_curated_install_hook_can_be_listed_and_run() {
    // spec: HOOK-206 HOOK-207 HOOK-127
    let nested = Sandbox::new("curated-run");
    let registry = Sandbox::new("curated-run-registry");
    let install = registry.tally("curated.log");
    registry.write_and_commit(
        "mind.toml",
        &format!(
            "[[discover.sources]]\nsource = \"{}\"\n\n\
             [[discover.sources.hooks]]\nname = \"setup\"\nrun = \"{install}\"\noptional = true\n",
            nested.source_spec()
        ),
    );
    let r = registry.mind(&["meld", &registry.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}\n{}", r.stdout, r.stderr);
    assert_eq!(registry.runs("curated.log"), 0, "skipped without consent");

    let id = nested.source_id();
    let r = registry.mind(&["hooks", "list", &id]);
    assert!(
        r.stdout.contains("[install] optional") && r.stdout.contains("pending (never ran)"),
        "{}\n{}",
        r.stdout,
        r.stderr
    );
    let r = registry.mind(&["hooks", "run", &id, "--accept-hooks"]);
    assert!(r.success, "hooks run: {}\n{}", r.stdout, r.stderr);
    assert!(
        r.stdout.contains("running install hook 'setup'"),
        "{}",
        r.stdout
    );
    assert_eq!(registry.runs("curated.log"), 1);

    // A `mind.toml` that declares neither discovery nor hooks changes nothing.
    nested.write_and_commit("mind.toml", "[source]\ndescription = \"d\"\n");
    assert!(registry.mind(&["sync"]).success);
    let spec = nested.source_spec();
    let r = registry.mind(&["meld", &spec, "--yes", "--accept-hooks"]);
    assert!(r.success, "re-meld: {}\n{}", r.stdout, r.stderr);
    assert_eq!(registry.runs("curated.log"), 2, "{}", r.stdout);

    // One that declares a hook of its own does.
    nested.write_and_commit("mind.toml", "[[hooks]]\nrun = \"true\"\n");
    assert!(registry.mind(&["sync"]).success);
    let r = registry.mind(&["meld", &spec, "--yes", "--accept-hooks"]);
    assert!(r.success, "re-meld: {}\n{}", r.stdout, r.stderr);
    assert_eq!(registry.runs("curated.log"), 2, "{}", r.stdout);
    let r = registry.mind(&["hooks", "list", &id]);
    assert!(!r.stdout.contains("curated.log"), "{}", r.stdout);
}

/// An item whose hooks all ran at its commit says so, as a source does.
#[test]
fn hooks_run_reports_nothing_pending_for_an_item() {
    // spec: HOOK-126 HOOK-110
    let sb = Sandbox::new("settled-item");
    let install = sb.tally("install.log");
    sb.write_and_commit(
        "skills/one/SKILL.md",
        &format!("---\nname: one\ndescription: d\ninstall: \"{install}\"\n---\n# one\n"),
    );
    let r = sb.mind(&["meld", &sb.source_spec(), "--yes", "--accept-hooks"]);
    assert!(r.success, "meld: {}\n{}", r.stdout, r.stderr);
    assert_eq!(sb.runs("install.log"), 1);

    let r = sb.mind(&["hooks", "run", "settled-item#one", "--accept-hooks"]);
    assert!(r.success, "hooks run: {}\n{}", r.stdout, r.stderr);
    assert_eq!(sb.runs("install.log"), 1);
    let command = format!(
        "mind hooks run '{}#skill:one' --event install --force",
        sb.source_id()
    );
    assert!(
        r.stdout.contains("nothing pending for") && r.stdout.contains(&command),
        "{}\n{}",
        r.stdout,
        r.stderr
    );
}

// ---------------------------------------------------------------------------
// Item update hooks (HOOK-125)
// ---------------------------------------------------------------------------

/// An item's update hooks replace its install hooks when the item is
/// re-installed over an existing install; a first install runs the install
/// hooks.
#[test]
fn item_update_hook_replaces_the_install_hook_on_upgrade() {
    // spec: HOOK-125 HOOK-130
    let sb = Sandbox::new("item-src");
    let install = sb.tally("install.log");
    let update = sb.tally("update.log");
    sb.write_and_commit(
        "skills/scanner/SKILL.md",
        &format!(
            "---\ndescription: scanner\ninstall: {install}\nupdate: {update}\n---\n# scanner\n"
        ),
    );

    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    let r = sb.mind(&[
        "learn",
        "scanner",
        "--accept-hooks=install,update,uninstall",
    ]);
    assert!(r.success, "learn: {}\n{}", r.stdout, r.stderr);
    assert_eq!(sb.runs("install.log"), 1, "a first install runs `install`");
    assert_eq!(sb.runs("update.log"), 0, "a first install skips `update`");

    // The item's content changes upstream.
    sb.write_and_commit(
        "skills/scanner/SKILL.md",
        &format!(
            "---\ndescription: scanner\ninstall: {install}\nupdate: {update}\n---\n# scanner v2\n"
        ),
    );
    assert!(sb.mind(&["sync"]).success);
    let r = sb.mind(&[
        "upgrade",
        "--yes",
        "--accept-hooks=install,update,uninstall",
    ]);
    assert!(r.success, "upgrade: {}\n{}", r.stdout, r.stderr);
    assert_eq!(
        sb.runs("update.log"),
        1,
        "an upgraded item runs its update hook: {}",
        r.stdout
    );
    assert_eq!(
        sb.runs("install.log"),
        1,
        "an upgraded item must not re-run its install hook: {}",
        r.stdout
    );
}

/// A `learn` naming an already-installed item installs nothing (CLI-157), so it
/// runs neither the install nor the update hooks: the re-install path that
/// swaps update hooks in is `upgrade`, not a repeat `learn`.
#[test]
fn relearning_an_installed_item_is_a_no_op_and_runs_no_hook() {
    // spec: HOOK-125 CLI-157
    let sb = Sandbox::new("relearn-src");
    let install = sb.tally("install.log");
    let update = sb.tally("update.log");
    sb.write_and_commit(
        "skills/scanner/SKILL.md",
        &format!(
            "---\ndescription: scanner\ninstall: {install}\nupdate: {update}\n---\n# scanner\n"
        ),
    );

    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    assert!(
        sb.mind(&[
            "learn",
            "scanner",
            "--accept-hooks=install,update,uninstall"
        ])
        .success
    );
    assert_eq!(sb.runs("install.log"), 1);
    assert_eq!(sb.runs("update.log"), 0);

    // Same item, same name, already installed: nothing is installed again.
    let r = sb.mind(&[
        "learn",
        "scanner",
        "--accept-hooks=install,update,uninstall",
    ]);
    assert!(r.success, "re-learn: {}\n{}", r.stdout, r.stderr);
    assert!(
        r.stdout.contains("already installed"),
        "a repeat learn is a no-op: {}",
        r.stdout
    );
    assert_eq!(
        sb.runs("update.log"),
        0,
        "a no-op learn runs no update hook: {}",
        r.stdout
    );
    assert_eq!(
        sb.runs("install.log"),
        1,
        "a no-op learn re-runs no install hook: {}",
        r.stdout
    );
}

// ---------------------------------------------------------------------------
// Where an item declares its hooks (HOOK-130, HOOK-131, HOOK-133)
// ---------------------------------------------------------------------------

/// A skill declares its install hook in its own `SKILL.md` frontmatter, with no
/// root manifest involved, and it runs at `learn`.
#[test]
fn skill_frontmatter_install_hook_runs_at_learn() {
    // spec: HOOK-130
    let sb = Sandbox::new("fm-src");
    sb.write_and_commit(
        "skills/scanner/SKILL.md",
        "---\ndescription: scanner\ninstall: touch installed.sentinel\n---\n# scanner\n",
    );

    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    let r = sb.mind(&[
        "learn",
        "scanner",
        "--accept-hooks=install,update,uninstall",
    ]);
    assert!(r.success, "learn: {}\n{}", r.stdout, r.stderr);
    let store = sb.mind_home.join("store").join("skill").join("scanner");
    assert!(
        store.join("installed.sentinel").exists(),
        "the frontmatter install hook must run in the item's store dir: {}",
        r.stdout
    );
}

/// A skill declares its hooks in a scoped `mind.toml` in its own directory. The
/// manifest is item content: it is copied into the store, and editing it
/// upstream is drift the next `upgrade` picks up.
#[test]
fn item_directory_manifest_hook_runs_and_is_item_content() {
    // spec: HOOK-131 HOOK-133
    let sb = Sandbox::new("manifest-src");
    let install = sb.tally("install.log");
    let update = sb.tally("update.log");
    sb.write_and_commit(
        "skills/scanner/SKILL.md",
        "---\ndescription: scanner\n---\n# scanner\n",
    );
    sb.write_and_commit(
        "skills/scanner/mind.toml",
        &format!("[[hooks]]\nrun = \"{install}\"\nname = \"Set up\"\n"),
    );

    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    let r = sb.mind(&[
        "learn",
        "scanner",
        "--accept-hooks=install,update,uninstall",
    ]);
    assert!(r.success, "learn: {}\n{}", r.stdout, r.stderr);
    assert_eq!(
        sb.runs("install.log"),
        1,
        "the item manifest's install hook must run: {}",
        r.stdout
    );
    let store = sb.mind_home.join("store").join("skill").join("scanner");
    assert!(
        store.join("mind.toml").exists(),
        "the item manifest is copied into the store with the rest of the item"
    );

    // spec: HOOK-133 -- editing the manifest upstream is drift like any other
    // file change, and the upgraded item picks up the new hook set.
    sb.write_and_commit(
        "skills/scanner/mind.toml",
        &format!("[[hooks]]\nrun = \"{update}\"\nevent = \"update\"\n"),
    );
    assert!(sb.mind(&["sync"]).success);
    let r = sb.mind(&[
        "upgrade",
        "--yes",
        "--accept-hooks=install,update,uninstall",
    ]);
    assert!(r.success, "upgrade: {}\n{}", r.stdout, r.stderr);
    assert!(
        r.stdout.contains("upgraded skill:scanner"),
        "an edited item manifest is drift: {}",
        r.stdout
    );
    assert_eq!(
        sb.runs("update.log"),
        1,
        "the newly declared update hook runs on the upgrade: {}",
        r.stdout
    );
    assert_eq!(
        sb.runs("install.log"),
        1,
        "the replaced install hook must not run again: {}",
        r.stdout
    );
}
