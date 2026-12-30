//! A home as mind 0.60 wrote it still works (STO-106). The state below is
//! frozen: a change that needs it edited breaks the homes users have.

use super::*;

const LIB: &str = "https://git.example.test/acme/lib";

const SOURCES: &str = r#"{
  "version": 1,
  "sources": [
    {
      "name": "git.example.test/acme/lib@li",
      "url": "https://git.example.test/acme/lib",
      "host": "git.example.test",
      "owner": "acme",
      "repo": "lib",
      "commit": "{COMMIT}",
      "description": null,
      "alias": "li",
      "as_alias": "li",
      "pin": {
        "kind": "version",
        "value": {
          "range": "^1",
          "resolved": "1.0.0",
          "tag": "v1.0.0",
          "highest": "1.0.0",
          "highest_tag": "v1.0.0"
        }
      },
      "roots": null,
      "flat_skills": false,
      "install_hooks": [
        {
          "command": "echo setup",
          "ran_at": "{COMMIT}",
          "event": "install"
        }
      ],
      "profiles": ["base", "more"],
      "profile_snapshot": ["agent:dev", "skill:one", "skill:two", "tool:t"],
      "whole_snapshot": ["agent:dev", "skill:one", "skill:two", "tool:t"]
    }
  ]
}"#;

const MANIFEST: &str = r#"{
  "version": 1,
  "items": {
    "agent:li:dev": {
      "kind": "agent",
      "name": "li:dev",
      "bare_name": "dev",
      "source": "git.example.test/acme/lib@li",
      "commit": "{COMMIT}",
      "hash": "2648c354995bc7f5",
      "store": "store/agent/li:dev",
      "links": ["{CLAUDE}/agents/dev.md", "{BASE}/lobe2/agents/dev.md"],
      "description": "d",
      "install_hooks": [],
      "profiles": ["base"],
      "version": "1.0.0"
    },
    "skill:li:one": {
      "kind": "skill",
      "name": "li:one",
      "bare_name": "one",
      "source": "git.example.test/acme/lib@li",
      "commit": "{COMMIT}",
      "hash": "de7a219b4f87129d",
      "store": "store/skill/li:one",
      "links": ["{CLAUDE}/skills/li:one", "{BASE}/lobe2/skills/li:one"],
      "description": "The one skill",
      "install_hooks": [],
      "profiles": ["base"],
      "version": "1.0.0"
    },
    "skill:li:two": {
      "kind": "skill",
      "name": "li:two",
      "bare_name": "two",
      "source": "git.example.test/acme/lib@li",
      "commit": "{COMMIT}",
      "hash": "590704bd1160fbcf",
      "store": "store/skill/li:two",
      "links": ["{CLAUDE}/skills/li:two", "{BASE}/lobe2/skills/li:two"],
      "description": "The two skill",
      "install_hooks": [],
      "profiles": ["more"],
      "version": "1.0.0"
    },
    "tool:li:t": {
      "kind": "tool",
      "name": "li:t",
      "bare_name": "t",
      "source": "git.example.test/acme/lib@li",
      "commit": "{COMMIT}",
      "hash": "cbbfeacb377455ed",
      "store": "store/tool/li:t",
      "links": [],
      "description": null,
      "install_hooks": [],
      "profiles": ["more"],
      "version": "1.0.0"
    }
  }
}"#;

const CONFIG: &str = r#"lobes = ["{CLAUDE}", "{BASE}/lobe2"]
ssh = false
"#;

const MIND_TOML: &str = r#"[source]
release-tags = "v{version}"

[profiles]
base = ["skill:one", "agent:dev"]
more = ["skill:two", "tool:t"]

[[hooks]]
name = "setup"
run = "echo setup"
event = "install"
"#;

fn skill(name: &str, body: &str) -> String {
    format!("---\nname: {name}\ndescription: The {name} skill\n---\n# {name}\n{body}\n")
}

/// The repo the frozen state was recorded from, at `<base>/lib`, tagged v1.0.0.
fn lib(sb: &Sandbox) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let dir = sb.base.join("lib");
    write(&dir.join("mind.toml"), MIND_TOML);
    write(&dir.join("skills/one/SKILL.md"), &skill("one", ""));
    write(&dir.join("skills/two/SKILL.md"), &skill("two", ""));
    write(
        &dir.join("agents/dev.md"),
        "---\nname: dev\ndescription: d\n---\nuse {{ns:one}}\n",
    );
    let run = dir.join("tools/t/run.sh");
    write(&run, "echo x\n");
    std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o755)).unwrap();
    git(&dir, &["-c", "init.defaultBranch=main", "init", "-q"]);
    git(&dir, &["config", "user.email", "t@t"]);
    git(&dir, &["config", "user.name", "t"]);
    release(&dir, "v1.0.0");
    dir
}

