//! Integration tests for `mind hooks run` and `mind hooks list`.
//!
//! Each test drives the real `mind` binary against a hermetic, network-free
//! fixture (local git repo, isolated MIND_HOME/CLAUDE_HOME).
//!
//! Spec coverage:
//!   HOOK-100: hooks run reuses the same disclosure+consent+run machinery
//!   HOOK-101: source install hooks recorded (pending check, already-ran skip,
//!             --force override)
//!   HOOK-102: item-level hooks (install/uninstall) run at the store location
//!   HOOK-103: --event build re-installs transactionally; error on source target
//!   HOOK-104: hooks list reports declared hooks without running them
//!   HOOK-105: an exact match against a registered source identity (including
//!             an item-link instance's `#path` identity) resolves as a source
//!             target ahead of the `#`-split item-ref heuristic
//!   HOOK-106: a skip for want of a terminal names the cause and the exact
//!             remedy, including the event the run selected
//!   HOOK-107: a source run that had work and could not consent to any of it
//!             is an error; nothing-to-do stays exit 0
//!   HOOK-108: the same accounting on item targets
//!   HOOK-109: the `MIND_TTY` seam, and the interactive branches it reaches
//!   CLI-194:  `hooks` verb and target parsing (source vs. item ref)
//!   CLI-195:  `hooks run` with --event and --force flags
//!   CLI-196:  `hooks list` subcommand

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;

use crate::common;
use common::{git, write};

use crate::{COUNTER, shell_split};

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
    /// The process exit code, so a test can pin CLI-175's "1 for a runtime
    /// error" rather than settling for "not zero".
    code: Option<i32>,
}

