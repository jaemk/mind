//! Random walks over repo edits and `mind` commands. Whatever a command did, or
//! failed to do, the manifest, the store, and the links have to agree after it.
//!
//! `MIND_TEST_WALKS=100..150 cargo test --test cli walk::` walks other seeds.
//! A failure prints its seed and the last commands.

use super::*;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

const NAMES: [&str; 5] = ["review", "test", "do", "ship", "a b"];
const REPOS: [&str; 3] = ["one", "two", "three"];
/// Rewritten to the walk's own directory, so a source can be a remote one.
const REMOTE: &str = "https://git.test/x/";
const STEPS: usize = 60;

/// A small generator of its own (xorshift), so a seed means the same walk
/// everywhere.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as usize % n
    }
    fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }
    fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
        from[self.below(from.len())]
    }
}

struct Walk {
    seed: u64,
    rng: Rng,
    base: PathBuf,
    log: Vec<String>,
}

impl Drop for Walk {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

impl Walk {
    fn new(seed: u64) -> Walk {
        let base = common::fixture_dir("walk");
        for dir in ["home", "claude", "lobe2"] {
            std::fs::create_dir_all(base.join(dir)).unwrap();
        }
        let mut walk = Walk {
            seed,
            rng: Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1),
            base: base.canonicalize().unwrap(),
            log: Vec::new(),
        };
        for repo in ["one", "two", "three", "curator", "mine"] {
            let dir = walk.repo(repo);
            std::fs::create_dir_all(&dir).unwrap();
            git(&dir, &["-c", "init.defaultBranch=main", "init", "-q"]);
            git(&dir, &["config", "user.email", "t@t"]);
            git(&dir, &["config", "user.name", "t"]);
            if REPOS.contains(&repo) {
                for _ in 0..4 {
                    walk.edit(repo);
                }
            }
            walk.commit(repo);
        }
        walk.curate();
        walk
    }

    fn fail(&self, why: impl std::fmt::Display) -> ! {
        let last = self.log.len().saturating_sub(16);
        panic!(
            "seed {}: {why}\n{}",
            self.seed,
            self.log[last..]
                .join("\n")
                .replace(&self.base.display().to_string(), "<base>")
        );
    }

    fn repo(&self, name: &str) -> PathBuf {
        self.base.join("repos").join(name)
    }

    fn commit(&self, repo: &str) {
        git(&self.repo(repo), &["add", "-A"]);
        git(&self.repo(repo), &["commit", "-qm", "x", "--allow-empty"]);
    }

    fn file(&self, repo: &str, kind: &str, name: &str) -> PathBuf {
        self.repo(repo).join(match kind {
            "skill" => format!("skills/{name}/SKILL.md"),
            "workflow" => format!("workflows/{name}.js"),
            "tool" => format!("tools/{name}/run.sh"),
            "resource" => format!("resources/{name}.txt"),
            _ => format!("{kind}s/{name}.md"),
        })
    }