fn release(dir: &Path, tag: &str) {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-qm", tag]);
    git(dir, &["tag", tag]);
}

fn run(sb: &Sandbox, args: &[&str]) -> Run {
    let key = format!("url.file://{}/.insteadOf", sb.base.display());
    let r = sb.mind_env(
        args,
        &[
            ("GIT_CONFIG_COUNT", "1"),
            ("GIT_CONFIG_KEY_0", key.as_str()),
            ("GIT_CONFIG_VALUE_0", "https://git.example.test/acme/"),
        ],
    );
    assert!(r.success, "{args:?}: {} {}", r.stdout, r.stderr);
    r
}

/// Every member of `old` is in `new` with the same value; `new` may have more.
fn assert_keeps(old: &serde_json::Value, new: &serde_json::Value, at: &str) {
    match (old, new) {
        (serde_json::Value::Object(old), serde_json::Value::Object(new)) => {
            for (key, value) in old {
                let found = new.get(key).unwrap_or(&serde_json::Value::Null);
                assert_keeps(value, found, &format!("{at}/{key}"));
            }
        }
        (serde_json::Value::Array(old), serde_json::Value::Array(new))
            if old.len() == new.len() =>
        {
            for (n, (old, new)) in old.iter().zip(new).enumerate() {
                assert_keeps(old, new, &format!("{at}/{n}"));
            }
        }
        _ => assert_eq!(old, new, "{at}"),
    }
}

// spec: STO-106 STO-94
#[test]
fn a_home_written_by_0_60_still_works() {
    let sb = Sandbox::new();
    let lib = lib(&sb);
    let mut meld = vec!["meld", LIB, "--namespace", "li", "--pin", "version=^1"];
    meld.extend(["--profile", "base", "--profile", "more", "--yes"]);
    meld.push("--accept-hooks=install");
    run(&sb, &meld);
    let lobe2 = sb.base.join("lobe2");
    run(&sb, &["config", "lobes", "add", lobe2.to_str().unwrap()]);
    let before = run(&sb, &["recall", "--json"]).stdout;

    // This build still writes what 0.60 did, and reads it.
    let head = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(&lib)
        .output()
        .unwrap();
    let commit = String::from_utf8(head.stdout).unwrap();
    let fill = |text: &str| {
        text.replace("{COMMIT}", commit.trim())
            .replace("{CLAUDE}", sb.claude_home.to_str().unwrap())
            .replace("{BASE}", sb.base.to_str().unwrap())
    };
    for (name, frozen) in [("sources.json", SOURCES), ("manifest.json", MANIFEST)] {
        let path = sb.mind_home.join(name);
        let old: serde_json::Value = serde_json::from_str(&fill(frozen)).unwrap();
        let new = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_keeps(&old, &new, name);
        std::fs::write(&path, fill(frozen)).unwrap();
    }
    std::fs::write(sb.mind_home.join("config.toml"), fill(CONFIG)).unwrap();

    assert_eq!(run(&sb, &["recall", "--json"]).stdout, before);
    let r = run(&sb, &["introspect"]);
    assert!(r.stdout.contains("all good"), "{}", r.stdout);
    // The recorded hashes are the ones this build computes.
    let r = run(&sb, &["upgrade", "--no-sync"]);
    assert!(r.stdout.contains("up to date"), "{}", r.stdout);

    write(&lib.join("skills/one/SKILL.md"), &skill("one", "changed"));
    release(&lib, "v1.1.0");
    let r = run(
        &sb,
        &["upgrade", "--yes", "--accept-hooks=install", "--json"],
    );
    let doc = parse_json(&r.stdout);
    assert_eq!(
        doc["installed"],
        serde_json::json!(["skill:li:one"]),
        "{doc}"
    );
    let link = lobe2.join("skills/li:one/SKILL.md");
    assert!(std::fs::read_to_string(link).unwrap().contains("changed"));

    run(&sb, &["unmeld", "lib@li", "--yes"]);
    for lobe in [&sb.claude_home, &lobe2] {
        assert!(!lobe.join("skills/li:one").exists());
        assert!(!lobe.join("agents/dev.md").exists());
    }
}
