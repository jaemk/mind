//! Integration tests for `mind absorb` (spec/absorb.md ABS-1..ABS-10).
//!
//! Each test drives the real `mind` binary against a hermetic fixture:
//! MIND_HOME/CLAUDE_HOME/destination pointed at temp dirs. No network.
//! All test assertions cite spec IDs via `// spec: ABS-N` comments.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;

use crate::common;
use common::git;

use crate::COUNTER;

// ---- Sandbox helpers --------------------------------------------------------

struct Sandbox {
    base: PathBuf,
    /// The destination source repo (the git repo items are moved into).
    dest: PathBuf,
    mind_home: PathBuf,
    /// The agent home (lobe).
    claude_home: PathBuf,
}

struct Run {
    stdout: String,
    stderr: String,
    success: bool,
}

impl Sandbox {
    fn new() -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let base = std::env::temp_dir().join(format!("mind-abs-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let dest = base.join("personal");
        let sb = Sandbox {
            base: base.clone(),
            dest: dest.clone(),
            mind_home: base.join("mind"),
            claude_home: base.join("claude"),
        };
        // Create and git-init the destination repo.
        git_init(&dest);
        sb
    }

    /// Run `mind <args>` with the sandbox environment.
    fn mind(&self, args: &[&str]) -> Run {
        self.run(args, None, &[])
    }

    /// Run `mind <args>` with additional env vars.
    fn mind_env(&self, args: &[&str], envs: &[(&str, &str)]) -> Run {
        self.run(args, None, envs)
    }

    fn run(&self, args: &[&str], input: Option<&str>, envs: &[(&str, &str)]) -> Run {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_mind"));
        cmd.args(args)
            .env("MIND_HOME", &self.mind_home)
            .env("CLAUDE_HOME", &self.claude_home)
            // Clear MIND_ABSORB_TO so tests don't bleed env from the OS.
            .env_remove("MIND_ABSORB_TO")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(Stdio::piped());
        for (k, v) in envs {
            cmd.env(k, v);
        }
        let mut child = cmd.spawn().expect("spawn mind");
        if let Some(text) = input {
            use std::io::Write;
            child
                .stdin
                .take()
                .unwrap()
                .write_all(text.as_bytes())
                .unwrap();
        }
        let out = child.wait_with_output().expect("wait mind");
        Run {
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
            success: out.status.success(),
        }
    }

    /// Place an unmanaged item in the lobe.
    /// Returns the path of the lobe entry.
    fn place_unmanaged_skill(&self, name: &str) -> PathBuf {
        let p = self.claude_home.join("skills").join(name);
        write_file(&p.join("SKILL.md"), &format!("# {name} skill\n"));
        p
    }

    fn place_unmanaged_agent(&self, name: &str) -> PathBuf {
        let p = self.claude_home.join("agents").join(format!("{name}.md"));
        write_file(&p, &format!("# {name} agent\n"));
        p
    }

    fn place_unmanaged_rule(&self, name: &str) -> PathBuf {
        let p = self.claude_home.join("rules").join(format!("{name}.md"));
        write_file(&p, &format!("# {name} rule\n"));
        p
    }

    fn place_unmanaged_command(&self, name: &str) -> PathBuf {
        let p = self.claude_home.join("commands").join(format!("{name}.md"));
        write_file(&p, &format!("# {name} command\n"));
        p
    }

    /// Place an unmanaged workflow in the lobe: a lobe's workflow is a bare
    /// `workflows/<name>.js` whose metadata lives in its `meta` object, not in
    /// frontmatter (WF-50).
    fn place_unmanaged_workflow(&self, name: &str) -> PathBuf {
        let p = self
            .claude_home
            .join("workflows")
            .join(format!("{name}.js"));
        write_file(
            &p,
            &format!(
                "export const meta = {{\n  \
                 name: '{name}',\n  \
                 description: 'Run the {name} pass',\n  \
                 phases: [{{ title: 'Go' }}],\n\
                 }}\n\
                 \n\
                 phase('Go')\n\
                 const done = await agent('Do the {name} work.')\n\
                 \n\
                 return done\n"
            ),
        );
        p
    }

    fn dest_spec(&self) -> String {
        self.dest.to_string_lossy().into_owned()
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

// ---- filesystem helpers -----------------------------------------------------

fn write_file(path: &Path, contents: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, contents).unwrap();
}

fn git_init(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    git(dir, &["-c", "init.defaultBranch=main", "init", "-q"]);
    git(dir, &["config", "user.email", "t@t"]);
    git(dir, &["config", "user.name", "t"]);
    // Make an initial commit so the repo has a HEAD.
    let readme = dir.join("README.md");
    std::fs::write(&readme, "# personal\n").unwrap();
    git(dir, &["add", "README.md"]);
    git(dir, &["commit", "-qm", "init"]);
}

/// Read the last git commit message in `dir`.
fn last_commit_msg(dir: &Path) -> String {
    let out = Command::new("git")
        .args(["log", "-1", "--pretty=format:%s"])
        .current_dir(dir)
        .output()
        .expect("git log");
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

/// `git status --porcelain` in `dir`.
fn git_status(dir: &Path) -> String {
    let out = Command::new("git")
        .args(["status", "--porcelain"])
        .current_dir(dir)
        .output()
        .expect("git status");
    String::from_utf8(out.stdout).unwrap()
}

/// Check whether `path` is a symlink (managed link).
fn is_symlink(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
}

// ---- ABS-1: resolve + absorb a skill/agent/rule; glob rejected; tool rejected ---

mod collisions;
mod core;
mod destination;
mod lobes;
mod preflight;
mod safety;
mod unmanaged;