    /// Change one thing in a source repo.
    fn edit(&mut self, repo: &str) {
        const KINDS: [&str; 8] = [
            "skill", "skill", "agent", "rule", "command", "workflow", "tool", "resource",
        ];
        let (kind, name) = (self.rng.pick(&KINDS), self.rng.pick(&NAMES));
        let file = self.file(repo, kind, name);
        match self.rng.below(12) {
            0..6 => {
                let mut references = vec![String::new()];
                for (kind, token) in [
                    ("skill", "ns:"),
                    ("tool", "tools:"),
                    ("resource", "resources:"),
                ] {
                    let suffix = if kind == "resource" { ".txt" } else { "" };
                    for name in NAMES {
                        if self.file(repo, kind, name).exists() {
                            references.push(format!("{{{{{token}{name}{suffix}}}}}"));
                        }
                    }
                }
                let reference = &references[self.rng.below(references.len())];
                let body = format!("{}\n{reference}\n", self.rng.below(1 << 30));
                let hook = self.rng.pick(&[
                    "",
                    "",
                    "",
                    "install: echo hi\n",
                    "uninstall: echo bye\n",
                    "install: 'false'\n",
                ]);
                let text = match kind {
                    "workflow" => format!(
                        "export const meta = {{ name: '{name}', description: 'w' }}\n// {body}"
                    ),
                    "tool" | "resource" => format!("#!/bin/sh\n# {body}"),
                    _ => format!("---\nname: {name}\ndescription: The {name}\n{hook}---\n{body}"),
                };
                write(&file, &text);
            }
            6..8 => {
                let whole = if matches!(kind, "skill" | "tool") {
                    file.parent().unwrap()
                } else {
                    &file
                };
                let _ = std::fs::remove_dir_all(whole);
                let _ = std::fs::remove_file(whole);
            }
            8 => {
                let other = self.rng.pick(&NAMES);
                let to = self.file(repo, kind, other);
                if file.exists() && !to.exists() {
                    std::fs::create_dir_all(to.parent().unwrap()).unwrap();
                    std::fs::rename(&file, &to).unwrap();
                }
            }
            9 => {
                self.commit(repo);
                let tag = format!("v1.{}.0", self.rng.below(10));
                git(&self.repo(repo), &["tag", "-f", &tag]);
            }
            _ => {
                let mut toml = "[source]\n".to_string();
                if self.rng.chance(40) {
                    let namespace = self.rng.pick(&["jk", "zz", "x-1"]);
                    toml += &format!("namespace = \"{namespace}\"\n");
                }
                if self.rng.chance(30) {
                    toml += "prune = true\n";
                }
                if self.rng.chance(30) {
                    let default = self.rng.pick(&["skill:*", "agent:*", "*"]);
                    toml +=
                        &format!("[profiles]\nbase = [\"skill:*\"]\ndefault = [\"{default}\"]\n");
                }
                if self.rng.chance(30) {
                    let run = self.rng.pick(&["true", "echo x", "false"]);
                    let event = self.rng.pick(&["install", "update", "uninstall", "items"]);
                    toml += &format!("[[hooks]]\nrun = \"{run}\"\nevent = \"{event}\"\n");
                }
                write(&self.repo(repo).join("mind.toml"), &toml);
            }
        }
    }

    /// Write and commit what the curator lists.
    fn curate(&mut self) {
        let mut toml = String::new();
        for repo in REPOS {
            if self.rng.chance(60) {
                let source = self.spec(repo);
                toml += &format!("[[discover.sources]]\nsource = \"{source}\"\n");
                if self.rng.chance(60) {
                    toml += "install = true\n";
                }
                if self.rng.chance(30) {
                    let namespace = self.rng.pick(&["jk", "cu"]);
                    toml += &format!("namespace = \"{namespace}\"\n");
                }
            }
        }
        write(&self.repo("curator").join("mind.toml"), &toml);
        self.commit("curator");
    }

    fn spec(&mut self, repo: &str) -> String {
        if self.rng.chance(67) {
            format!("{REMOTE}{repo}")
        } else {
            self.repo(repo).display().to_string()
        }
    }

    fn run(&mut self, args: &[String]) -> (i32, Value) {
        let base = &self.base;
        let out = Command::new(env!("CARGO_BIN_EXE_mind"))
            .args(args)
            .current_dir(base.join("home"))
            .env("HOME", base.join("home"))
            .env("MIND_DETECT_HOME", base.join("home"))
            .env("MIND_HOME", base.join("mind"))
            .env("CLAUDE_HOME", base.join("claude"))
            .env("GIT_ALLOW_PROTOCOL", "file")
            .env("GIT_CONFIG_COUNT", "1")
            .env(
                "GIT_CONFIG_KEY_0",
                format!("url.file://{}/repos/.insteadOf", base.display()),
            )
            .env("GIT_CONFIG_VALUE_0", REMOTE)
            .stdin(Stdio::null())
            .output()
            .expect("run mind");
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        let code = out.status.code().unwrap_or(-1);
        // The two reads of every check are of interest only when they fail.
        let read = code == 0 && matches!(&*args[0], "introspect" | "recall");
        let output = if read {
            ""
        } else {
            &*format!("{stdout}{stderr}")
        };
        self.log
            .push(format!("$ mind {} ({code})\n{output}", args.join(" ")));
        // A usage error would be the walk's own.
        if !matches!(code, 0 | 1 | 3 | 4) || stderr.contains("panicked") {
            self.fail("unexpected exit");
        }
        if !args.iter().any(|a| a == "--json") {
            return (code, Value::Null);
        }
        match serde_json::from_str::<Value>(&stdout) {
            Ok(doc) if doc.get("error").is_some() == (code != 0) => (code, doc),
            Ok(_) => self.fail("the exit code and the document disagree"),
            Err(e) => self.fail(format!("stdout is not one JSON document: {e}")),
        }
    }

    fn state(&self, file: &str) -> Value {
        std::fs::read_to_string(self.base.join("mind").join(file))
            .map(|text| serde_json::from_str(&text).unwrap())
            .unwrap_or_default()
    }

