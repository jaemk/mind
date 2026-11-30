//! Integration tests for `mind absorb` (spec/absorb.md ABS-1..ABS-10).
//!
//! Each test drives the real `mind` binary against a hermetic fixture:
//! MIND_HOME/CLAUDE_HOME/destination pointed at temp dirs. No network.
//! All test assertions cite spec IDs via `// spec: ABS-N` comments.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

mod common;
use common::git;

static COUNTER: AtomicU32 = AtomicU32::new(0);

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

/// Check whether `path` is a symlink (managed link).
fn is_symlink(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
}

// ---- ABS-1: resolve + absorb a skill/agent/rule; glob rejected; tool rejected ---

/// Absorbing an unmanaged skill moves it to the destination convention path,
/// commits it, melds the destination, and installs a managed symlink.
// spec: ABS-1
#[test]
fn abs1_absorb_skill_installs_managed_symlink() {
    let sb = Sandbox::new();
    let lobe_path = sb.place_unmanaged_skill("review");
    assert!(lobe_path.exists(), "sanity: unmanaged skill must exist");

    let dest = sb.dest_spec();
    let r = sb.mind(&["absorb", "skill:review", "--to", &dest, "--yes"]);
    assert!(
        r.success,
        "absorb skill:review must succeed: stdout={} stderr={}",
        r.stdout, r.stderr
    );

    // The lobe path is now a managed symlink, not the original file.
    assert!(
        is_symlink(&lobe_path),
        "after absorb the lobe path must be a managed symlink, not the original dir"
    );

    // The item must appear in `recall` as a managed item.
    let recall = sb.mind(&["recall"]);
    assert!(
        recall.stdout.contains("review"),
        "absorbed item must appear in recall: {}",
        recall.stdout
    );
}

/// Absorbing an unmanaged agent moves it to agents/<name>.md in the destination.
// spec: ABS-1
#[test]
fn abs1_absorb_agent_installs_managed_symlink() {
    let sb = Sandbox::new();
    let lobe_path = sb.place_unmanaged_agent("dev");

    let dest = sb.dest_spec();
    let r = sb.mind(&["absorb", "agent:dev", "--to", &dest, "--yes"]);
    assert!(
        r.success,
        "absorb agent:dev must succeed: stderr={}",
        r.stderr
    );
    assert!(
        is_symlink(&lobe_path),
        "lobe path must be a managed symlink after absorb"
    );
    let recall = sb.mind(&["recall"]);
    assert!(
        recall.stdout.contains("dev"),
        "dev must appear in recall after absorb"
    );
}

/// Absorbing an unmanaged command moves it to commands/<name>.md in the
/// destination and leaves a managed symlink in the lobe.
// spec: ABS-1 CMD-8
#[test]
fn abs1_absorb_command_installs_managed_symlink() {
    let sb = Sandbox::new();
    let lobe_path = sb.place_unmanaged_command("ship");

    let dest = sb.dest_spec();
    let r = sb.mind(&["absorb", "command:ship", "--to", &dest, "--yes"]);
    assert!(
        r.success,
        "absorb command:ship must succeed: stdout={} stderr={}",
        r.stdout, r.stderr
    );
    assert!(
        is_symlink(&lobe_path),
        "lobe path must be a managed symlink after absorb"
    );
    assert!(
        sb.dest.join("commands/ship.md").is_file(),
        "the command must land at commands/<name>.md in the destination source"
    );
    let recall = sb.mind(&["recall"]);
    assert!(
        recall.stdout.contains("command:ship"),
        "the absorbed command must be managed: {}",
        recall.stdout
    );
}

/// Absorbing an unmanaged workflow moves it to workflows/<name>.js in the
/// destination, commits it there, and leaves a managed symlink in the lobe.
/// A workflow is a one-file kind like a command, but with the `.js` extension
/// the harness loads (WF-50), so it is the one absorb path where the
/// convention name is not `<name>.md`.
// spec: ABS-1 ABS-5 WF-50
#[test]
fn abs1_absorb_workflow_installs_managed_symlink() {
    let sb = Sandbox::new();
    let lobe_path = sb.place_unmanaged_workflow("deploy");

    let dest = sb.dest_spec();
    let r = sb.mind(&["absorb", "workflow:deploy", "--to", &dest, "--yes"]);
    assert!(
        r.success,
        "absorb workflow:deploy must succeed: stdout={} stderr={}",
        r.stdout, r.stderr
    );
    // spec: WF-50 -- the convention path is workflows/<name>.js, not .md.
    assert!(
        sb.dest.join("workflows/deploy.js").is_file(),
        "the workflow must land at workflows/<name>.js in the destination source"
    );
    assert!(
        !sb.dest.join("workflows/deploy.md").exists(),
        "the workflow must not be written under a markdown extension"
    );
    // spec: ABS-5 -- absorb commits the moved item in the destination repo.
    assert_eq!(
        last_commit_msg(&sb.dest),
        "absorb workflow:deploy",
        "absorb must commit the workflow in the destination repo"
    );
    // spec: ABS-1 -- and the lobe entry is replaced by a managed symlink.
    assert!(
        is_symlink(&lobe_path),
        "lobe path must be a managed symlink after absorb"
    );
    let recall = sb.mind(&["recall"]);
    assert!(
        recall.stdout.contains("workflow:deploy"),
        "the absorbed workflow must be managed: {}",
        recall.stdout
    );
}

/// Absorbing an unmanaged rule moves it to rules/<name>.md in the destination.
// spec: ABS-1
#[test]
fn abs1_absorb_rule_installs_managed_symlink() {
    let sb = Sandbox::new();
    let lobe_path = sb.place_unmanaged_rule("style");

    let dest = sb.dest_spec();
    let r = sb.mind(&["absorb", "rule:style", "--to", &dest, "--yes"]);
    assert!(
        r.success,
        "absorb rule:style must succeed: stderr={}",
        r.stderr
    );
    assert!(
        is_symlink(&lobe_path),
        "lobe path must be a managed symlink after absorb"
    );
}

/// A glob ref is rejected with InvalidItemRef before resolve is called.
// spec: ABS-1
#[test]
fn abs1_glob_ref_is_invalid_item_ref() {
    let sb = Sandbox::new();
    sb.place_unmanaged_skill("review");
    let dest = sb.dest_spec();

    let r = sb.mind(&["absorb", "skill:*", "--to", &dest]);
    assert!(
        !r.success,
        "a glob ref must fail: stdout={} stderr={}",
        r.stdout, r.stderr
    );
    assert!(
        r.stderr.contains("not a valid item ref"),
        "error must mention invalid item ref: {}",
        r.stderr
    );
}

/// A source-qualified ref (`owner/repo#name`) never matches an unmanaged item
/// (unmanaged items have no source), so absorb fails with NotInstalled and the
/// lobe entry is untouched.
// spec: ABS-1
#[test]
fn abs1_source_qualified_ref_never_matches() {
    let sb = Sandbox::new();
    let lobe = sb.place_unmanaged_skill("review");
    let dest = sb.dest_spec();

    // The ref names a source; unmanaged items are sourceless, so this never matches.
    let r = sb.mind(&["absorb", "owner/repo#skill:review", "--to", &dest, "--yes"]);
    assert!(
        !r.success,
        "a source-qualified ref must not match an unmanaged item: stdout={} stderr={}",
        r.stdout, r.stderr
    );
    assert!(
        r.stderr.contains("is not installed"),
        "error must be NotInstalled: {}",
        r.stderr
    );
    // The lobe entry must be untouched (ABS-10): still the original dir.
    assert!(
        lobe.exists() && !is_symlink(&lobe),
        "lobe must be unchanged after a sourceless ref miss"
    );
}

/// A bare name shared across two kinds is ambiguous; absorb refuses and changes
/// nothing. A kind prefix disambiguates and absorbs exactly the named kind,
/// leaving the same-named item of the other kind unmanaged.
// spec: ABS-1
#[test]
fn abs1_kind_prefix_disambiguates_same_name() {
    let sb = Sandbox::new();
    // Two unmanaged items share the name "shared": one skill, one agent.
    let skill_lobe = sb.place_unmanaged_skill("shared");
    let agent_lobe = sb.place_unmanaged_agent("shared");
    let dest = sb.dest_spec();

    // A bare ref is ambiguous: must fail, nothing moved.
    let ambiguous = sb.mind(&["absorb", "shared", "--to", &dest, "--yes"]);
    assert!(
        !ambiguous.success,
        "a bare name shared across kinds must be ambiguous: stdout={} stderr={}",
        ambiguous.stdout, ambiguous.stderr
    );
    assert!(
        ambiguous
            .stderr
            .contains("'shared' is ambiguous; matches: ")
            && ambiguous.stderr.contains("skill:shared")
            && ambiguous.stderr.contains("agent:shared"),
        "error must name both candidates: {}",
        ambiguous.stderr
    );
    assert!(
        skill_lobe.exists() && !is_symlink(&skill_lobe),
        "skill lobe must be unchanged after an ambiguous ref"
    );
    assert!(
        agent_lobe.exists() && !is_symlink(&agent_lobe),
        "agent lobe must be unchanged after an ambiguous ref"
    );

    // The kind prefix disambiguates: absorb only the agent.
    let r = sb.mind(&["absorb", "agent:shared", "--to", &dest, "--yes"]);
    assert!(
        r.success,
        "agent:shared must resolve and absorb: stderr={}",
        r.stderr
    );
    assert!(
        is_symlink(&agent_lobe),
        "the agent lobe must become a managed symlink"
    );
    // The agent landed at the agent convention path, not the skill path.
    assert!(
        sb.dest.join("agents").join("shared.md").exists(),
        "the agent must be at agents/shared.md in the destination"
    );
    assert!(
        !sb.dest.join("skills").join("shared").exists(),
        "the skill must NOT have been absorbed by an agent: ref"
    );
    // The same-named skill remains unmanaged.
    assert!(
        skill_lobe.exists() && !is_symlink(&skill_lobe),
        "the same-named skill must remain unmanaged after absorbing only the agent"
    );
}

/// A ref that names no unmanaged item is NotInstalled.
// spec: ABS-1
#[test]
fn abs1_unresolved_ref_is_not_installed() {
    let sb = Sandbox::new();
    let dest = sb.dest_spec();

    let r = sb.mind(&["absorb", "skill:nonexistent", "--to", &dest]);
    assert!(
        !r.success,
        "ref with no match must fail: stderr={}",
        r.stderr
    );
    assert!(
        r.stderr.contains("is not installed"),
        "error must indicate not installed: {}",
        r.stderr
    );
}

// ---- UNM-9: an unsafe derived item name is skipped, not surfaced ----------

