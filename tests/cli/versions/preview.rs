use super::*;

// spec: CLI-153 CLI-263 CLI-305
#[test]
fn upgrade_preview_reports_drift_and_hooks_without_mutating_or_running_them() {
    let sb = Sandbox::new("preview");
    sb.commit("old", "");
    let installed = sb.mind(&["meld", &sb.spec(), "--yes"]);
    assert!(
        installed.success,
        "{} {}",
        installed.stdout, installed.stderr
    );
    let marker = sb.base.join("hook-ran");
    write(
        &sb.source.join("agents/dev.md"),
        &format!(
            "---\nname: dev\ndescription: changed\nupdate: touch {}\n---\n# changed\n",
            marker.display()
        ),
    );
    let registry = std::fs::read(sb.mind_home.join("sources.json")).unwrap();
    let manifest = std::fs::read(sb.mind_home.join("manifest.json")).unwrap();
    let old = sb.installed_agent();
    let r = sb.mind(&["upgrade", "--dry-run", "--json", "--accept-hooks"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    let result: Value = serde_json::from_str(&r.stdout).unwrap();
    assert_eq!(result["target"], "*");
    assert_eq!(result["outcome"], "dry-run");
    assert_eq!(result["upgrades"][0]["key"], "agent:dev");
    assert!(
        result["hooks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["command"].as_str().unwrap_or_default().contains("touch"))
    );
    assert!(!marker.exists());
    assert_eq!(
        registry,
        std::fs::read(sb.mind_home.join("sources.json")).unwrap()
    );
    assert_eq!(
        manifest,
        std::fs::read(sb.mind_home.join("manifest.json")).unwrap()
    );
    assert_eq!(old, sb.installed_agent());
    let filtered = sb.mind(&["upgrade", "skill:no-match", "-n", "--json"]);
    assert!(!filtered.success, "{}", filtered.stdout);
    let result: Value = serde_json::from_str(&filtered.stdout).unwrap();
    assert_eq!(result["error"]["kind"], "upgrade-target-not-found");
    let text = sb.mind(&["upgrade", "--source", &sb.identity(), "-n"]);
    assert!(text.success, "{} {}", text.stdout, text.stderr);
    assert!(text.stdout.contains("current checkouts"), "{}", text.stdout);
    assert!(text.stdout.contains("agent:dev"), "{}", text.stdout);
    let incompatible = sb.mind(&["upgrade", "-n", "--allow-breaking"]);
    assert!(!incompatible.success);
}

// spec: CLI-264
#[test]
fn removal_previews_show_managed_and_unmanaged_items_without_removing_them() {
    let sb = Sandbox::new("removal-preview");
    sb.commit("old", "");
    let r = sb.mind(&["meld", &sb.spec(), "--yes"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    let marker = sb.base.join("removed-hook-ran");
    write(
        &sb.source.join("agents/dev.md"),
        &format!(
            "---\nname: dev\ndescription: old\nuninstall: touch {}\n---\n# dev\n",
            marker.display()
        ),
    );
    let manifest = std::fs::read(sb.mind_home.join("manifest.json")).unwrap();
    let old = sb.installed_agent();
    let r = sb.mind(&[
        "forget",
        "agent:dev",
        "--dry-run",
        "--json",
        "--accept-hooks=uninstall",
    ]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    let value: Value = serde_json::from_str(&r.stdout).unwrap();
    assert_eq!(value["items"][0]["key"], "agent:dev");
    assert_eq!(value["items"][0]["managed"], true);
    assert!(!value["items"][0]["links"].as_array().unwrap().is_empty());
    assert!(
        value["hooks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["command"].as_str().unwrap_or_default().contains("touch"))
    );
    assert!(!marker.exists());
    assert_eq!(old, sb.installed_agent());
    assert_eq!(
        manifest,
        std::fs::read(sb.mind_home.join("manifest.json")).unwrap()
    );
    let unmanaged = sb.claude_home.join("agents/manual.md");
    let manual = "---\nname: manual\n---\n# manual\n";
    write(&unmanaged, manual);
    let unmanaged_items = serde_json::json!([{
        "key": "agent:manual",
        "managed": false,
        "paths": [unmanaged],
    }]);
    let r = sb.mind(&["forget", "agent:manual", "--dry-run", "--json"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    let value: Value = serde_json::from_str(&r.stdout).unwrap();
    assert_eq!(value["target"], "agent:manual", "{value}");
    assert_eq!(value["outcome"], "dry-run", "{value}");
    assert_eq!(value["items"], unmanaged_items, "exact preview: {value}");
    assert_eq!(std::fs::read_to_string(&unmanaged).unwrap(), manual);
    let keys: Vec<&String> = value.as_object().unwrap().keys().collect();
    assert_eq!(
        keys,
        ["schema", "action", "target", "outcome", "items", "hooks"]
    );

    let r = sb.mind(&["forget", "--unmanaged", "--dry-run", "--json"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    let value: Value = serde_json::from_str(&r.stdout).unwrap();
    assert_eq!(value["target"], "*", "{value}");
    assert_eq!(
        value["items"], unmanaged_items,
        "bulk preview must list the unmanaged item: {value}"
    );
    assert_eq!(std::fs::read_to_string(&unmanaged).unwrap(), manual);
    std::fs::remove_file(sb.source.join("agents/dev.md")).unwrap();
    let r = sb.mind(&["prune", "--dry-run", "--json"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    let value: Value = serde_json::from_str(&r.stdout).unwrap();
    assert_eq!(value["items"][0]["key"], "agent:dev");
    let keys: Vec<&String> = value.as_object().unwrap().keys().collect();
    assert_eq!(
        keys,
        [
            "schema",
            "action",
            "target",
            "outcome",
            "items",
            "hooks",
            "catalog_complete",
            "profile"
        ]
    );
    assert!(value["profile"].is_null());
    assert_eq!(old, sb.installed_agent());
    assert_eq!(
        manifest,
        std::fs::read(sb.mind_home.join("manifest.json")).unwrap()
    );
}

// spec: CLI-264
#[test]
fn profile_and_unmeld_previews_keep_state_and_report_the_selected_plan() {
    let sb = Sandbox::new("profile-preview");
    sb.commit("old", "[profiles]\ndefault = [\"agent:dev\"]\n");
    let r = sb.mind(&["meld", &sb.spec(), "--yes"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    let registry = std::fs::read(sb.mind_home.join("sources.json")).unwrap();
    let manifest = std::fs::read(sb.mind_home.join("manifest.json")).unwrap();
    let old = sb.installed_agent();
    let r = sb.mind(&[
        "forget",
        &sb.identity(),
        "--profile",
        "default",
        "-n",
        "--json",
    ]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    let result: Value = serde_json::from_str(&r.stdout).unwrap();
    assert_eq!(result["target"], sb.identity());
    assert_eq!(result["outcome"], "dry-run");
    assert_eq!(result["profile"]["name"], "default");
    assert_eq!(result["profile"]["enabled"], true);
    assert_eq!(result["items"][0]["key"], "agent:dev");
    let marker = sb.base.join("unmeld-hook-ran");
    let command = format!("touch {}", marker.display());
    let r = sb.mind(&[
        "unmeld",
        &sb.identity(),
        "--uninstall-hook",
        &command,
        "--accept-hooks",
        "-n",
        "--json",
    ]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    let result: Value = serde_json::from_str(&r.stdout).unwrap();
    assert_eq!(result["sources"][0]["items"][0]["key"], "agent:dev");
    assert!(
        result["hooks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["command"] == command)
    );
    assert!(!marker.exists());
    let r = sb.mind(&["unmeld", &sb.identity(), "--keep-items", "-n", "--json"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    let result: Value = serde_json::from_str(&r.stdout).unwrap();
    assert!(result["sources"][0]["items"].as_array().unwrap().is_empty());
    assert_eq!(
        registry,
        std::fs::read(sb.mind_home.join("sources.json")).unwrap()
    );
    assert_eq!(
        manifest,
        std::fs::read(sb.mind_home.join("manifest.json")).unwrap()
    );
    assert_eq!(old, sb.installed_agent());
}

#[test]
fn an_explicit_pin_or_directive_replaces_the_default() {
    // spec: VER-50 DSC-41
    let (sb, [a, _b, _c]) = released("ver-default-override", RELEASE_TAGS);
    let r = sb.mind(&["meld", &sb.remote_spec(), "--pin", "tag=v1.0.0", "--yes"]);
    assert!(r.success, "meld: {}", r.stderr);
    let (pin, commit) = sb.remote_pin();
    assert_eq!(pin["kind"], "tag", "{pin}");
    assert_eq!(commit, a);

    let tip = "[source]\nrelease-tags = \"v{version}\"\npin-tag = \"v1.0.0\"\n";
    let (sb, [a, _b, _c]) = released("ver-default-directive", tip);
    let r = sb.mind(&["meld", &sb.remote_spec(), "--yes"]);
    assert!(r.success, "meld: {}", r.stderr);
    let (pin, commit) = sb.remote_pin();
    assert_eq!(pin["kind"], "tag", "{pin}");
    assert_eq!(commit, a);
}