    fn items(&self) -> BTreeMap<String, Value> {
        let manifest = self.state("manifest.json");
        let items = manifest["items"].as_object().cloned();
        items.unwrap_or_default().into_iter().collect()
    }

    fn sources(&self) -> Vec<String> {
        let registry = self.state("sources.json");
        let sources = registry["sources"].as_array().cloned().unwrap_or_default();
        sources
            .iter()
            .map(|s| s["name"].as_str().unwrap().to_string())
            .collect()
    }

    /// The files a dry run may not touch.
    fn files(&self) -> BTreeMap<PathBuf, String> {
        let mind = self.base.join("mind");
        let mut files = tree(&mind.join("store"));
        files.extend(tree(&self.base.join("claude")));
        files.extend(tree(&self.base.join("lobe2")));
        for state in ["manifest.json", "sources.json", "config.toml"] {
            if let Ok(text) = std::fs::read_to_string(mind.join(state)) {
                files.insert(mind.join(state), text);
            }
        }
        files
    }

    fn check(&mut self) {
        let mind = self.base.join("mind");
        let items = self.items();
        let mut stores = BTreeSet::new();
        let mut links = BTreeSet::new();
        for (key, item) in &items {
            let store = mind.join(item["store"].as_str().unwrap());
            if !store.exists() {
                self.fail(format!("{key}: its store copy is gone"));
            }
            for link in item["links"].as_array().unwrap() {
                let link = PathBuf::from(link.as_str().unwrap());
                if std::fs::read_link(&link).ok().as_ref() != Some(&store) {
                    self.fail(format!("{key}: {} is not its link", link.display()));
                }
                if !links.insert(link) {
                    self.fail(format!("{key}: another item records its link"));
                }
            }
            stores.insert(store);
        }
        for kind in std::fs::read_dir(mind.join("store")).into_iter().flatten() {
            for copy in std::fs::read_dir(kind.unwrap().path()).unwrap() {
                let copy = copy.unwrap().path();
                if !stores.contains(&copy) {
                    self.fail(format!("{} belongs to no item", copy.display()));
                }
            }
        }
        for lobe in ["claude", "lobe2"] {
            for (path, text) in tree(&self.base.join(lobe)) {
                if text.starts_with("-> ") && !links.contains(&path) {
                    self.fail(format!("{} is recorded by no item", path.display()));
                }
            }
        }
        if mind.join(".tx-journal.json").exists() {
            self.fail("a journal is left");
        }
        let left = tree(&mind.join(".tmp"));
        if let Some(path) = left.iter().find(|(_, t)| *t != "directory") {
            self.fail(format!("left behind: {path:?}"));
        }
        let (_, doc) = self.run(&args("introspect --json"));
        let issues = doc["issues"].as_array().unwrap();
        let kinds = [
            "missing-link",
            "missing-store",
            "replaced-link",
            "leftover-link",
        ];
        if let Some(issue) = issues
            .iter()
            .find(|i| kinds.iter().any(|k| i["kind"] == *k))
        {
            self.fail(issue);
        }
        let (_, doc) = self.run(&args("recall --json"));
        let shown: BTreeSet<&str> = doc["items"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|source| source["items"].as_array().unwrap())
            .filter(|item| item["installed"] == true)
            .map(|item| {
                item["installed_as"]
                    .as_str()
                    .unwrap_or(item["key"].as_str().unwrap())
            })
            .collect();
        if !shown.iter().copied().eq(items.keys().map(String::as_str)) {
            self.fail(format!("recall shows {shown:?}"));
        }
    }

