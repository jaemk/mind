//! Integration tests for `mind review --fix` and the `{{ns:}}` context
//! classifier (spec/namespacing.md NS-46 through NS-51).
//!
//! `--fix` is the one path that rewrites a user's files, and it un-wraps a token
//! it believes sits in code. These tests drive the real binary against hermetic
//! fixture sources (local path, no network) with isolated MIND_HOME /
//! CLAUDE_HOME temp dirs, and assert both directions: a prose token survives the
//! rewrite byte for byte, and a token genuinely in code is still un-wrapped.
//!
//! The classifier reads the document as CommonMark (`pulldown-cmark`), so each
//! case below is stated as what a renderer does with the document rather than as
//! what the scan's own rules would make of it.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;

use crate::common;
use common::write;

use crate::COUNTER;

// ---------------------------------------------------------------------------
// Minimal fixture harness (mirrors tests/cli/review_hooks.rs)
// ---------------------------------------------------------------------------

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
    fn new(name: &str) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let base = std::env::temp_dir().join(format!("mind-rfn-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let source = base.join(name);
        Sandbox {
            base: base.clone(),
            source,
            mind_home: base.join("mind"),
            claude_home: base.join("claude"),
        }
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

    fn source_spec(&self) -> String {
        self.source.to_string_lossy().into_owned()
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

/// A prefixed source with the two referenced siblings the fixtures point at.
fn fixture() -> Sandbox {
    let sb = Sandbox::new("cos");
    write(
        &sb.source.join("mind.toml"),
        "[source]\nnamespace = \"cos\"\n",
    );
    write(
        &sb.source.join("skills/cos-spec/SKILL.md"),
        "---\nname: cos-spec\ndescription: EARS patterns\n---\n# spec\n",
    );
    write(
        &sb.source.join("skills/cos-cert-setup/SKILL.md"),
        "---\nname: cos-cert-setup\ndescription: cert setup\n---\n# cert\n",
    );
    sb
}

mod init_template;
mod links;
mod prose;
mod rewrite_pass;
mod sanitize;
mod true_positives;
