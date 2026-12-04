//! Integration tests for release version pins (spec/versions.md).
//!
//! Each test drives the real `mind` binary against a hermetic fixture: a local
//! git repo whose commits carry semver release tags, melded by filesystem path
//! with `MIND_HOME`/`CLAUDE_HOME` pointed at temp dirs. No network.

use crate::common;

use common::{fixture_dir, git, write};
use std::path::PathBuf;
use std::process::{Command, Stdio};

use serde_json::Value;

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
    /// An empty git repo named `name` on branch `main`.
    fn new(name: &str) -> Sandbox {
        let base = fixture_dir("versions");
        let source = base.join(name);
        std::fs::create_dir_all(&source).unwrap();
        for args in [
            vec!["-c", "init.defaultBranch=main", "init", "-q"],
            vec!["config", "user.email", "t@t"],
            vec!["config", "user.name", "t"],
        ] {
            git(&source, &args);
        }
        Sandbox {
            base: base.clone(),
            source,
            mind_home: base.join("mind"),
            claude_home: base.join("claude"),
        }
    }

    /// Commit an agent whose description is `desc`, plus `mind_toml` as the
    /// root `mind.toml` (removed when empty). Returns the commit sha.
    fn commit(&self, desc: &str, mind_toml: &str) -> String {
        write(
            &self.source.join("agents/dev.md"),
            &format!("---\nname: dev\ndescription: {desc}\n---\n# dev\n"),
        );
        let toml = self.source.join("mind.toml");
        if mind_toml.is_empty() {
            let _ = std::fs::remove_file(&toml);
        } else {
            write(&toml, mind_toml);
        }
        git(&self.source, &["add", "-A"]);
        git(&self.source, &["commit", "-qm", desc]);
        self.head()
    }

    fn head(&self) -> String {
        let out = Command::new("git")
            .args(["rev-parse", "HEAD"])
            .current_dir(&self.source)
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    fn tag(&self, name: &str, sha: &str) {
        git(&self.source, &["tag", "-f", name, sha]);
    }

    fn spec(&self) -> String {
        self.source.to_string_lossy().into_owned()
    }

    fn identity(&self) -> String {
        format!(
            "local/{}/{}",
            self.base.file_name().unwrap().to_string_lossy(),
            self.source.file_name().unwrap().to_string_lossy(),
        )
    }

    /// A remote-looking spec for the same repo. `mind_env` points git's
    /// `url.<base>.insteadOf` at it, so the clone stays on disk.
    fn remote_spec(&self) -> String {
        format!(
            "{REMOTE_PREFIX}{}",
            self.source.file_name().unwrap().to_string_lossy()
        )
    }

    fn remote_identity(&self) -> String {
        format!(
            "git.example.test/acme/{}",
            self.source.file_name().unwrap().to_string_lossy()
        )
    }

    fn mind(&self, args: &[&str]) -> Run {
        self.mind_env(args, &[], None)
    }

    /// `mind` with extra environment (e.g. `MIND_TTY`) and optional stdin. With
    /// `stdin: None` the child gets `/dev/null`.
    fn mind_env(&self, args: &[&str], envs: &[(&str, &str)], stdin: Option<&str>) -> Run {
        use std::io::Write;
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_mind"));
        cmd.args(args)
            .env("MIND_HOME", &self.mind_home)
            .env("CLAUDE_HOME", &self.claude_home)
            .env_remove("MIND_MAX_METADATA_SIZE")
            .env_remove("MIND_TTY")
            .env("GIT_CONFIG_COUNT", "1")
            .env(
                "GIT_CONFIG_KEY_0",
                format!("url.file://{}/.insteadOf", self.base.display()),
            )
            .env("GIT_CONFIG_VALUE_0", REMOTE_PREFIX)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(match stdin {
                Some(_) => Stdio::piped(),
                None => Stdio::null(),
            });
        for (k, v) in envs {
            cmd.env(k, v);
        }
        let mut child = cmd.spawn().expect("run mind");
        if let Some(text) = stdin {
            child
                .stdin
                .as_mut()
                .expect("piped stdin")
                .write_all(text.as_bytes())
                .expect("write stdin");
        }
        let out = child.wait_with_output().expect("wait for mind");
        Run {
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
            success: out.status.success(),
        }
    }

    /// The installed `dev` agent's text in the agent home.
    fn installed_agent(&self) -> String {
        std::fs::read_to_string(self.claude_home.join("agents/dev.md")).unwrap_or_default()
    }

    /// The registry entry of this sandbox's source, or `None` when not melded.
    fn entry(&self) -> Option<Value> {
        self.entry_named(&self.identity())
    }

    fn entry_named(&self, identity: &str) -> Option<Value> {
        let raw = std::fs::read_to_string(self.mind_home.join("sources.json")).ok()?;
        let v: Value = serde_json::from_str(&raw).expect("sources.json is JSON");
        v["sources"]
            .as_array()?
            .iter()
            .find(|s| s["name"].as_str() == Some(identity))
            .cloned()
    }

    /// The recorded pin and commit.
    fn pin(&self) -> (Value, String) {
        pin_of(self.entry().expect("source is melded"))
    }

    /// The recorded pin and commit of the source melded by `remote_spec`.
    fn remote_pin(&self) -> (Value, String) {
        pin_of(
            self.entry_named(&self.remote_identity())
                .expect("remote source is melded"),
        )
    }
}

fn pin_of(e: Value) -> (Value, String) {
    (
        e["pin"].clone(),
        e["commit"].as_str().unwrap_or("").to_string(),
    )
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

const RELEASE_TAGS: &str = "[source]\nrelease-tags = \"v{version}\"\n";

/// The URL prefix `remote_spec` uses; git rewrites it to the sandbox base.
const REMOTE_PREFIX: &str = "https://git.example.test/acme/";

/// Releases v1.0.0, v1.1.0, v2.0.0 plus a prerelease and a non-semver tag,
/// then a default-branch tip past them. Returns the sandbox and the shas of
/// the three releases.
fn released(name: &str, tip_toml: &str) -> (Sandbox, [String; 3]) {
    let sb = Sandbox::new(name);
    let a = sb.commit("one-zero", RELEASE_TAGS);
    sb.tag("v1.0.0", &a);
    let b = sb.commit("one-one", RELEASE_TAGS);
    sb.tag("v1.1.0", &b);
    sb.tag("v1.2", &b);
    let rc = sb.commit("two-rc", RELEASE_TAGS);
    sb.tag("v2.0.0-rc.1", &rc);
    let c = sb.commit("two-zero", RELEASE_TAGS);
    sb.tag("v2.0.0", &c);
    sb.commit("unreleased", tip_toml);
    (sb, [a, b, c])
}

mod breaking;
mod breaking_meld;
mod directive;
mod drops;
mod policy;
mod preview;
mod resolution;
mod review_recall;
mod selection;
mod sync;
mod yanked;

use directive::installed_version;
use drops::{NEEDS_NEWER_MIND, agent, release};
use sync::stripped_line;
