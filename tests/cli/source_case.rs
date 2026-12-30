//! Repo names that differ only in letter case: one source (STO-104, STO-105).

use super::*;

const LIB: &str = "https://git.example.test/acme/agents";
const LIB_ID: &str = "git.example.test/acme/agents";
/// The same repo with its owner in another case.
const LIB_OWNER_CASE: &str = "https://git.example.test/Acme/agents";
/// The same repo with its host in another case.
const LIB_HOST_CASE: &str = "https://Git.Example.TEST/acme/agents";

/// Run `mind` with every spelling of the remote leading to `sb`'s base dir.
fn remote_mind(sb: &Sandbox, args: &[&str], envs: &[(&str, &str)]) -> Run {
    let key = format!("url.file://{}/.insteadOf", sb.base.display());
    let mut all = vec![
        ("GIT_CONFIG_COUNT", "3"),
        ("GIT_CONFIG_KEY_0", key.as_str()),
        ("GIT_CONFIG_VALUE_0", "https://git.example.test/acme/"),
        ("GIT_CONFIG_KEY_1", key.as_str()),
        ("GIT_CONFIG_VALUE_1", "https://git.example.test/Acme/"),
        ("GIT_CONFIG_KEY_2", key.as_str()),
        ("GIT_CONFIG_VALUE_2", "https://Git.Example.TEST/acme/"),
    ];
    all.extend_from_slice(envs);
    sb.mind_env(args, &all)
}

fn ok(r: Run) -> Run {
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    r
}

fn source_names(sb: &Sandbox) -> Vec<String> {
    let doc: serde_json::Value = serde_json::from_str(&read_sources_json(sb)).unwrap();
    let sources = doc["sources"].as_array().unwrap();
    sources
        .iter()
        .map(|s| s["name"].as_str().unwrap().to_string())
        .collect()
}

/// The record of the source named `name`.
fn source(sb: &Sandbox, name: &str) -> serde_json::Value {
    let doc = parse_json(&read_sources_json(sb));
    let sources = doc["sources"].as_array().unwrap();
    sources
        .iter()
        .find(|s| s["name"] == name)
        .unwrap_or_else(|| panic!("{name} in {doc}"))
        .clone()
}

/// A local repo `name` in `sb` that holds `file`. Returns its path.
fn local_repo(sb: &Sandbox, name: &str, file: &str, contents: &str) -> String {
    let dir = sb.base.join(name);
    write(&dir.join(file), contents);
    git(&dir, &["-c", "init.defaultBranch=main", "init", "-q"]);
    git(&dir, &["config", "user.email", "t@t"]);
    git(&dir, &["config", "user.name", "t"]);
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-qm", "initial"]);
    dir.to_string_lossy().into_owned()
}

/// A local curator in `sb` whose `mind.toml` lists the lib as `Acme/agents`,
/// with `keys` in the entry.
fn curator(sb: &Sandbox, keys: &str) -> String {
    let toml = format!("[[discover.sources]]\nsource = \"{LIB_OWNER_CASE}\"\n{keys}\n");
    local_repo(sb, "curator", "mind.toml", &toml)
}

// spec: STO-104 STO-105 CLI-12
#[test]
fn a_repo_spelled_in_another_case_is_a_re_meld() {
    let sb = Sandbox::new();
    ok(remote_mind(&sb, &["meld", LIB, "--register-only"], &[]));
    for spec in [LIB_HOST_CASE, LIB_OWNER_CASE] {
        let r = ok(remote_mind(&sb, &["meld", spec, "--yes"], &[]));
        assert!(r.stdout.contains(LIB_ID), "{spec}: {}", r.stdout);
        assert_eq!(source_names(&sb), [LIB_ID], "{spec}");
    }
    // The re-meld installed the items of the source that is registered.
    assert!(sb.claude_home.join("skills/review").exists());
    assert_eq!(
        ok(remote_mind(&sb, &["introspect"], &[])).code,
        Some(0),
        "the clone is still there"
    );
}

// spec: STO-105
#[test]
fn an_item_link_in_another_case_names_the_one_that_is_melded() {
    let sb = Sandbox::new();
    let link = |repo: &str| format!("{repo}/tree/main/skills/review");
    let id = format!("{LIB_ID}#skills/review");
    let melded = ok(remote_mind(&sb, &["meld", &link(LIB), "--yes"], &[]));
    assert!(sb.claude_home.join("skills/review").exists());
    drop(melded);
    let other = link(LIB_OWNER_CASE);
    let preview = ok(remote_mind(&sb, &["learn", &other, "--dry-run"], &[]));
    assert!(!preview.stdout.contains("would meld"), "{}", preview.stdout);
    for verb in ["meld", "learn"] {
        ok(remote_mind(&sb, &["forget", "review", "--yes"], &[]));
        ok(remote_mind(&sb, &[verb, &other, "--yes"], &[]));
        assert_eq!(source_names(&sb), [id.as_str()], "{verb}");
        assert!(sb.claude_home.join("skills/review").exists(), "{verb}");
    }
}