    fn command(&mut self) -> Vec<String> {
        let source = {
            let mut names = self.sources();
            names.push("one".to_string());
            names.swap_remove(self.rng.below(names.len()))
        };
        let item = {
            let mut keys: Vec<String> = self.items().into_keys().collect();
            keys.extend(["skill:review", "agent:*", "do"].map(String::from));
            keys.swap_remove(self.rng.below(keys.len()))
        };
        let hooks = self.rng.pick(&["", " --accept-hooks", " --accept-hooks"]);
        let (command, operand) = match self.rng.below(37) {
            0..8 => {
                let repo = self.rng.pick(&REPOS);
                let how = self.rng.pick(&[
                    "--yes",
                    "--yes",
                    "--register-only",
                    "--yes --namespace me",
                    "--yes --namespace jk",
                    "--yes --learn skill:*",
                    "--yes --pin branch=main",
                    "--yes --pin version=^1",
                ]);
                (format!("meld @ {how}{hooks}"), self.spec(repo))
            }
            8..10 => (format!("meld @ --yes{hooks}"), format!("{REMOTE}curator")),
            10..12 => {
                let keep = self.rng.pick(&["", "", " --keep-items"]);
                (format!("unmeld @ --yes{keep}{hooks}"), source)
            }
            12..18 => (format!("learn @ --yes{hooks}"), item),
            18..22 => (format!("forget @ --yes{hooks}"), item),
            22 => (format!("prune --yes{hooks}"), String::new()),
            23 => ("sync".to_string(), String::new()),
            24 => (format!("sync --upgrade --yes{hooks}"), String::new()),
            25..31 => {
                let how = self
                    .rng
                    .pick(&["", "", " --skip-new", " --ignore-new", " --no-sync"]);
                (format!("upgrade --yes{how}{hooks}"), String::new())
            }
            31..34 => {
                let prune = self.rng.pick(&["", " --prune"]);
                (format!("curate --yes{prune}{hooks}"), String::new())
            }
            34 => ("introspect --fix".to_string(), String::new()),
            35 => {
                let verb = self.rng.pick(&["add", "remove"]);
                let lobe = self.base.join("lobe2").display().to_string();
                (format!("config lobes {verb} @"), lobe)
            }
            _ => {
                let name = format!("mine-{}", self.rng.below(4));
                write(
                    &self.base.join("claude/skills").join(&name).join("SKILL.md"),
                    &format!("---\nname: {name}\ndescription: d\n---\n"),
                );
                let to = self.repo("mine").display().to_string();
                (format!("absorb {name} --yes --to @"), to)
            }
        };
        args(&command)
            .into_iter()
            .map(|arg| if arg == "@" { operand.clone() } else { arg })
            .collect()
    }

    fn step(&mut self) {
        if self.rng.chance(35) {
            let repo = self.rng.pick(&["one", "two", "three", "curator"]);
            if repo == "curator" {
                self.curate();
            } else {
                for _ in 0..=self.rng.below(3) {
                    self.edit(repo);
                }
                // A melded directory may have uncommitted changes.
                if self.rng.chance(90) {
                    self.commit(repo);
                }
            }
            self.log.push(format!("(edit {repo})"));
            return;
        }
        let mut command = self.command();
        let verb = command[0].clone();
        if matches!(&*verb, "learn" | "forget" | "prune" | "unmeld" | "upgrade")
            && self.rng.chance(50)
        {
            let before = self.files();
            let mut dry = command.clone();
            dry.retain(|arg| arg != "--yes");
            dry.extend(args("--dry-run --json"));
            self.run(&dry);
            if self.files() != before {
                self.fail("a dry run changed something");
            }
        }
        if self.rng.chance(60) {
            command.push("--json".to_string());
        }
        let (code, _) = self.run(&command);
        self.check();
        if verb == "upgrade" && code == 0 {
            command.retain(|arg| arg != "--json");
            command.push("--json".to_string());
            let (code, doc) = self.run(&command);
            let settled = ["up-to-date", "incomplete"]
                .iter()
                .any(|o| doc["outcome"] == *o);
            if code == 0 && !settled {
                self.fail("a second upgrade does more");
            }
            self.check();
        }
    }

    /// Everything can be taken out again.
    fn finish(&mut self) {
        while let Some(source) = self.sources().into_iter().next() {
            let (code, _) = self.run(&["unmeld".into(), source, "--yes".into()]);
            if code != 0 {
                self.fail("unmeld fails");
            }
            self.check();
        }
        self.run(&args("prune --yes"));
        self.check();
        if !self.items().is_empty() {
            self.fail("items are left");
        }
    }
}

fn args(line: &str) -> Vec<String> {
    line.split_whitespace().map(String::from).collect()
}

fn walk(seed: u64) {
    let mut walk = Walk::new(seed);
    for _ in 0..STEPS {
        walk.step();
    }
    walk.finish();
}

// spec: LIFE-5 LIFE-20 LIFE-48 LIFE-59 LIFE-77 CLI-217
#[test]
fn the_state_agrees_after_every_command() {
    let chosen = std::env::var("MIND_TEST_WALKS").unwrap_or("1..5".to_string());
    let (from, to) = chosen.split_once("..").expect("MIND_TEST_WALKS=FROM..TO");
    let seeds = std::sync::Mutex::new(from.parse().unwrap()..to.parse().unwrap());
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                loop {
                    let next = seeds.lock().unwrap().next();
                    let Some(seed) = next else { break };
                    walk(seed);
                }
            });
        }
    });
}