impl Sandbox {
    fn new(name: &str) -> Sandbox {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let base = std::env::temp_dir().join(format!("mind-hk-{}-{n}", std::process::id()));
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
            code: out.status.code(),
        }
    }

    /// Like [`Sandbox::mind`], but with extra environment variables and a
    /// piped stdin body. `MIND_TTY=1` (HOOK-109) plus a scripted reply is how
    /// a headless test reaches the interactive consent branches, which
    /// `Sandbox::mind` (stdin at `/dev/null`, no override) never takes.
    fn mind_env_stdin(&self, args: &[&str], envs: &[(&str, &str)], stdin: &str) -> Run {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_mind"));
        cmd.args(args)
            .env("MIND_HOME", &self.mind_home)
            .env("CLAUDE_HOME", &self.claude_home)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(Stdio::piped());
        for (key, value) in envs {
            cmd.env(key, value);
        }
        let mut child = cmd.spawn().expect("spawn mind");
        child
            .stdin
            .take()
            .expect("piped stdin")
            .write_all(stdin.as_bytes())
            .expect("write stdin");
        let out = child.wait_with_output().expect("run mind");
        Run {
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
            success: out.status.success(),
            code: out.status.code(),
        }
    }

    /// Like [`Sandbox::mind_env_stdin`], but bounded: the child is killed and
    /// the run flagged as timed out if it has not exited within `secs`.
    ///
    /// `mind_env_stdin` writes the whole reply and then blocks in
    /// `wait_with_output` with no deadline, so a run that prompts more times
    /// than the script answers -- or one that reads a reply the harness never
    /// sends -- would hang the suite instead of failing it. This variant also
    /// drains stdout and stderr on their own threads and writes stdin on a
    /// third, so neither a full output pipe nor a large reply can deadlock the
    /// parent against the child.
    fn mind_env_stdin_bounded(
        &self,
        args: &[&str],
        envs: &[(&str, &str)],
        stdin: &str,
        secs: u64,
    ) -> (Run, bool) {
        use std::io::Read as _;

        let mut cmd = Command::new(env!("CARGO_BIN_EXE_mind"));
        cmd.args(args)
            .env("MIND_HOME", &self.mind_home)
            .env("CLAUDE_HOME", &self.claude_home)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(Stdio::piped());
        for (key, value) in envs {
            cmd.env(key, value);
        }
        let mut child = cmd.spawn().expect("spawn mind");

        let mut sin = child.stdin.take().expect("piped stdin");
        let body = stdin.to_string();
        let writer = std::thread::spawn(move || {
            let _ = sin.write_all(body.as_bytes());
        });
        let mut sout = child.stdout.take().expect("piped stdout");
        let mut serr = child.stderr.take().expect("piped stderr");
        let out_t = std::thread::spawn(move || {
            let mut s = Vec::new();
            let _ = sout.read_to_end(&mut s);
            s
        });
        let err_t = std::thread::spawn(move || {
            let mut s = Vec::new();
            let _ = serr.read_to_end(&mut s);
            s
        });

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(secs);
        let mut status = None;
        while std::time::Instant::now() < deadline {
            match child.try_wait().expect("try_wait") {
                Some(s) => {
                    status = Some(s);
                    break;
                }
                None => std::thread::sleep(std::time::Duration::from_millis(20)),
            }
        }
        let timed_out = status.is_none();
        if timed_out {
            let _ = child.kill();
        }
        // Unconditional, so the child is reaped on both paths (`wait` returns
        // the status `try_wait` already collected when it succeeded).
        let _ = child.wait();
        let _ = writer.join();
        let stdout = String::from_utf8_lossy(&out_t.join().unwrap_or_default()).into_owned();
        let stderr = String::from_utf8_lossy(&err_t.join().unwrap_or_default()).into_owned();
        let run = Run {
            stdout,
            stderr,
            success: status.is_some_and(|s| s.success()),
            code: status.and_then(|s| s.code()),
        };
        (run, timed_out)
    }

    /// An absolute path inside this sandbox for a hook to touch. Hook working
    /// directories differ by target (a source hook runs in the clone dir, an
    /// item hook in the item's store dir), so a sentinel written to an absolute
    /// sandbox path is observable from the test whichever ran it.
    fn sentinel(&self, name: &str) -> PathBuf {
        self.base.join(name)
    }

    /// A `touch <abs>` shell command for [`Sandbox::sentinel`].
    fn touch(&self, name: &str) -> String {
        format!("touch {}", self.sentinel(name).display())
    }

    fn write_and_commit(&self, rel: &str, contents: &str) {
        write(&self.source.join(rel), contents);
        git(&self.source, &["add", "-A"]);
        git(&self.source, &["commit", "-qm", "fixture"]);
    }

    fn source_spec(&self) -> String {
        self.source.to_string_lossy().into_owned()
    }

    /// A `file://` item link into this sandbox's source repo (LNK-1).
    fn link(&self, tail: &str) -> String {
        format!("file://{}/{tail}", self.source.to_string_lossy())
    }

    /// The registered identity of an item-link instance for `path` (LNK-4):
    /// `local/<base>/<repo>#<path>`.
    fn link_identity(&self, path: &str) -> String {
        format!(
            "local/{}/{}#{path}",
            self.base.file_name().unwrap().to_string_lossy(),
            self.source.file_name().unwrap().to_string_lossy(),
        )
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

// ---------------------------------------------------------------------------
// Helper functions
// ---------------------------------------------------------------------------

/// Extract the CLI-181 JSON error envelope from a `--json` run's stdout.
///
/// Since CLI-217, `hooks_run`'s advisory notes route to stderr under `--json`
/// (see `hooks_run_json_stdout_is_only_the_envelope`), so stdout is normally
/// just the envelope already. This helper stays defensive regardless:
/// `print_json` pretty-prints, so the envelope begins at the first line that
/// is exactly `{`.
fn json_envelope(stdout: &str) -> serde_json::Value {
    let start = stdout
        .lines()
        .position(|l| l.trim_end() == "{")
        .unwrap_or_else(|| panic!("no JSON envelope found in stdout: {stdout:?}"));
    let body: String = stdout.lines().skip(start).collect::<Vec<_>>().join("\n");
    serde_json::from_str(&body)
        .unwrap_or_else(|e| panic!("envelope must parse as JSON ({e}): {body:?}"))
}

/// Initialise a second source git repo with a `mind.toml`, mirroring the setup
/// `Sandbox::new` does for the primary source.
fn init_source_repo(dir: &Path, mind_toml: &str) {
    write(&dir.join("README.md"), "# fixture\n");
    write(&dir.join("mind.toml"), mind_toml);
    git(dir, &["-c", "init.defaultBranch=main", "init", "-q"]);
    git(dir, &["config", "user.email", "t@t"]);
    git(dir, &["config", "user.name", "t"]);
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-qm", "initial"]);
}

/// Walk `mind_home` looking for a file named `filename` inside `sources/`.
/// Returns the first match found, if any.
fn find_sentinel(mind_home: &Path, filename: &str) -> Option<PathBuf> {
    let sources_dir = mind_home.join("sources");
    walk_find(&sources_dir, filename)
}

fn walk_find(dir: &Path, name: &str) -> Option<PathBuf> {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return None,
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if let Some(found) = walk_find(&path, name) {
                return Some(found);
            }
        } else if path.file_name().and_then(|n| n.to_str()) == Some(name) {
            return Some(path);
        }
    }
    None
}

/// Read a log file at an explicit path, returning non-empty lines.
/// Returns an empty vec if the file doesn't exist.
fn read_log_file(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(str::to_owned)
        .collect()
}

/// Read a log file located in the clone dir under mind_home/sources/, returning
/// non-empty lines. Returns an empty vec if the file doesn't exist.
#[allow(dead_code)]
fn read_log_in_clone(mind_home: &Path, filename: &str) -> Vec<String> {
    match find_sentinel(mind_home, filename) {
        None => vec![],
        Some(path) => std::fs::read_to_string(&path)
            .unwrap_or_default()
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(str::to_owned)
            .collect(),
    }
}

mod accounting;
mod fanout_pending;
mod identity;
mod list;
mod prediction;
mod run_item;
mod run_source;
mod seam_reach;
mod tty_seam;
mod update;