// spec: STO-105 STO-106 -- mind 0.60 kept the letter case of a host.
#[test]
fn a_host_recorded_with_uppercase_letters_is_still_the_same_source() {
    let sb = Sandbox::new();
    ok(remote_mind(&sb, &["meld", LIB, "--register-only"], &[]));
    let old_id = "Git.Example.TEST/acme/agents";
    let state = sb.mind_home.join("sources.json");
    let text = read_sources_json(&sb).replace("git.example.test", "Git.Example.TEST");
    std::fs::write(&state, text).unwrap();
    let clones = sb.mind_home.join("sources");
    std::fs::rename(
        clones.join("git.example.test"),
        clones.join("Git.Example.TEST"),
    )
    .unwrap();

    for spec in [LIB_HOST_CASE, LIB, old_id] {
        let r = ok(remote_mind(&sb, &["meld", spec, "--yes"], &[]));
        assert!(r.stdout.contains(old_id), "{spec}: {}", r.stdout);
        assert_eq!(source_names(&sb), [old_id], "{spec}");
    }
    assert!(sb.claude_home.join("skills/review").exists());
    sb.edit_source();
    let r = ok(remote_mind(&sb, &["upgrade", "--yes", "--json"], &[]));
    let doc = parse_json(&r.stdout);
    assert_eq!(doc["installed"], serde_json::json!(["skill:review"]));
}

// spec: STO-105 CUR-16
#[test]
fn a_curator_that_spells_a_repo_in_another_case_lists_the_melded_one() {
    let sb = Sandbox::new();
    ok(remote_mind(&sb, &["meld", LIB, "--register-only"], &[]));
    let curator = curator(&sb, "install = true");
    ok(remote_mind(&sb, &["meld", &curator, "--yes"], &[]));
    assert_eq!(source_names(&sb).len(), 2, "{:?}", source_names(&sb));
    assert!(
        sb.claude_home.join("skills/review").exists(),
        "the curator's `install` reaches the melded source"
    );

    ok(remote_mind(&sb, &["sync"], &[]));
    assert_eq!(source_names(&sb).len(), 2, "{:?}", source_names(&sb));

    ok(remote_mind(&sb, &["curate", "--adopt", LIB_ID], &[]));
    let r = ok(remote_mind(&sb, &["curate", "--check", "--json"], &[]));
    let doc = parse_json(&r.stdout);
    assert_eq!(doc["changes"], serde_json::json!([]), "{}", r.stdout);
}

// spec: STO-105 DSC-38
#[test]
fn a_curators_own_entry_wins_over_a_nested_one_in_another_case() {
    let sb = Sandbox::new();
    git(&sb.source, &["tag", "v1"]);
    let nested = curator(&sb, "");
    let top = local_repo(
        &sb,
        "top",
        "mind.toml",
        &format!(
            "[[discover.sources]]\nsource = {nested:?}\n\n\
             [[discover.sources]]\nsource = \"{LIB}\"\npin-tag = \"v1\"\n"
        ),
    );
    ok(remote_mind(&sb, &["meld", &top, "--register-only"], &[]));
    assert_eq!(source_names(&sb).len(), 3, "{:?}", source_names(&sb));
    assert_eq!(source(&sb, LIB_ID)["pin"]["value"], "v1");
}