/// A lobe file literally named `...js` (three dots) naively strips its `.js`
/// suffix down to `..` -- a valid path component meaning "parent directory".
/// Were that name ever surfaced as a resolvable item, `mind absorb
/// workflow:..` would let `--force` reach the removal codepath with a
/// destination path built from that name. `unmanaged::scan` must instead skip
/// the entry (warning, not erroring) so it never enters the resolvable set:
/// `absorb` then sees no such item at all, the same as any other unmatched
/// ref, before it ever copies a file, commits, or deletes anything.
// spec: UNM-9
#[test]
fn unm9_absorb_refuses_unsafe_derived_workflow_name() {
    let sb = Sandbox::new();
    let evil = sb.claude_home.join("workflows").join("...js");
    write_file(
        &evil,
        "export const meta = { name: 'x', phases: [{ title: 'Go' }] }\n",
    );
    let commit_before = last_commit_msg(&sb.dest);

    let dest = sb.dest_spec();
    let r = sb.mind(&["absorb", "workflow:..", "--to", &dest, "--yes", "--force"]);

    assert!(
        !r.success,
        "absorb must not resolve an unsafe derived item name: stdout={} stderr={}",
        r.stdout, r.stderr
    );
    assert!(
        r.stderr.contains("error: '..' is not installed"),
        "the ref must fail to resolve at all, the entry having been skipped \
         out of the scan (UNM-9), not surfaced and then refused downstream: {}",
        r.stderr
    );
    // Nothing must have been written or committed in the destination repo: a
    // vulnerable build would have joined `..` onto the workflows/ kind
    // directory and landed (or removed) content one level above it.
    assert_eq!(
        last_commit_msg(&sb.dest),
        commit_before,
        "absorb must not commit anything in the destination when the ref does not resolve"
    );
    assert!(
        sb.dest.join("README.md").is_file(),
        "the destination repo's own content must be untouched"
    );
    // The original lobe file must survive completely untouched.
    assert!(
        evil.is_file(),
        "the original lobe file must be untouched after a refused absorb"
    );
}

/// The same shape exists for every suffix-stripped kind, not just workflow
/// (WF-50's `.js` mirrors the `.md` stripping done for agent/rule/command): a
/// command file named `...md` strips to the same unsafe `..`.
// spec: UNM-9
#[test]
fn unm9_absorb_refuses_unsafe_derived_command_name() {
    let sb = Sandbox::new();
    let evil = sb.claude_home.join("commands").join("...md");
    write_file(&evil, "# not a real command\n");
    let commit_before = last_commit_msg(&sb.dest);

    let dest = sb.dest_spec();
    let r = sb.mind(&["absorb", "command:..", "--to", &dest, "--yes", "--force"]);

    assert!(
        !r.success,
        "absorb must not resolve an unsafe derived item name: stdout={} stderr={}",
        r.stdout, r.stderr
    );
    assert!(
        r.stderr.contains("error: '..' is not installed"),
        "the ref must fail to resolve at all: {}",
        r.stderr
    );
    assert_eq!(
        last_commit_msg(&sb.dest),
        commit_before,
        "absorb must not commit anything in the destination when the ref does not resolve"
    );
    assert!(
        evil.is_file(),
        "the original lobe file must be untouched after a refused absorb"
    );
}

/// `recall` still succeeds with an unsafe-named lobe entry present (UNM-9 is a
/// per-entry skip, not a whole-scan failure): the entry is simply absent from
/// the listing, with a warning on stderr naming it, while a well-formed
/// sibling is still listed.
// spec: UNM-9
#[test]
fn unm9_recall_skips_unsafe_derived_name_and_warns() {
    let sb = Sandbox::new();
    sb.place_unmanaged_command("deploy");
    let evil = sb.claude_home.join("workflows").join("...js");
    write_file(&evil, "export const meta = { name: 'x', phases: [] }\n");

    let r = sb.mind(&["recall"]);
    assert!(
        r.success,
        "recall must succeed despite the one unsafe-named entry: \
         stdout={} stderr={}",
        r.stdout, r.stderr
    );
    assert!(
        r.stderr.to_lowercase().contains("unsafe"),
        "recall must still warn about the skipped entry: {}",
        r.stderr
    );
    assert!(
        !r.stdout.contains(".."),
        "the unsafe-named entry must not be listed: {}",
        r.stdout
    );
    assert!(
        r.stdout.contains("deploy"),
        "the well-formed sibling must still be listed: {}",
        r.stdout
    );
}

/// UNM-9 asserted against real installed state, which is where the traversal
/// would do its damage. Every install path is built by joining the item name
/// onto a directory -- `Paths::store_rel` is `store/<kind>/<name>`,
/// `staging_path`/`backup_path` likewise -- so a derived name of `..` aims all
/// three at the PARENT directory that holds every other item: `store/workflow/..`
/// is `store/` itself, and an install swaps its staged copy into that path after
/// moving aside whatever is already there. A pre-UNM-9 build resolves the ref and
/// reaches that arithmetic (it moves the lobe file into the destination repo and
/// commits `absorb workflow:..` before install even starts).
///
/// So: install a legitimate item first, then attempt the traversal with every
/// consent flag handed over, and require that the ref simply fails to
/// resolve -- with the real item's store copy, its lobe symlink and its
/// manifest entry all exactly as they were, and nothing staged.
// spec: UNM-9
#[test]
fn unm9_refusal_protects_an_existing_store_from_the_traversal() {
    let sb = Sandbox::new();
    sb.place_unmanaged_skill("review");
    let dest = sb.dest_spec();
    let r = sb.mind(&["absorb", "skill:review", "--to", &dest, "--yes"]);
    assert!(r.success, "setup absorb must succeed: stderr={}", r.stderr);

    let store_item = sb.mind_home.join("store").join("skill").join("review");
    let lobe_link = sb.claude_home.join("skills").join("review");
    let manifest = sb.mind_home.join("manifest.json");
    assert!(
        store_item.join("SKILL.md").is_file(),
        "setup: the legit item must have a store copy at {store_item:?}"
    );
    let manifest_before = std::fs::read_to_string(&manifest).expect("manifest after setup");

    // Now the traversal attempt, with every consent flag handed over.
    write_file(
        &sb.claude_home.join("workflows").join("...js"),
        "export const meta = { name: 'x', phases: [{ title: 'Go' }] }\n",
    );
    let evil = sb.mind(&["absorb", "workflow:..", "--to", &dest, "--yes", "--force"]);
    assert!(
        !evil.success,
        "the traversal absorb must fail: stdout={} stderr={}",
        evil.stdout, evil.stderr
    );
    // It must fail because the ref never resolves (the entry was skipped at
    // the scan, UNM-9), not because some downstream step happened to reject
    // it: a failure from some later step would mean the unsafe name was still
    // resolved and acted on, and the next refactor could make it succeed.
    assert!(
        evil.stderr.contains("error: '..' is not installed"),
        "the traversal ref must simply not resolve: stdout={} stderr={}",
        evil.stdout,
        evil.stderr
    );

    assert!(
        store_item.join("SKILL.md").is_file(),
        "the existing store copy must survive a refused traversal absorb"
    );
    assert!(
        is_symlink(&lobe_link),
        "the existing managed lobe link must survive a refused traversal absorb"
    );
    let manifest_after = std::fs::read_to_string(&manifest).expect("manifest after refusal");
    assert_eq!(
        manifest_after, manifest_before,
        "a refused absorb must not touch the manifest at all"
    );
    assert!(
        !manifest_after.contains("workflow:.."),
        "no manifest entry may be keyed on the unsafe name: {manifest_after}"
    );
    // The staging/backup scratch must not be left holding the store either.
    assert!(
        !sb.mind_home
            .join(".tmp")
            .join("staging")
            .join("workflow")
            .exists(),
        "a refused absorb must not have staged anything"
    );
}

/// The third unsafe derivation, and the most innocuous-looking file on disk: a
/// lobe entry named exactly `.md` (or `.js`) strips to the EMPTY name, whose
/// store path `store/command/` is again a directory holding other items. It is
/// skipped like the `..` case, and the warning names the entry's own kind
/// rather than an empty string with no context; the sibling scan still
/// succeeds and still lists the well-formed neighbor.
// spec: UNM-9
#[test]
fn unm9_empty_derived_name_is_refused() {
    let sb = Sandbox::new();
    // A well-formed sibling, to prove the skip is not merely "the directory
    // could not be read".
    sb.place_unmanaged_command("deploy");
    let evil = sb.claude_home.join("commands").join(".md");
    write_file(&evil, "# nothing\n");

    let r = sb.mind(&["recall"]);
    assert!(
        r.success,
        "recall must still succeed with one empty-derived-name entry present: \
         stdout={} stderr={}",
        r.stdout, r.stderr
    );
    assert!(
        r.stderr.to_lowercase().contains("unsafe"),
        "recall must still warn about the skipped entry: {}",
        r.stderr
    );
    assert!(
        r.stdout.contains("deploy"),
        "the well-formed sibling must still be listed: {}",
        r.stdout
    );
    assert!(
        evil.is_file(),
        "the skipped entry must be left on disk untouched"
    );
}

/// `forget --unmanaged` with no ref is the one bulk-DESTRUCTIVE consumer of the
/// scan: it deletes every unmanaged lobe entry it resolves. With an unsafe
/// entry present the scan skips just that one entry (UNM-9's per-entry
/// severity), so the bulk removal proceeds and removes every well-formed
/// entry it found -- the unsafe entry was never among them, so it is left
/// alone, not because the removal aborted but because it was never a
/// candidate.
// spec: UNM-9
#[test]
fn unm9_forget_unmanaged_bulk_skips_unsafe_entry_and_removes_the_rest() {
    let sb = Sandbox::new();
    let safe_cmd = sb.place_unmanaged_command("deploy");
    let safe_skill = sb.place_unmanaged_skill("review");
    let evil = sb.claude_home.join("workflows").join("...js");
    write_file(&evil, "export const meta = { name: 'x', phases: [] }\n");

    let r = sb.mind(&["forget", "--unmanaged", "--yes"]);
    assert!(
        r.success,
        "bulk forget --unmanaged must succeed despite the one unsafe entry: \
         stdout={} stderr={}",
        r.stdout, r.stderr
    );
    assert!(
        r.stderr.to_lowercase().contains("unsafe"),
        "it must still warn about the skipped entry: {}",
        r.stderr
    );
    assert!(
        !safe_cmd.is_file(),
        "a well-formed unmanaged entry must still be removed"
    );
    assert!(
        !safe_skill.join("SKILL.md").is_file(),
        "a well-formed unmanaged entry must still be removed"
    );
    assert!(
        evil.is_file(),
        "the unsafe entry itself must not be touched, having never been a candidate"
    );
}

/// `probe` is the third surface UNM-9 names. Its plain listing goes through the
/// same scan, so an unsafe-named entry is skipped (warned about, not listed)
/// there too: with an explicit `--no-tui`, with a query, in `--json`, and as
/// the bare `probe` that falls back to the plain listing whenever stdout is
/// not a terminal. All of them still succeed; only the warning's channel
/// differs by surface.
// spec: UNM-9
#[test]
fn unm9_probe_skips_unsafe_entry_on_every_non_tui_surface() {
    let sb = Sandbox::new();
    sb.place_unmanaged_command("deploy");
    write_file(
        &sb.claude_home.join("workflows").join("...js"),
        "export const meta = { name: 'x', phases: [] }\n",
    );

    for args in [
        vec!["probe", "--no-tui"],
        vec!["probe", "--no-tui", "deploy"],
        vec!["probe", "--json"],
        vec!["probe"],
    ] {
        let r = sb.mind(&args);
        assert!(
            r.success,
            "{args:?} must succeed despite the one unsafe-named entry: \
             stdout={} stderr={}",
            r.stdout, r.stderr
        );
        // The warning always lands on stderr (DSC-102's channel), independent
        // of whether stdout is prose or a `--json` document, so a `--json`
        // caller's stdout stays exactly one parseable document.
        assert!(
            r.stderr.to_lowercase().contains("unsafe"),
            "{args:?} must still warn about the skipped entry: stdout={} stderr={}",
            r.stdout,
            r.stderr
        );
    }
}