// spec: STO-105 CUR-8
#[test]
fn a_namespace_added_to_an_entry_in_another_case_is_not_a_new_source() {
    let sb = Sandbox::new();
    ok(remote_mind(&sb, &["meld", LIB, "--register-only"], &[]));
    let curator = curator(&sb, "");
    ok(remote_mind(
        &sb,
        &["meld", &curator, "--register-only"],
        &[],
    ));
    ok(remote_mind(&sb, &["curate", "--adopt", LIB_ID], &[]));
    write(
        &Path::new(&curator).join("mind.toml"),
        &format!("[[discover.sources]]\nsource = \"{LIB_OWNER_CASE}\"\nnamespace = \"jk\"\n"),
    );
    let r = ok(remote_mind(&sb, &["curate", "--check", "--json"], &[]));
    let doc = parse_json(&r.stdout);
    let changes: Vec<_> = doc["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c["kind"].as_str(), c["source"].as_str()))
        .collect();
    assert_eq!(changes, [(Some("namespace"), Some(LIB_ID))], "{doc}");
}

// spec: STO-105 MKT-22
#[test]
fn a_marketplace_entry_in_another_case_describes_the_melded_source() {
    let sb = Sandbox::new();
    let id = format!("{LIB_ID}@tools");
    ok(remote_mind(
        &sb,
        &["meld", LIB, "--namespace", "tools", "--register-only"],
        &[],
    ));
    let market = local_repo(
        &sb,
        "market",
        ".claude-plugin/marketplace.json",
        &format!(
            r#"{{"name":"m","plugins":[{{"name":"tools","version":"9.9","source":{{"url":"{LIB_OWNER_CASE}"}}}}]}}"#
        ),
    );
    ok(remote_mind(&sb, &["meld", &market, "--register-only"], &[]));
    ok(remote_mind(&sb, &["curate", "--adopt", &id], &[]));
    sb.edit_source();
    ok(remote_mind(&sb, &["sync"], &[]));
    let source = source(&sb, &id);
    assert_eq!(source["plugin_version"], "9.9", "{source}");
}

// spec: STO-105 HOME-10
#[test]
fn an_entry_in_another_case_keeps_the_home_it_names() {
    let sb = Sandbox::new();
    let (home, extra) = (sb.mind_home.to_string_lossy(), sb.base.join("extra"));
    ok(remote_mind(&sb, &["meld", LIB, "--register-only"], &[]));
    let curator = curator(&sb, &format!("mind-home = {home:?}"));
    write(
        &sb.mind_home.join("config.toml"),
        &format!("mind-homes = [{extra:?}]\n"),
    );
    ok(remote_mind(
        &sb,
        &["meld", &curator, "--register-only"],
        &[],
    ));
    ok(remote_mind(&sb, &["curate", "--adopt", LIB_ID], &[]));
    let extra = extra.to_string_lossy();
    let args = ["meld", &curator, "--home", &extra, "--yes"];
    ok(remote_mind(&sb, &args, &[]));
    assert_eq!(source_names(&sb), [LIB_ID], "only the curator moved");
}

// spec: STO-105 POL-34
#[test]
fn a_policy_that_does_not_allow_the_melded_spelling_says_so() {
    let sb = Sandbox::new();
    git(&sb.source, &["tag", "v1"]);
    ok(remote_mind(
        &sb,
        &["meld", LIB_OWNER_CASE, "--register-only"],
        &[],
    ));
    let melded = "git.example.test/Acme/agents";
    let before = source(&sb, melded);
    let policy = write_policy(
        &sb,
        &format!(
            "[sources]\nlock = true\nallow = [\"git.example.test/acme/*\"]\n\n\
             [[sources.auto-meld]]\nrepo = \"{LIB}\"\ntag = \"v1\"\ninstall = true\n"
        ),
    );
    let env = [("MIND_POLICY_FILE", policy.as_str())];
    let r = remote_mind(&sb, &["sync"], &env);
    assert_eq!(r.code, Some(1), "{} {}", r.stdout, r.stderr);
    assert!(
        r.stderr.contains(&format!("run `mind unmeld '{melded}'`")),
        "{}",
        r.stderr
    );
    assert_eq!(source(&sb, melded)["pin"], before["pin"]);

    // The command it names is the way out.
    ok(remote_mind(&sb, &["unmeld", melded, "--yes"], &env));
    ok(remote_mind(&sb, &["sync"], &env));
    assert_eq!(source_names(&sb), [LIB_ID]);
    assert!(sb.claude_home.join("skills/review").exists());
}

// spec: STO-105 POL-32
#[test]
fn a_policy_that_spells_a_repo_in_another_case_provisions_the_melded_one() {
    let sb = Sandbox::new();
    ok(remote_mind(&sb, &["meld", LIB, "--register-only"], &[]));
    let policy = write_policy(
        &sb,
        &format!("[[sources.auto-meld]]\nrepo = \"{LIB_OWNER_CASE}\"\ninstall = true\n"),
    );
    ok(remote_mind(
        &sb,
        &["sync"],
        &[("MIND_POLICY_FILE", policy.as_str())],
    ));
    assert_eq!(source_names(&sb), [LIB_ID]);
    assert!(sb.claude_home.join("skills/review").exists());
}