/// The exact verb surface of the skip, pinned. UNM-9's severity is a
/// per-entry skip (with a warning), so no verb that scans unmanaged items
/// actually fails on an unsafe entry -- but the ones that never scan them stay
/// completely unaffected either way, and that asymmetry is still load-bearing
/// for `recall --json`/`introspect` staying stable schemas:
///
/// | verb | scans unmanaged? | with an unsafe entry |
/// |------|------------------|----------------------|
/// | `recall` (human, no `--source`) | yes (UNM-2) | succeeds, warns, skips it |
/// | `probe --no-tui` | yes (UNM-3) | succeeds, warns, skips it |
/// | `forget <ref>` / `forget --unmanaged` | yes (UNM-4/7) | succeeds, warns, skips it |
/// | `absorb <ref>` | yes (ABS-1) | the unsafe ref itself is `NotInstalled` |
/// | `recall --json` | no: sources-only schema (CLI-73) | succeeds, no warning |
/// | `recall --source <name>` | no: unmanaged have no source | succeeds, no warning |
/// | `introspect` | no: manifest/link drift only | succeeds, no warning |
///
/// The last three are the regression risk in both directions: a future change
/// that routes them through `unmanaged::scan` would start warning on their
/// stable output, and one that stops the first three from scanning would
/// silently start surfacing an unsafe name as a resolvable item again.
// spec: UNM-9
#[test]
fn unm9_verb_surface_of_the_skip_is_exactly_the_scanning_verbs() {
    let sb = Sandbox::new();
    sb.place_unmanaged_command("deploy");
    write_file(
        &sb.claude_home.join("workflows").join("...js"),
        "export const meta = { name: 'x', phases: [] }\n",
    );

    for args in [vec!["recall"], vec!["probe", "--no-tui"]] {
        let r = sb.mind(&args);
        assert!(
            r.success,
            "{args:?} scans unmanaged items but must still succeed: \
             stdout={} stderr={}",
            r.stdout, r.stderr
        );
        assert!(
            r.stderr.to_lowercase().contains("unsafe"),
            "{args:?} must say the entry it skipped was unsafe: {}",
            r.stderr
        );
    }

    // `forget --unmanaged` last: it is destructive (removes `deploy`, the one
    // well-formed entry the scan found), so it runs after the read-only checks
    // above.
    let forget = sb.mind(&["forget", "--unmanaged", "--yes"]);
    assert!(
        forget.success,
        "forget --unmanaged must succeed despite the one unsafe entry: \
         stdout={} stderr={}",
        forget.stdout, forget.stderr
    );
    assert!(
        forget.stderr.to_lowercase().contains("unsafe"),
        "forget --unmanaged must say the entry it skipped was unsafe: {}",
        forget.stderr
    );

    // And the verbs that do not scan keep working with no warning at all, so
    // the user retains a way to inspect the lobe with a stable, unaffected
    // schema (and, crucially, a way to be told to `rm` the entry).
    for args in [
        vec!["recall", "--json"],
        vec!["recall", "--source", "agents"],
        vec!["introspect"],
    ] {
        let r = sb.mind(&args);
        assert!(
            r.success,
            "{args:?} does not scan unmanaged items, so an unsafe entry must not \
             break it: stdout={} stderr={}",
            r.stdout, r.stderr
        );
        assert!(
            !r.stderr.to_lowercase().contains("unsafe"),
            "{args:?} does not scan unmanaged items, so it must not warn about one: {}",
            r.stderr
        );
    }
}

/// The refusal must not over-reach. Only the IMMEDIATE children of a kind dir
/// are scanned (CMD-8), so a nested `commands/<group>/...md` never has a name
/// derived from it at all and therefore cannot trip UNM-9: the scan still
/// succeeds and still lists the well-formed sibling. Without this, one stray
/// file anywhere under a grouped command tree would disable `recall` wholesale.
// spec: UNM-9 CMD-8
#[test]
fn unm9_nested_unsafe_filename_does_not_trip_the_refusal() {
    let sb = Sandbox::new();
    sb.place_unmanaged_command("deploy");
    write_file(
        &sb.claude_home.join("commands").join("group").join("...md"),
        "# nested, never derived\n",
    );
    // The same shape one level down in a skill's own directory.
    write_file(
        &sb.claude_home.join("skills").join("review").join("...md"),
        "# inside a skill dir\n",
    );

    let r = sb.mind(&["recall"]);
    assert!(
        r.success,
        "a nested unsafe filename is not an item name and must not refuse: \
         stdout={} stderr={}",
        r.stdout, r.stderr
    );
    assert!(
        r.stdout.contains("deploy"),
        "the well-formed unmanaged sibling must still be listed: {}",
        r.stdout
    );
}

/// UNM-9 is per-LOBE-set, not per-primary-lobe: the scan walks every configured
/// agent home (STO-14), so an unsafe entry in a secondary lobe is skipped just
/// the same. A vulnerable build that only guarded the primary home would pass
/// the tests above and still resolve `workflow:..` out of lobe2.
// spec: UNM-9
#[test]
fn unm9_unsafe_entry_in_a_secondary_lobe_is_also_skipped() {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let base = std::env::temp_dir().join(format!("mind-abs-unm9ml-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let dest = base.join("personal");
    let mind_home = base.join("mind");
    let lobe1 = base.join("lobe1");
    let lobe2 = base.join("lobe2");
    git_init(&dest);

    // lobe1 is clean; only the SECONDARY lobe holds the unsafe entry.
    write_file(&lobe1.join("commands").join("deploy.md"), "# deploy\n");
    let evil = lobe2.join("workflows").join("...js");
    write_file(&evil, "export const meta = { name: 'x', phases: [] }\n");

    std::fs::create_dir_all(&mind_home).unwrap();
    let lobe1_str = lobe1.to_string_lossy();
    let lobe2_str = lobe2.to_string_lossy();
    std::fs::write(
        mind_home.join("config.toml"),
        format!("lobes = [\"{lobe1_str}\", \"{lobe2_str}\"]\n"),
    )
    .unwrap();

    let dest_str = dest.to_string_lossy().into_owned();
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_mind"))
            .args(args)
            .env("MIND_HOME", &mind_home)
            .env("CLAUDE_HOME", &lobe1)
            .env_remove("MIND_ABSORB_TO")
            .env_remove("MIND_AGENT_HOMES")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(Stdio::piped())
            .output()
            .expect("run mind");
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };

    let (ok, stdout, stderr) = run(&["recall"]);
    assert!(
        ok,
        "an unsafe entry in a secondary lobe must not break the scan: \
         stdout={stdout} stderr={stderr}"
    );
    assert!(
        stderr.to_lowercase().contains("unsafe"),
        "it must still warn about the skipped entry: {stderr}"
    );
    assert!(
        stdout.contains("deploy"),
        "the well-formed entry in the primary lobe must still be listed: {stdout}"
    );

    let (ok, stdout, stderr) = run(&[
        "absorb",
        "workflow:..",
        "--to",
        &dest_str,
        "--yes",
        "--force",
    ]);
    assert!(
        !ok,
        "absorb must not resolve an unsafe-named entry in a secondary lobe: \
         stdout={stdout} stderr={stderr}"
    );
    assert!(
        stderr.contains("error: '..' is not installed"),
        "the ref must simply fail to resolve: stdout={stdout} stderr={stderr}"
    );
    assert_eq!(
        last_commit_msg(&dest),
        "init",
        "nothing may be committed for a secondary-lobe traversal attempt"
    );
    assert!(evil.is_file(), "the secondary-lobe entry must be untouched");

    let _ = std::fs::remove_dir_all(&base);
}

// ---- ABS-2: destination precedence --to > MIND_ABSORB_TO > absorb_to -------

/// `--to <path>` takes precedence over MIND_ABSORB_TO.
// spec: ABS-2
#[test]
fn abs2_to_flag_beats_env() {
    let sb = Sandbox::new();
    sb.place_unmanaged_skill("review");

    // Create a second dest to use as MIND_ABSORB_TO (it should not be used).
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let other_dest = sb.base.join(format!("other-dest-{n}"));
    git_init(&other_dest);

    let dest = sb.dest_spec();
    let other_dest_str = other_dest.to_string_lossy().into_owned();
    let r = sb.mind_env(
        &["absorb", "skill:review", "--to", &dest, "--yes"],
        &[("MIND_ABSORB_TO", &other_dest_str)],
    );
    assert!(
        r.success,
        "--to flag must take precedence over MIND_ABSORB_TO: stderr={}",
        r.stderr
    );
    // Item moved to --to destination, not MIND_ABSORB_TO.
    let skill_in_dest = sb.dest.join("skills").join("review");
    assert!(
        skill_in_dest.exists(),
        "skill must be in --to destination, not the env destination: {skill_in_dest:?}"
    );
    let skill_in_other = other_dest.join("skills").join("review");
    assert!(
        !skill_in_other.exists(),
        "skill must NOT be in MIND_ABSORB_TO destination"
    );
}

/// MIND_ABSORB_TO is used when --to is absent and no config.absorb_to set.
// spec: ABS-2
#[test]
fn abs2_env_beats_config_absorb_to() {
    let sb = Sandbox::new();
    sb.place_unmanaged_skill("review");

    // A second dest for config.absorb_to — should not be used.
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let config_dest = sb.base.join(format!("config-dest-{n}"));
    git_init(&config_dest);

    // Write a config.toml with absorb_to pointing at config_dest.
    let config_path = sb.mind_home.join("config.toml");
    std::fs::create_dir_all(&sb.mind_home).unwrap();
    std::fs::write(
        &config_path,
        format!("absorb_to = \"{}\"\n", config_dest.to_string_lossy()),
    )
    .unwrap();

    // MIND_ABSORB_TO points at the real dest — should win.
    let dest = sb.dest_spec();
    let r = sb.mind_env(
        &["absorb", "skill:review", "--yes"],
        &[("MIND_ABSORB_TO", &dest)],
    );
    assert!(
        r.success,
        "MIND_ABSORB_TO must beat config.absorb_to: stderr={}",
        r.stderr
    );
    let skill_in_dest = sb.dest.join("skills").join("review");
    assert!(
        skill_in_dest.exists(),
        "skill must be in MIND_ABSORB_TO destination"
    );
    let skill_in_config = config_dest.join("skills").join("review");
    assert!(
        !skill_in_config.exists(),
        "skill must NOT be in config.absorb_to destination"
    );
}

/// config.absorb_to is used when neither --to nor MIND_ABSORB_TO is set.
// spec: ABS-2
#[test]
fn abs2_config_absorb_to_is_used_as_fallback() {
    let sb = Sandbox::new();
    sb.place_unmanaged_rule("style");

    let dest = sb.dest_spec();
    // Write config.toml with absorb_to.
    std::fs::create_dir_all(&sb.mind_home).unwrap();
    std::fs::write(
        sb.mind_home.join("config.toml"),
        format!("absorb_to = \"{dest}\"\n"),
    )
    .unwrap();

    let r = sb.mind(&["absorb", "rule:style", "--yes"]);
    assert!(
        r.success,
        "config.absorb_to must be used as fallback: stderr={}",
        r.stderr
    );
    let rule_in_dest = sb.dest.join("rules").join("style.md");
    assert!(
        rule_in_dest.exists(),
        "rule must land in config.absorb_to destination"
    );
}

// ---- ABS-3: non-TTY, none set => ConfirmationRequired ----------------------

/// A non-TTY run with no destination configured fails with ConfirmationRequired.
// spec: ABS-3
#[test]
fn abs3_non_tty_no_dest_is_confirmation_required() {
    let sb = Sandbox::new();
    sb.place_unmanaged_skill("review");
    // No --to, no MIND_ABSORB_TO, no config.absorb_to.
    // The test harness drives stdin as piped (non-TTY).
    let r = sb.mind(&["absorb", "skill:review"]);
    assert!(
        !r.success,
        "non-TTY with no dest must fail: stderr={}",
        r.stderr
    );
    assert!(
        r.stderr.contains("needs confirmation"),
        "error must indicate ConfirmationRequired: {}",
        r.stderr
    );
    // Lobe entry must still exist (nothing changed).
    let lobe = sb.claude_home.join("skills").join("review");
    assert!(
        lobe.exists() && !is_symlink(&lobe),
        "lobe entry must be unchanged after a refused absorb"
    );
}

// ---- ABS-4: only interactive destination triggers the save prompt ----------

/// When --to supplies the destination, no save-to-config prompt is given.
/// We verify by checking config.toml is NOT created/modified after --to absorb.
// spec: ABS-4
#[test]
fn abs4_to_flag_dest_does_not_save_absorb_to() {
    let sb = Sandbox::new();
    sb.place_unmanaged_skill("review");
    let dest = sb.dest_spec();

    // No config.toml exists before absorb.
    let config_path = sb.mind_home.join("config.toml");
    assert!(
        !config_path.exists(),
        "sanity: config.toml must not exist before absorb"
    );

    let r = sb.mind(&["absorb", "skill:review", "--to", &dest, "--yes"]);
    assert!(r.success, "absorb must succeed: stderr={}", r.stderr);

    // config.toml may have been created by the layout setup, but if it was it
    // must NOT contain absorb_to.
    if config_path.exists() {
        let contents = std::fs::read_to_string(&config_path).unwrap();
        assert!(
            !contents.contains("absorb_to"),
            "--to destination must not save absorb_to in config: {contents}"
        );
    }
}

// ---- ABS-5: destination must be a git repo; commit message ----------------

/// The built-in ~/.mind/personal is created and git-init'd on demand when
/// selected interactively. Here we test that when the dest already exists as a
/// git repo, absorb commits with the expected message `absorb <kind>:<name>`.
// spec: ABS-5
#[test]
fn abs5_commit_message_is_absorb_kind_name() {
    let sb = Sandbox::new();
    sb.place_unmanaged_skill("review");
    let dest = sb.dest_spec();

    let r = sb.mind(&["absorb", "skill:review", "--to", &dest, "--yes"]);
    assert!(r.success, "absorb must succeed: stderr={}", r.stderr);

    let msg = last_commit_msg(&sb.dest);
    assert_eq!(
        msg, "absorb skill:review",
        "commit message must be 'absorb skill:review', got: {msg}"
    );
}

/// A --to path that is not a git repository is an error (DestinationNotRepo).
// spec: ABS-5
#[test]
fn abs5_non_repo_dest_is_error() {
    let sb = Sandbox::new();
    sb.place_unmanaged_skill("review");

    // A plain directory (not a git repo).
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let plain_dir = sb.base.join(format!("notarepo-{n}"));
    std::fs::create_dir_all(&plain_dir).unwrap();
    let plain_str = plain_dir.to_string_lossy().into_owned();

    let r = sb.mind(&["absorb", "skill:review", "--to", &plain_str, "--yes"]);
    assert!(
        !r.success,
        "a non-repo destination must fail: stdout={} stderr={}",
        r.stdout, r.stderr
    );
    assert!(
        r.stderr.contains("not a git repository"),
        "error must mention not a git repository: {}",
        r.stderr
    );
    // Lobe must be unchanged.
    let lobe = sb.claude_home.join("skills").join("review");
    assert!(
        lobe.exists() && !is_symlink(&lobe),
        "lobe must be unchanged after failed absorb"
    );
}

// ---- ABS-6: collision errors; --force overwrites --------------------------

/// A kind:name collision at the destination errors without --force.
// spec: ABS-6
#[test]
fn abs6_collision_without_force_is_error() {
    let sb = Sandbox::new();
    sb.place_unmanaged_skill("review");
    let dest = sb.dest_spec();

    // Create a collision at the destination convention path.
    let collision = sb.dest.join("skills").join("review");
    write_file(&collision.join("SKILL.md"), "# existing skill\n");
    git(&sb.dest, &["add", "-A"]);
    git(&sb.dest, &["commit", "-qm", "add existing skill"]);

    let r = sb.mind(&["absorb", "skill:review", "--to", &dest, "--yes"]);
    assert!(
        !r.success,
        "collision without --force must fail: stdout={} stderr={}",
        r.stdout, r.stderr
    );
    assert!(
        r.stderr.contains("already has"),
        "error must mention collision: {}",
        r.stderr
    );
    // The original lobe entry must be untouched (ABS-10).
    let lobe = sb.claude_home.join("skills").join("review");
    assert!(
        lobe.exists() && !is_symlink(&lobe),
        "lobe must be unchanged after a collision error"
    );
    // The destination must not have been clobbered.
    let dest_content = std::fs::read_to_string(collision.join("SKILL.md")).unwrap();
    assert!(
        dest_content.contains("existing skill"),
        "destination must not be clobbered: {dest_content}"
    );
}

/// With --force, a collision is overwritten: the destination content is REPLACED
/// (not merged), so a file present only in the old destination copy is gone.
// spec: ABS-6
#[test]
fn abs6_collision_with_force_overwrites() {
    let sb = Sandbox::new();
    // The lobe skill carries a distinctive marker so we can confirm it replaced
    // the destination content.
    let lobe_skill = sb.claude_home.join("skills").join("review");
    write_file(&lobe_skill.join("SKILL.md"), "# LOBE VERSION\n");

    let dest = sb.dest_spec();

    // Create a collision whose dir has BOTH a different SKILL.md and an extra
    // file that exists only in the old destination copy.
    let collision = sb.dest.join("skills").join("review");
    write_file(&collision.join("SKILL.md"), "# DEST VERSION\n");
    write_file(&collision.join("stale.txt"), "only in old dest\n");
    git(&sb.dest, &["add", "-A"]);
    git(&sb.dest, &["commit", "-qm", "add existing"]);

    let r = sb.mind(&["absorb", "skill:review", "--to", &dest, "--force", "--yes"]);
    assert!(
        r.success,
        "absorb --force must overwrite collision: stderr={}",
        r.stderr
    );
    // The lobe is now a managed symlink.
    let lobe = sb.claude_home.join("skills").join("review");
    assert!(
        is_symlink(&lobe),
        "lobe must be a managed symlink after --force absorb"
    );

    // The destination content is the LOBE version (replaced), not merged.
    let dest_skill = std::fs::read_to_string(collision.join("SKILL.md")).unwrap();
    assert!(
        dest_skill.contains("LOBE VERSION"),
        "destination SKILL.md must be the absorbed lobe version: {dest_skill}"
    );
    // The stale file that existed only in the old dest copy must be gone
    // (overwrite is a replace of the whole convention path, not a merge).
    assert!(
        !collision.join("stale.txt").exists(),
        "old destination-only file must be removed by --force overwrite (replace, not merge)"
    );
}

// ---- ABS-7: multi-lobe: stray copies deleted; --yes skips; non-TTY errors -

/// When an unmanaged item occupies multiple lobes, all stray copies are removed
/// and a single confirmation prompt is shown. With --yes this is skipped.
// spec: ABS-7
#[test]
fn abs7_multi_lobe_stray_copies_deleted_with_yes() {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let base = std::env::temp_dir().join(format!("mind-abs-ml-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let dest = base.join("personal");
    let mind_home = base.join("mind");
    let lobe1 = base.join("lobe1");
    let lobe2 = base.join("lobe2");

    git_init(&dest);

    // Place the same unmanaged skill in both lobes.
    let skill1 = lobe1.join("skills").join("myskill");
    write_file(&skill1.join("SKILL.md"), "# myskill\n");
    let skill2 = lobe2.join("skills").join("myskill");
    write_file(&skill2.join("SKILL.md"), "# myskill\n");

    // Configure both lobes.
    std::fs::create_dir_all(&mind_home).unwrap();
    let lobe1_str = lobe1.to_string_lossy();
    let lobe2_str = lobe2.to_string_lossy();
    std::fs::write(
        mind_home.join("config.toml"),
        format!("lobes = [\"{lobe1_str}\", \"{lobe2_str}\"]\n"),
    )
    .unwrap();

    let dest_str = dest.to_string_lossy().into_owned();
    let out = Command::new(env!("CARGO_BIN_EXE_mind"))
        .args(["absorb", "skill:myskill", "--to", &dest_str, "--yes"])
        .env("MIND_HOME", &mind_home)
        .env("CLAUDE_HOME", &lobe1)
        .env_remove("MIND_ABSORB_TO")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::piped())
        .output()
        .expect("run mind");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(
        out.status.success(),
        "multi-lobe absorb with --yes must succeed: stdout={stdout} stderr={stderr}"
    );

    // The primary lobe path must be a managed symlink.
    assert!(
        is_symlink(&skill1),
        "primary lobe path must be managed symlink after absorb"
    );
    // The stray lobe copy must be gone (replaced by a managed symlink).
    // learn links into all lobes, so skill2 should now be a symlink.
    assert!(
        is_symlink(&skill2),
        "stray copy in lobe2 must be replaced by managed symlink after absorb"
    );

    let _ = std::fs::remove_dir_all(&base);
}

/// Non-TTY without --yes when there are stray copies fails with ConfirmationRequired.
// spec: ABS-7
#[test]
fn abs7_multi_lobe_non_tty_without_yes_is_confirmation_required() {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let base = std::env::temp_dir().join(format!("mind-abs-ml-nontty-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let dest = base.join("personal");
    let mind_home = base.join("mind");
    let lobe1 = base.join("lobe1");
    let lobe2 = base.join("lobe2");

    git_init(&dest);

    // Place unmanaged skill in both lobes.
    let skill1 = lobe1.join("skills").join("myskill");
    write_file(&skill1.join("SKILL.md"), "# myskill\n");
    let skill2 = lobe2.join("skills").join("myskill");
    write_file(&skill2.join("SKILL.md"), "# myskill\n");

    std::fs::create_dir_all(&mind_home).unwrap();
    let lobe1_str = lobe1.to_string_lossy();
    let lobe2_str = lobe2.to_string_lossy();
    std::fs::write(
        mind_home.join("config.toml"),
        format!("lobes = [\"{lobe1_str}\", \"{lobe2_str}\"]\n"),
    )
    .unwrap();

    let dest_str = dest.to_string_lossy().into_owned();
    let out = Command::new(env!("CARGO_BIN_EXE_mind"))
        .args(["absorb", "skill:myskill", "--to", &dest_str])
        .env("MIND_HOME", &mind_home)
        .env("CLAUDE_HOME", &lobe1)
        .env_remove("MIND_ABSORB_TO")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::piped())
        .output()
        .expect("run mind");
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(
        !out.status.success(),
        "multi-lobe non-TTY without --yes must fail: stderr={stderr}"
    );
    assert!(
        stderr.contains("needs confirmation") || stderr.contains("ConfirmationRequired"),
        "must be ConfirmationRequired: {stderr}"
    );
    // Nothing moved.
    assert!(
        skill1.exists() && !is_symlink(&skill1),
        "lobe1 skill must be unchanged"
    );
    assert!(
        skill2.exists() && !is_symlink(&skill2),
        "lobe2 skill must be unchanged"
    );

    let _ = std::fs::remove_dir_all(&base);
}

// ---- ABS-8: post-absorb manifest entry with effective name -----------------

/// After absorb, the manifest has a managed entry keyed kind:effective-name,
/// with the destination source. Effective name follows the destination prefix.
// spec: ABS-8
#[test]
fn abs8_manifest_keyed_effective_name() {
    let sb = Sandbox::new();
    sb.place_unmanaged_skill("review");
    let dest = sb.dest_spec();

    let r = sb.mind(&["absorb", "skill:review", "--to", &dest, "--yes"]);
    assert!(r.success, "absorb must succeed: stderr={}", r.stderr);

    // `recall skill:review` must show the item as managed.
    let recall = sb.mind(&["recall", "skill:review"]);
    assert!(
        recall.success,
        "recall skill:review must succeed after absorb: stderr={}",
        recall.stderr
    );
    assert!(
        recall.stdout.contains("review"),
        "recall must show the absorbed item: {}",
        recall.stdout
    );
}

/// With a destination source that has a prefix in mind.toml, the installed
/// item's effective name is prefixed.
// spec: ABS-8
#[test]
fn abs8_effective_name_follows_destination_prefix() {
    let sb = Sandbox::new();
    sb.place_unmanaged_skill("review");

    // Write a mind.toml with prefix = "mypfx" to the destination.
    write_file(&sb.dest.join("mind.toml"), "[source]\nprefix = \"mypfx\"\n");
    git(&sb.dest, &["add", "-A"]);
    git(&sb.dest, &["commit", "-qm", "add mind.toml"]);

    let dest = sb.dest_spec();
    let r = sb.mind(&["absorb", "skill:review", "--to", &dest, "--yes"]);
    assert!(
        r.success,
        "absorb must succeed with prefixed dest: stderr={}",
        r.stderr
    );

    // The effective name should be mypfx:review.
    let recall = sb.mind(&["recall", "skill:mypfx:review"]);
    assert!(
        recall.success,
        "recall skill:mypfx:review must work after absorb with prefix: stderr={}",
        recall.stderr
    );
    // The lobe symlink must be at skills/mypfx:review.
    let link = sb.claude_home.join("skills").join("mypfx:review");
    assert!(
        is_symlink(&link),
        "managed link must be at skills/mypfx:review when destination has prefix mypfx: {link:?}"
    );
}

/// The same, for a workflow: the destination's prefix reaches the one kind
/// whose convention path is not `<name>.md`, so the file lands bare at
/// `workflows/deploy.js` in the source while the lobe link takes the prefixed
/// name with the extension AFTER it (`workflows/mypfx:deploy.js`, WF-22) --
/// not `workflows/mypfx:deploy` and not `mypfx:deploy.js.js`.
///
/// It also makes a WF-24 divergence out of nothing the user wrote: the file's
/// `meta.name` is still `deploy` while mind installed it as `mypfx:deploy`, so
/// the absorb must say so rather than leave a silently shadowed workflow.
// spec: ABS-8 WF-22 WF-24 WF-50
#[test]
fn abs8_effective_name_follows_destination_prefix_for_a_workflow() {
    let sb = Sandbox::new();
    sb.place_unmanaged_workflow("deploy");

    write_file(&sb.dest.join("mind.toml"), "[source]\nprefix = \"mypfx\"\n");
    git(&sb.dest, &["add", "-A"]);
    git(&sb.dest, &["commit", "-qm", "add mind.toml"]);

    let dest = sb.dest_spec();
    let r = sb.mind(&["absorb", "workflow:deploy", "--to", &dest, "--yes"]);
    assert!(
        r.success,
        "absorb must succeed with a prefixed dest: stdout={} stderr={}",
        r.stdout, r.stderr
    );

    // The source copy keeps the BARE name: the prefix is an install-time
    // transform, not part of the item's identity in the repo.
    assert!(
        sb.dest.join("workflows/deploy.js").is_file(),
        "the destination source must hold the bare workflows/deploy.js"
    );
    assert!(
        !sb.dest.join("workflows/mypfx:deploy.js").exists(),
        "the prefix must not be baked into the source path"
    );

    let recall = sb.mind(&["recall", "workflow:mypfx:deploy"]);
    assert!(
        recall.success,
        "recall workflow:mypfx:deploy must work after a prefixed absorb: \
         stdout={} stderr={}",
        recall.stdout, recall.stderr
    );

    // spec: WF-22 -- prefix in the stem, `.js` still last.
    let link = sb.claude_home.join("workflows").join("mypfx:deploy.js");
    assert!(
        is_symlink(&link),
        "managed link must be at workflows/mypfx:deploy.js: {link:?}"
    );
    assert!(
        !sb.claude_home.join("workflows/deploy.js").exists(),
        "the unprefixed lobe entry must be gone (absorb claimed it)"
    );
    assert!(
        !sb.claude_home.join("workflows/mypfx:deploy").exists(),
        "the link must not drop the extension"
    );

    // spec: WF-24 -- the prefix created a divergence; absorb's install reports it.
    assert!(
        r.stderr
            .contains("the harness resolves it as 'deploy', not 'mypfx:deploy'"),
        "a prefixed absorb must report the harness-name divergence it created: {}",
        r.stderr
    );
}

/// `forget` is the inverse for a workflow too: the `.js` lobe link and the
/// store copy go, and the destination repo's own copy stays (forget does not
/// own the source). The kind's non-`.md` extension is exactly the sort of
/// detail an uninstall that recomputed paths from kind+name would get wrong;
/// the file registry is what makes it right.
// spec: ABS-8 WF-50
#[test]
fn abs8_forget_is_inverse_of_absorb_for_a_workflow() {
    let sb = Sandbox::new();
    let lobe = sb.place_unmanaged_workflow("deploy");
    let dest = sb.dest_spec();

    let absorb = sb.mind(&["absorb", "workflow:deploy", "--to", &dest, "--yes"]);
    assert!(
        absorb.success,
        "absorb must succeed: stdout={} stderr={}",
        absorb.stdout, absorb.stderr
    );
    assert!(
        is_symlink(&lobe),
        "lobe must be a managed symlink after absorb"
    );
    let store = sb.mind_home.join("store/workflow/deploy");
    assert!(
        store.exists(),
        "the absorbed workflow must have a store copy: {store:?}"
    );

    let forget = sb.mind(&["forget", "workflow:deploy", "--yes"]);
    assert!(
        forget.success,
        "forget of an absorbed workflow must succeed: stdout={} stderr={}",
        forget.stdout, forget.stderr
    );

    assert!(
        !is_symlink(&lobe) && !lobe.exists(),
        "forget must remove the managed .js symlink absorb installed"
    );
    assert!(
        !store.exists(),
        "forget must remove the store copy as well: {store:?}"
    );
    // The destination repo keeps its copy: forget does not own the source.
    assert!(
        sb.dest.join("workflows/deploy.js").is_file(),
        "forget must not reach into the destination source repo"
    );
    let recall = sb.mind(&["recall", "workflow:deploy"]);
    assert!(
        !recall.success,
        "workflow:deploy must not resolve as managed after forget: \
         stdout={} stderr={}",
        recall.stdout, recall.stderr
    );
}

// ---- ABS-9: help text states the three destination ways --------------------

/// absorb --help contains the three destination ways and their precedence.
// spec: ABS-9
#[test]
fn abs9_help_text_states_destination_ways() {
    let sb = Sandbox::new();
    // Run `absorb --help`; clap prints help to stdout (success exit).
    let r = sb.mind(&["absorb", "--help"]);
    // clap may exit 0 or 2 for --help; stdout always has the help text.
    let text = format!("{}\n{}", r.stdout, r.stderr);
    assert!(
        text.contains("--to") || text.contains("MIND_ABSORB_TO") || text.contains("absorb_to"),
        "help must mention at least one of the three destination ways: {text}"
    );
    assert!(
        text.contains("MIND_ABSORB_TO"),
        "help must mention MIND_ABSORB_TO env var: {text}"
    );
    assert!(
        text.contains("absorb_to") || text.contains("config.toml"),
        "help must mention config.toml absorb_to: {text}"
    );
    assert!(
        text.contains("precedence") || text.contains("takes precedence"),
        "help must explicitly state precedence: {text}"
    );
    // Stricter: the three ways must appear in the documented precedence ORDER
    // (--to before MIND_ABSORB_TO before absorb_to). A reordering that silently
    // contradicted ABS-2 would regress this.
    let to_pos = text.find("--to").expect("help mentions --to");
    let env_pos = text
        .find("MIND_ABSORB_TO")
        .expect("help mentions MIND_ABSORB_TO");
    let cfg_pos = text.find("absorb_to").expect("help mentions absorb_to");
    assert!(
        to_pos < env_pos && env_pos < cfg_pos,
        "help must list the destination ways in precedence order \
         (--to < MIND_ABSORB_TO < absorb_to); got positions to={to_pos} env={env_pos} cfg={cfg_pos} in:\n{text}"
    );
}

// ---- ABS-10: transactional: failures leave lobe intact and manifest unchanged

/// When the destination is not a git repo, the lobe file is intact and the
/// manifest is unchanged (absorb is a no-op on failure).
// spec: ABS-10
#[test]
fn abs10_bad_dest_leaves_lobe_intact_and_manifest_unchanged() {
    let sb = Sandbox::new();
    sb.place_unmanaged_skill("review");

    // A non-repo destination.
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let plain_dir = sb.base.join(format!("notarepo-{n}"));
    std::fs::create_dir_all(&plain_dir).unwrap();
    let plain_str = plain_dir.to_string_lossy().into_owned();

    let r = sb.mind(&["absorb", "skill:review", "--to", &plain_str, "--yes"]);
    assert!(!r.success, "must fail with bad destination");

    // Lobe entry must be unchanged (still the original file, not a symlink).
    let lobe = sb.claude_home.join("skills").join("review");
    assert!(
        lobe.exists() && !is_symlink(&lobe),
        "lobe must be unchanged after a failed absorb"
    );

    // recall must not show skill:review as managed.
    let recall = sb.mind(&["recall"]);
    assert!(
        !recall.stdout.contains("[managed]") || !recall.stdout.contains("review"),
        "skill:review must not appear as managed after a failed absorb: {}",
        recall.stdout
    );
}

/// When absorb is declined at the prompt (ABS-7 non-yes), lobe and manifest
/// are unchanged.
// spec: ABS-10
#[test]
fn abs10_collision_leaves_lobe_and_manifest_unchanged() {
    let sb = Sandbox::new();
    sb.place_unmanaged_skill("review");
    let dest = sb.dest_spec();

    // Put a collision at the destination.
    let collision = sb.dest.join("skills").join("review");
    write_file(&collision.join("SKILL.md"), "# existing\n");
    git(&sb.dest, &["add", "-A"]);
    git(&sb.dest, &["commit", "-qm", "add collision"]);

    // Absorb without --force: must fail.
    let r = sb.mind(&["absorb", "skill:review", "--to", &dest, "--yes"]);
    assert!(
        !r.success,
        "collision must cause failure: stderr={}",
        r.stderr
    );

    // Lobe entry must still exist and be the original dir.
    let lobe = sb.claude_home.join("skills").join("review");
    assert!(
        lobe.exists() && !is_symlink(&lobe),
        "lobe must be unchanged after collision error"
    );
    // Destination must not have been clobbered.
    let existing_content = std::fs::read_to_string(collision.join("SKILL.md")).unwrap();
    assert!(
        existing_content.contains("existing"),
        "destination must not be clobbered"
    );
    // Manifest must not have a skill:review entry.
    let recall = sb.mind(&["recall", "skill:review"]);
    assert!(
        !recall.success,
        "skill:review must not be in manifest after failed absorb"
    );
}

// ---- round-trip: forget is the inverse of absorb (ABS-8) -------------------

/// After absorb, the item is an ordinary managed item, so `forget` removes it
/// like any installed item: the managed symlink is gone afterward and `recall`
/// no longer lists it as managed. (The source copy stays in the dest repo, which
/// `forget` does not own — the spec inverse is the lobe link + manifest entry.)
// spec: ABS-8
#[test]
fn abs8_forget_is_inverse_of_absorb() {
    let sb = Sandbox::new();
    let lobe = sb.place_unmanaged_skill("review");
    let dest = sb.dest_spec();

    let absorb = sb.mind(&["absorb", "skill:review", "--to", &dest, "--yes"]);
    assert!(
        absorb.success,
        "absorb must succeed: stderr={}",
        absorb.stderr
    );
    assert!(
        is_symlink(&lobe),
        "lobe must be a managed symlink after absorb"
    );

    // forget the now-managed item.
    let forget = sb.mind(&["forget", "skill:review", "--yes"]);
    assert!(
        forget.success,
        "forget of an absorbed item must succeed: stdout={} stderr={}",
        forget.stdout, forget.stderr
    );

    // The managed symlink is gone (forget removed the link it installed).
    assert!(
        !is_symlink(&lobe),
        "forget must remove the managed symlink installed by absorb"
    );

    // recall no longer reports skill:review as a managed item.
    let recall = sb.mind(&["recall", "skill:review"]);
    assert!(
        !recall.success,
        "skill:review must not resolve as managed after forget: stdout={} stderr={}",
        recall.stdout, recall.stderr
    );
}

// ---- lock mode: absorb is Exclusive ----------------------------------------

/// The absorb command takes the Exclusive lock (STO-41 requirement; tested via
/// the parse-time classification in main.rs, but cross-checked here as a CLI test).
// spec: ABS-1
#[test]
fn absorb_command_parses() {
    // Verify that `mind absorb skill:foo --to /tmp/dest --force` parses.
    // We run help to check parse (the command does not execute since we have no lobe item).
    let out = Command::new(env!("CARGO_BIN_EXE_mind"))
        .args(["absorb", "--help"])
        .output()
        .expect("run mind absorb --help");
    // clap prints help to stdout; exit code is 0.
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "absorb --help must exit 0: {text}");
    assert!(
        text.contains("Usage: mind absorb") && text.contains("--to") && text.contains("--force"),
        "absorb --help must show its usage and flags: {text}"
    );
    // The full invocation parses: with nothing to absorb it fails at run time
    // (not-installed), not as a clap usage error (exit 2).
    let sb = Sandbox::new();
    let dest = sb.dest_spec();
    let r = sb.mind(&["absorb", "skill:foo", "--to", &dest, "--force"]);
    assert!(!r.success, "nothing to absorb: {} {}", r.stdout, r.stderr);
    assert!(
        r.stderr.contains("'foo' is not installed") && !r.stderr.contains("Usage:"),
        "absorb skill:foo --to <dest> --force must parse and reach the lookup: {}",
        r.stderr
    );
}

// ---- git helper unit tests (in the lib) ------------------------------------
// These verify the git helpers added to src/git.rs for ABS-5 (git_init, is_repo,
// add_all, commit). They are in this integration test file because they need
// an on-disk repo.

/// git_init creates a repository and git::is_repo returns true.
// spec: ABS-5
#[test]
fn git_helpers_init_and_is_repo() {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("mind-abs-githelp-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // A fresh dir is not a repo.
    assert!(
        !Command::new("git")
            .args(["rev-parse", "--git-dir"])
            .current_dir(&dir)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false),
        "sanity: empty dir must not be a git repo"
    );

    // After git_init, it is a repo (verify via git CLI directly).
    git_init(&dir);
    assert!(
        Command::new("git")
            .args(["rev-parse", "--git-dir"])
            .current_dir(&dir)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false),
        "after git_init, git rev-parse --git-dir must succeed"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// is_repo returns false for a non-repo directory and true for an initialized one.
// spec: ABS-5
#[test]
fn is_repo_distinguishes_repo_from_plain_dir() {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let plain =
        std::env::temp_dir().join(format!("mind-abs-isrepo-plain-{}-{n}", std::process::id()));
    let repo =
        std::env::temp_dir().join(format!("mind-abs-isrepo-repo-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&plain).unwrap();
    git_init(&repo);

    // Call the binary's is_repo equivalent through the git rev-parse check.
    // (We can't call crate::git::is_repo from integration tests directly,
    // so we check via git CLI — the same test as git_helpers_init_and_is_repo.)
    let plain_result = Command::new("git")
        .args(["rev-parse", "--git-dir"])
        .current_dir(&plain)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    let repo_result = Command::new("git")
        .args(["rev-parse", "--git-dir"])
        .current_dir(&repo)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);

    assert!(!plain_result, "plain dir must not be a git repo");
    assert!(repo_result, "initialized repo must be a git repo");

    let _ = std::fs::remove_dir_all(&plain);
    let _ = std::fs::remove_dir_all(&repo);
}

// ---- ABS-10: post-copy failure (commit failure) leaves lobe intact ----------

/// When git commit fails AFTER the item has been copied to the destination,
/// the original lobe entry must be restored and the manifest left unchanged.
/// We use a bare git repository as the destination: `is_repo` returns true
/// (git rev-parse --git-dir works), but `git add -A` fails because a bare repo
/// has no working tree. This deterministically triggers the commit-failure path
/// inside absorb after the copy to dest has already happened.
// spec: ABS-10
#[test]
fn abs10_commit_failure_after_copy_restores_lobe_entry() {
    let sb = Sandbox::new();
    let lobe_path = sb.place_unmanaged_agent("myagent");

    // Create a bare git repo as the destination.
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let bare_repo = sb
        .base
        .join(format!("bare-dest-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&bare_repo).unwrap();
    // git init --bare: has no working tree, so git add -A fails.
    let status = std::process::Command::new("git")
        .args(["init", "--bare", "-q"])
        .current_dir(&bare_repo)
        .status()
        .expect("git init --bare");
    assert!(status.success(), "git init --bare must succeed");

    let bare_str = bare_repo.to_string_lossy().into_owned();
    let r = sb.mind(&["absorb", "agent:myagent", "--to", &bare_str, "--yes"]);
    assert!(
        !r.success,
        "absorb into a bare repo must fail (git add fails): stdout={} stderr={}",
        r.stdout, r.stderr
    );

    // ABS-10: the original lobe entry must be intact (not deleted, not a symlink).
    assert!(
        lobe_path.exists(),
        "lobe entry must still exist after commit failure: {lobe_path:?}"
    );
    assert!(
        !is_symlink(&lobe_path),
        "lobe entry must be the original file, not a managed symlink: {lobe_path:?}"
    );

    // The manifest must not have an entry for agent:myagent.
    let recall = sb.mind(&["recall", "agent:myagent"]);
    assert!(
        !recall.success,
        "agent:myagent must not be in manifest after failed absorb: stdout={} stderr={}",
        recall.stdout, recall.stderr
    );
}

// ---- ABS-10: meld failure after copy leaves lobe + strays intact -----------

#[test]
fn abs10_invalid_destination_manifest_preserves_files_and_history() {
    // spec: ABS-10
    let sb = Sandbox::new();
    let lobe = sb.place_unmanaged_rule("notes");
    let existing = sb.dest.join("rules/notes.md");
    write_file(&existing, "# committed notes\n");
    write_file(&sb.dest.join("mind.toml"), "[source\n");
    git(&sb.dest, &["add", "-A"]);
    git(
        &sb.dest,
        &["commit", "-qm", "add existing notes and invalid manifest"],
    );
    let before = last_commit_msg(&sb.dest);
    write_file(&existing, "# local edits\n");

    let r = sb.mind(&[
        "absorb",
        "rule:notes",
        "--to",
        &sb.dest_spec(),
        "--force",
        "--yes",
    ]);
    assert!(!r.success, "{}", r.stdout);
    assert!(r.stderr.contains("mind.toml"), "{}", r.stderr);
    assert_eq!(last_commit_msg(&sb.dest), before);
    assert_eq!(
        std::fs::read_to_string(existing).unwrap(),
        "# local edits\n"
    );
    assert_eq!(std::fs::read_to_string(lobe).unwrap(), "# notes rule\n");
}

/// A meld failure that occurs AFTER the item has been copied to the destination
/// and committed (but BEFORE the original lobe entry is removed) must leave the
/// original lobe entry intact and the manifest unchanged. The destination
/// manifest parses, but meld refuses its minimum version in a non-TTY run.
// spec: ABS-10
#[test]
fn abs10_meld_failure_after_copy_leaves_lobe_intact() {
    let sb = Sandbox::new();
    let lobe_path = sb.place_unmanaged_rule("meldfail");
    let dest = sb.dest_spec();

    write_file(
        &sb.dest.join("mind.toml"),
        "[source]\nmin-mind-version = \"999.0.0\"\n",
    );
    git(&sb.dest, &["add", "-A"]);
    git(&sb.dest, &["commit", "-qm", "require a newer mind"]);

    let r = sb.mind(&["absorb", "rule:meldfail", "--to", &dest, "--yes"]);
    assert!(
        !r.success,
        "absorb must fail when meld rejects the minimum version: stdout={} stderr={}",
        r.stdout, r.stderr
    );
    assert!(r.stderr.contains("999.0.0"), "{}", r.stderr);
    assert_eq!(last_commit_msg(&sb.dest), "absorb rule:meldfail");

    // ABS-10: the original lobe entry must be intact (commit happened, but the
    // meld failure occurs before the original is removed).
    assert!(
        lobe_path.exists() && !is_symlink(&lobe_path),
        "lobe entry must be intact after a meld failure: {lobe_path:?}"
    );

    // The manifest must not have a rule:meldfail entry.
    let recall = sb.mind(&["recall", "rule:meldfail"]);
    assert!(
        !recall.success,
        "rule:meldfail must not be in manifest after a failed absorb"
    );
}

/// ABS-10 + ABS-7: a destination manifest error leaves both the primary lobe
/// entry and its stray copies intact.
// spec: ABS-10
#[test]
fn abs10_failure_does_not_delete_stray_copies_in_other_lobes() {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let base = std::env::temp_dir().join(format!("mind-abs-strays-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let dest = base.join("personal");
    let mind_home = base.join("mind");
    let lobe1 = base.join("lobe1");
    let lobe2 = base.join("lobe2");

    git_init(&dest);

    // The same unmanaged skill in two lobes; lobe2 holds the stray copy.
    let skill1 = lobe1.join("skills").join("mystray");
    write_file(&skill1.join("SKILL.md"), "# mystray primary\n");
    let skill2 = lobe2.join("skills").join("mystray");
    write_file(&skill2.join("SKILL.md"), "# mystray stray\n");

    std::fs::create_dir_all(&mind_home).unwrap();
    let lobe1_str = lobe1.to_string_lossy();
    let lobe2_str = lobe2.to_string_lossy();
    std::fs::write(
        mind_home.join("config.toml"),
        format!("lobes = [\"{lobe1_str}\", \"{lobe2_str}\"]\n"),
    )
    .unwrap();

    // A malformed mind.toml fails before the copy.
    write_file(
        &dest.join("mind.toml"),
        "[source]\n= = invalid = toml = =\n",
    );
    git(&dest, &["add", "-A"]);
    git(&dest, &["commit", "-qm", "bad toml"]);

    let dest_str = dest.to_string_lossy().into_owned();
    let out = Command::new(env!("CARGO_BIN_EXE_mind"))
        .args(["absorb", "skill:mystray", "--to", &dest_str, "--yes"])
        .env("MIND_HOME", &mind_home)
        .env("CLAUDE_HOME", &lobe1)
        .env_remove("MIND_ABSORB_TO")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::piped())
        .output()
        .expect("run mind");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(
        !out.status.success(),
        "absorb must fail on the malformed dest mind.toml: stdout={stdout} stderr={stderr}"
    );

    // Both lobe copies must survive as original files (no stray deletion on failure).
    assert!(
        skill1.exists() && !is_symlink(&skill1),
        "primary lobe copy must survive a failed absorb"
    );
    assert!(
        skill2.exists() && !is_symlink(&skill2),
        "stray lobe copy must NOT be deleted by a failed absorb"
    );
    // And byte-for-byte: the stray's distinct content is preserved.
    let stray_content = std::fs::read_to_string(skill2.join("SKILL.md")).unwrap();
    assert!(
        stray_content.contains("mystray stray"),
        "stray copy content must be untouched: {stray_content}"
    );

    let _ = std::fs::remove_dir_all(&base);
}

// ---- ABS-10: learn failure AFTER original removed restores backup ----------

/// The subtlest restore branch: a `learn` failure that occurs AFTER the original
/// lobe entry has already been removed (absorb step 5) must restore the backup
/// to the lobe path byte-for-byte. We induce the learn failure with an unresolved
/// `{{ns:}}` reference token in the item: copy, commit, and meld all succeed, but
/// `learn`'s reference expansion raises `BadReference` for the dangling token,
/// hitting the post-removal restore path. The lobe file must reappear with its
/// original content and the manifest must stay empty.
// spec: ABS-10
#[test]
fn abs10_learn_failure_after_removal_restores_backup() {
    let sb = Sandbox::new();
    // A skill whose body references a sibling that does not exist. learn's
    // {{ns:}} expansion will reject it with BadReference -- after the original
    // lobe entry has already been removed in step 5.
    let lobe_path = sb.claude_home.join("skills").join("badref");
    let original = "# badref skill\n\nhand off to {{ns:nonexistent}}\n";
    write_file(&lobe_path.join("SKILL.md"), original);
    let dest = sb.dest_spec();

    let r = sb.mind(&["absorb", "skill:badref", "--to", &dest, "--yes"]);
    assert!(
        !r.success,
        "absorb must fail when learn cannot resolve a dangling reference: stdout={} stderr={}",
        r.stdout, r.stderr
    );

    // ABS-10: the lobe entry must be restored from the backup -- it must exist,
    // be the original file (not a symlink), and have the exact original content.
    assert!(
        lobe_path.exists(),
        "lobe entry must be restored after a post-removal learn failure: {lobe_path:?}"
    );
    assert!(
        !is_symlink(&lobe_path),
        "restored lobe entry must be the original file, not a managed symlink"
    );
    let restored = std::fs::read_to_string(lobe_path.join("SKILL.md")).unwrap();
    assert_eq!(
        restored, original,
        "restored lobe content must be byte-for-byte the original"
    );

    // The manifest must not have a skill:badref entry (learn never completed).
    let recall = sb.mind(&["recall", "skill:badref"]);
    assert!(
        !recall.success,
        "skill:badref must not be in manifest after a failed absorb"
    );

    // No leftover backup in the mind tmp dir (success or failure drops it).
    let backup = sb
        .mind_home
        .join(".tmp")
        .join("absorb-backup")
        .join("skill")
        .join("badref");
    assert!(
        !backup.exists(),
        "the absorb backup must be cleaned up after a failed absorb: {backup:?}"
    );
}

// ---- C3 / ABS-7: json mode WITH --yes proceeds -----------------------------

/// `--json --yes` must bypass the ABS-7 destructive-confirm gate and complete
/// the absorb. The json refusal is only for the missing-confirmation case; an
/// explicit `--yes` is the documented bypass and must still work under json.
// spec: ABS-7
#[test]
fn abs7_json_mode_with_yes_proceeds() {
    let sb = Sandbox::new();
    let lobe_path = sb.place_unmanaged_skill("jsonyes");
    let dest = sb.dest_spec();

    let r = sb.mind(&["--json", "--yes", "absorb", "skill:jsonyes", "--to", &dest]);
    assert!(
        r.success,
        "absorb --json --yes must proceed: stdout={} stderr={}",
        r.stdout, r.stderr
    );
    // The lobe path is now a managed symlink (absorb completed).
    assert!(
        is_symlink(&lobe_path),
        "lobe must be a managed symlink after absorb --json --yes"
    );
    // The item is in the manifest.
    let recall = sb.mind(&["recall", "skill:jsonyes"]);
    assert!(
        recall.success,
        "skill:jsonyes must be installed after absorb --json --yes: {}",
        recall.stdout
    );
}

// ---- C5: legitimate nested scan root works ---------------------------------

/// A destination whose `mind.toml` declares a legitimate nested scan root
/// (`roots = ["sub"]`, fully contained in the repo) must NOT be rejected: the
/// containment check is only meant to reject escapes. The item lands under the
/// nested root's convention path and absorb completes.
// spec: ABS-10
#[test]
fn c5_legitimate_nested_root_is_accepted() {
    let sb = Sandbox::new();
    let lobe_path = sb.place_unmanaged_rule("nestedok");
    let dest = sb.dest_spec();

    // Declare a nested scan root that exists within the repo.
    std::fs::create_dir_all(sb.dest.join("sub")).unwrap();
    write_file(&sb.dest.join("mind.toml"), "[source]\nroots = [\"sub\"]\n");
    git(&sb.dest, &["add", "-A"]);
    git(&sb.dest, &["commit", "-qm", "add nested root"]);

    let r = sb.mind(&["absorb", "rule:nestedok", "--to", &dest, "--yes"]);
    assert!(
        r.success,
        "absorb into a legitimate nested root must succeed: stdout={} stderr={}",
        r.stdout, r.stderr
    );
    // The item file landed under the nested root's rules dir.
    let landed = sb.dest.join("sub").join("rules").join("nestedok.md");
    assert!(
        landed.exists(),
        "item must land under the nested scan root: {landed:?}"
    );
    // The lobe is now a managed symlink.
    assert!(
        is_symlink(&lobe_path),
        "lobe must be a managed symlink after absorb into a nested root"
    );
}

// ---- C5: escaping scan root that EXISTS on disk (canonicalize path) ---------

/// The containment check has two code paths: `canonicalize` when the candidate
/// root exists on disk, and a logical `normalize_path` fallback when it does not.
/// The `../../outside` test covers the non-existent (normalize_path) path. This
/// test covers the EXISTING-on-disk (canonicalize) path: the escaping root
/// directory is created before absorb runs, so `canonicalize` resolves it to a
/// real path outside the repo and the containment check must still reject it.
// spec: ABS-10
#[test]
fn c5_escaping_root_that_exists_on_disk_is_rejected() {
    let sb = Sandbox::new();
    let lobe_path = sb.place_unmanaged_rule("escapereal");
    let dest = sb.dest_spec();

    // Create the escape-target directory OUTSIDE the repo so canonicalize succeeds.
    let outside = sb.base.join("outside-real");
    std::fs::create_dir_all(&outside).unwrap();

    // Point roots at it via a relative path that climbs out of the repo. Because
    // the target exists, first_scan_root takes the canonicalize branch.
    write_file(
        &sb.dest.join("mind.toml"),
        "[source]\nroots = [\"../outside-real\"]\n",
    );
    git(&sb.dest, &["add", "-A"]);
    git(&sb.dest, &["commit", "-qm", "add existing escaping root"]);

    let r = sb.mind(&["absorb", "rule:escapereal", "--to", &dest, "--yes"]);
    assert!(
        !r.success,
        "an existing escaping root (canonicalize branch) must be rejected: stdout={} stderr={}",
        r.stdout, r.stderr
    );

    // The lobe entry must be untouched (rejection happens before any move).
    assert!(
        lobe_path.exists() && !is_symlink(&lobe_path),
        "lobe entry must be unchanged after escaping-root rejection: {lobe_path:?}"
    );
    // Nothing must have been written into the escape target.
    let leaked = outside.join("rules").join("escapereal.md");
    assert!(
        !leaked.exists(),
        "nothing must be written outside the repo: {leaked:?}"
    );
    // The manifest must not have a rule:escapereal entry.
    let recall = sb.mind(&["recall", "rule:escapereal"]);
    assert!(
        !recall.success,
        "rule:escapereal must not be in manifest after rejection"
    );
}

// ---- C3 / ABS-7: json mode without --yes is ConfirmationRequired -----------

/// Under --json without --yes, when stray copies exist (multi-lobe), absorb must
/// return ConfirmationRequired rather than silently proceeding. json mode is
/// treated as non-interactive for destructive confirmations.
///
/// The test fixture uses a non-TTY process (piped stdin/stdout), which is the
/// same non-interactive context CI and automation use. The json flag must refuse
/// regardless of TTY status.
// spec: ABS-7
#[test]
fn abs7_json_mode_without_yes_when_stray_copies_is_confirmation_required() {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let base = std::env::temp_dir().join(format!("mind-abs-json-c3-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let dest = base.join("personal");
    let mind_home = base.join("mind");
    let lobe1 = base.join("lobe1");
    let lobe2 = base.join("lobe2");

    git_init(&dest);

    // Place the same unmanaged skill in both lobes (so there are stray copies
    // to trigger the ABS-7 destructive-confirm path).
    let skill1 = lobe1.join("skills").join("myjson");
    write_file(&skill1.join("SKILL.md"), "# myjson\n");
    let skill2 = lobe2.join("skills").join("myjson");
    write_file(&skill2.join("SKILL.md"), "# myjson\n");

    std::fs::create_dir_all(&mind_home).unwrap();
    let lobe1_str = lobe1.to_string_lossy();
    let lobe2_str = lobe2.to_string_lossy();
    std::fs::write(
        mind_home.join("config.toml"),
        format!("lobes = [\"{lobe1_str}\", \"{lobe2_str}\"]\n"),
    )
    .unwrap();

    let dest_str = dest.to_string_lossy().into_owned();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_mind"))
        // --json flag but no --yes: destructive action must refuse.
        .args(["--json", "absorb", "skill:myjson", "--to", &dest_str])
        .env("MIND_HOME", &mind_home)
        .env("CLAUDE_HOME", &lobe1)
        .env_remove("MIND_ABSORB_TO")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::piped())
        .output()
        .expect("run mind");
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();

    assert!(
        !out.status.success(),
        "absorb --json without --yes must fail when stray copies exist: stdout={stdout} stderr={stderr}"
    );
    // Under --json the ConfirmationRequired error goes to stdout as the CLI-181 envelope.
    // spec: CLI-181
    let v: serde_json::Value = serde_json::from_str(stdout.trim())
        .unwrap_or_else(|e| panic!("stdout must be a JSON error envelope, got {e}: {stdout:?}"));
    assert_eq!(v["schema"], 1, "schema must be 1: {stdout}");
    assert_eq!(
        v["error"]["kind"], "confirmation-required",
        "kind must be confirmation-required: {stdout}"
    );

    // Nothing must have been moved: both lobe entries must be original files.
    assert!(
        skill1.exists() && !is_symlink(&skill1),
        "lobe1 skill must be unchanged"
    );
    assert!(
        skill2.exists() && !is_symlink(&skill2),
        "lobe2 skill must be unchanged"
    );

    let _ = std::fs::remove_dir_all(&base);
}

// ---- C3 / ABS-7: single-lobe json mode without --yes is also guarded -------

/// Even in the single-lobe case (no stray copies), --json without --yes must
/// still refuse with ConfirmationRequired, because json is always non-interactive.
// spec: ABS-7
#[test]
fn abs7_json_mode_single_lobe_without_yes_is_confirmation_required() {
    let sb = Sandbox::new();
    let lobe_path = sb.place_unmanaged_skill("solo");
    let dest = sb.dest_spec();

    // Single lobe: no stray copies. Still json mode must refuse without --yes.
    let r = sb.mind(&["--json", "absorb", "skill:solo", "--to", &dest]);
    assert!(
        !r.success,
        "--json without --yes must fail even with single lobe: stdout={} stderr={}",
        r.stdout, r.stderr
    );
    // Under --json the ConfirmationRequired error goes to stdout as the CLI-181 envelope.
    // spec: CLI-181
    let v: serde_json::Value = serde_json::from_str(r.stdout.trim()).unwrap_or_else(|e| {
        panic!(
            "stdout must be a JSON error envelope, got {e}: {:?}",
            r.stdout
        )
    });
    assert_eq!(v["schema"], 1, "schema must be 1: {}", r.stdout);
    assert_eq!(
        v["error"]["kind"], "confirmation-required",
        "kind must be confirmation-required: {}",
        r.stdout
    );
    // Lobe must be unchanged.
    assert!(
        lobe_path.exists() && !is_symlink(&lobe_path),
        "lobe must be unchanged after json refusal"
    );
}

// ---- C4: absorb --json emits structured result (ABS-11) ---------------------

/// `absorb --yes --json` must emit exactly one JSON object with the fields
/// mandated by ABS-11: action "absorb", outcome "absorbed", and a `key` field
/// set to the effective `kind:name` the item is now managed under.
// spec: ABS-11
#[test]
fn absorb_json_emits_structured_result() {
    let sb = Sandbox::new();
    let dest = sb.dest_spec();

    // Place an unmanaged agent and absorb it with --yes --json.
    sb.place_unmanaged_agent("jsonagent");
    let r = sb.mind(&[
        "--json",
        "absorb",
        "agent:jsonagent",
        "--to",
        &dest,
        "--yes",
    ]);
    assert!(
        r.success,
        "absorb --yes --json must succeed: stdout={} stderr={}",
        r.stdout, r.stderr
    );
    // Stdout must be exactly one parseable JSON object.
    let v: serde_json::Value = serde_json::from_str(r.stdout.trim()).unwrap_or_else(|e| {
        panic!(
            "absorb --yes --json stdout must be one valid JSON object, got error {e}: '{}'",
            r.stdout
        )
    });
    assert_eq!(v["action"], "absorb", "action must be 'absorb': {v}");
    assert_eq!(v["outcome"], "absorbed", "outcome must be 'absorbed': {v}");
    let key = v["key"]
        .as_str()
        .unwrap_or_else(|| panic!("key field must be a string: {v}"));
    assert!(
        key.contains("agent") && key.contains("jsonagent"),
        "key must encode the managed kind:name (agent:jsonagent): '{key}'"
    );
}

// ---- C5: dest mind.toml roots escaping the repo => error --------------------

/// When the destination's mind.toml declares a `roots` entry that escapes the
/// repo directory (e.g. `../../outside`), absorb must error before any filesystem
/// mutation. Nothing must be moved and the lobe entry must be intact.
// spec: ABS-10
#[test]
fn c5_dest_roots_escaping_repo_is_error_nothing_moved() {
    let sb = Sandbox::new();
    let lobe_path = sb.place_unmanaged_rule("escaperule");
    let dest = sb.dest_spec();

    // Write a mind.toml whose roots entry escapes the repo.
    write_file(
        &sb.dest.join("mind.toml"),
        "[source]\nroots = [\"../../outside\"]\n",
    );
    git(&sb.dest, &["add", "-A"]);
    git(&sb.dest, &["commit", "-qm", "add escaping roots"]);

    let r = sb.mind(&["absorb", "rule:escaperule", "--to", &dest, "--yes"]);
    assert!(
        !r.success,
        "a dest with escaping roots must fail: stdout={} stderr={}",
        r.stdout, r.stderr
    );

    // The lobe entry must be intact (nothing was moved).
    assert!(
        lobe_path.exists() && !is_symlink(&lobe_path),
        "lobe entry must be unchanged after escaping-roots error: {lobe_path:?}"
    );

    // The manifest must not have a rule:escaperule entry.
    let recall = sb.mind(&["recall", "rule:escaperule"]);
    assert!(
        !recall.success,
        "rule:escaperule must not be in manifest after failed absorb"
    );
}

/// A learn failure after the dest commit and a fresh meld restores the lobe
/// entry, unregisters the source this absorb call melded, and names the
/// residual dest commit in a warning.
// spec: ABS-12
#[test]
fn abs12_learn_failure_restores_lobe_and_unregisters_fresh_meld() {
    let sb = Sandbox::new();
    let lobe_path = sb.place_unmanaged_skill("probe");
    let original = std::fs::read_to_string(lobe_path.join("SKILL.md")).unwrap();
    let dest = sb.dest_spec();

    // An authoritative mind.toml whose [discover] skill glob matches nothing:
    // the absorbed skill is committed into dest but never offered by the
    // catalog, so the learn step fails after the commit and the fresh meld.
    // Committed here: absorb commits only the item's own path (ABS-13).
    write_file(
        &sb.dest.join("mind.toml"),
        "[discover.skills]\ninclude = [\"nomatch/*/SKILL.md\"]\n",
    );
    git(&sb.dest, &["add", "mind.toml"]);
    git(&sb.dest, &["commit", "-qm", "discover nothing"]);

    let r = sb.mind(&["absorb", "skill:probe", "--to", &dest, "--yes"]);
    assert!(
        !r.success,
        "absorb must fail when learn cannot resolve the item: stdout={} stderr={}",
        r.stdout, r.stderr
    );

    // The lobe entry is restored as a real file (ABS-10), same content.
    assert!(
        lobe_path.exists() && !is_symlink(&lobe_path),
        "lobe entry must be restored after the failed learn: {lobe_path:?}"
    );
    assert_eq!(
        std::fs::read_to_string(lobe_path.join("SKILL.md")).unwrap(),
        original,
        "restored lobe content must match the original"
    );

    // The dest source registered by this call is unregistered again.
    let sources = sb.mind(&["recall", "--sources"]);
    assert!(
        !sources.stdout.contains("personal"),
        "the freshly-melded dest source must be unregistered after the \
         failed learn: {}",
        sources.stdout
    );

    // The dest commit is left in place and named in a warning.
    assert_eq!(
        last_commit_msg(&sb.dest),
        "absorb skill:probe",
        "the dest commit must be left in place"
    );
    let combined = format!("{}{}", r.stdout, r.stderr);
    assert!(
        combined.contains("absorb left commit 'absorb skill:probe'"),
        "the residual commit must be named in a warning: {combined}"
    );
}

/// Files changed in the commit at `rev` in `dir`, one per line.
fn commit_files(dir: &Path, rev: &str) -> String {
    let out = Command::new("git")
        .args(["show", "--name-only", "--pretty=format:", rev])
        .current_dir(dir)
        .output()
        .expect("git show");
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

// ---- ABS-13: the commit holds only the item ------------------------------------

/// Unrelated changes in the destination repo stay out of absorb's commit.
// spec: ABS-13
#[test]
fn abs13_commit_holds_only_the_absorbed_item() {
    let sb = Sandbox::new();
    sb.place_unmanaged_skill("review");
    write_file(&sb.dest.join(".env"), "TOKEN=secret\n");
    write_file(&sb.dest.join("README.md"), "# personal\nedited\n");
    let dest = sb.dest_spec();

    let r = sb.mind(&["absorb", "skill:review", "--to", &dest, "--yes"]);
    assert!(r.success, "absorb failed: {} {}", r.stdout, r.stderr);

    assert_eq!(commit_files(&sb.dest, "HEAD"), "skills/review/SKILL.md");
    let status = Command::new("git")
        .args(["status", "--porcelain"])
        .current_dir(&sb.dest)
        .output()
        .unwrap();
    let status = String::from_utf8(status.stdout).unwrap();
    assert!(
        status.contains("?? .env"),
        "untracked file left alone: {status}"
    );
    assert!(
        status.contains(" M README.md"),
        "edit left uncommitted: {status}"
    );
}

// ---- ABS-14: symlinks ----------------------------------------------------------

/// A symlink inside the item is refused before anything reaches the
/// destination: no copy of its target, no commit, the lobe entry untouched.
// spec: ABS-14 ABS-10
#[test]
fn abs14_nested_symlink_is_refused_before_any_copy() {
    let sb = Sandbox::new();
    let secret_dir = sb.base.join("secrets");
    write_file(&secret_dir.join("id_rsa"), "PRIVATE KEY\n");
    let lobe_path = sb.place_unmanaged_skill("leaky");
    std::os::unix::fs::symlink(&secret_dir, lobe_path.join("data")).unwrap();
    let dest = sb.dest_spec();

    let r = sb.mind(&["absorb", "skill:leaky", "--to", &dest, "--yes"]);
    assert!(!r.success, "absorb must refuse: {} {}", r.stdout, r.stderr);
    assert!(
        format!("{}{}", r.stdout, r.stderr).contains("must not contain symlinks"),
        "the refusal should name the symlink: {} {}",
        r.stdout,
        r.stderr
    );
    assert!(
        !sb.dest.join("skills/leaky").exists(),
        "nothing may be written to the destination"
    );
    assert_eq!(
        last_commit_msg(&sb.dest),
        "init",
        "nothing may be committed"
    );
    assert!(lobe_path.join("SKILL.md").is_file(), "lobe entry kept");
    assert!(
        is_symlink(&lobe_path.join("data")),
        "lobe entry kept as it was"
    );
}

/// A lobe entry that is itself a symlink is absorbed by its target's content.
// spec: ABS-14
#[test]
fn abs14_top_level_symlink_is_absorbed_by_content() {
    let sb = Sandbox::new();
    let real = sb.base.join("dev").join("review");
    write_file(&real.join("SKILL.md"), "# review skill\n");
    std::fs::create_dir_all(sb.claude_home.join("skills")).unwrap();
    std::os::unix::fs::symlink(&real, sb.claude_home.join("skills/review")).unwrap();
    let dest = sb.dest_spec();

    let r = sb.mind(&["absorb", "skill:review", "--to", &dest, "--yes"]);
    assert!(r.success, "absorb failed: {} {}", r.stdout, r.stderr);
    let copied = sb.dest.join("skills/review/SKILL.md");
    assert!(
        std::fs::symlink_metadata(&copied).is_ok_and(|m| m.file_type().is_file()),
        "the target's content is copied in as a real file"
    );
    assert_eq!(std::fs::read_to_string(copied).unwrap(), "# review skill\n");
    assert!(
        real.join("SKILL.md").is_file(),
        "the link target is untouched"
    );
}

/// A learn failure restores a symlinked lobe entry as the same symlink.
// spec: ABS-12
#[test]
fn abs12_learn_failure_restores_a_symlinked_entry_as_the_symlink() {
    let sb = Sandbox::new();
    let real = sb.base.join("dev").join("badref");
    write_file(
        &real.join("SKILL.md"),
        "# badref skill\n\nhand off to {{ns:nonexistent}}\n",
    );
    let lobe_path = sb.claude_home.join("skills").join("badref");
    std::fs::create_dir_all(lobe_path.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&real, &lobe_path).unwrap();
    let dest = sb.dest_spec();

    let r = sb.mind(&["absorb", "skill:badref", "--to", &dest, "--yes"]);
    assert!(!r.success, "learn must fail: {} {}", r.stdout, r.stderr);
    assert!(is_symlink(&lobe_path), "restored as a symlink, not a copy");
    assert_eq!(std::fs::read_link(&lobe_path).unwrap(), real);
    assert!(
        real.join("SKILL.md").is_file(),
        "the link target is untouched"
    );
}
