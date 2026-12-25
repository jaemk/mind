use super::*;

// ---------------------------------------------------------------------------
// meld --add-root: compose extra convention roots with the authoritative
// discovery layer (DSC-84..86, MKT-17, STO-55, CLI-197)
// ---------------------------------------------------------------------------

#[test]
fn re_pin_to_older_sha_then_upgrade_installs_older_content() {
    // spec: CLI-209 -- a re-meld with --pin re-pins (and re-checks out) the source.
    // spec: LIFE-11 -- an item is pending on ANY content change, so applying the
    // older content is an ordinary upgrade. Together these are the documented
    // downgrade/rollback recipe (docs/src/troubleshooting.md).
    let (sb, sha_v1, sha_v2) = make_pinnable_repo("downgrade");
    let spec = sb.source_spec();

    // Meld pinned at v2 and install the agent: the store holds "dev v2".
    assert!(
        sb.mind(&["meld", &spec, "--pin", &sha_v2, "--register-only"])
            .success,
        "meld --pin v2 must succeed"
    );
    assert!(sb.mind(&["learn", "dev"]).success, "learn dev failed");
    let link = sb.claude_home.join("agents/dev.md");
    let at_v2 = std::fs::read_to_string(&link).expect("installed agent");
    assert!(
        at_v2.contains("dev v2"),
        "the installed agent must start at v2: {at_v2}"
    );
    let store_path = sb.mind_home.join("store/agent/dev");
    let store_at_v2 = std::fs::read_to_string(&store_path).expect("store copy at v2");
    assert!(store_at_v2.contains("dev v2"), "{store_at_v2}");
    let manifest_v2: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(sb.mind_home.join("manifest.json")).unwrap())
            .unwrap();
    let hash_v2 = manifest_v2["items"]["agent:dev"]["hash"].clone();
    assert!(hash_v2.is_string(), "sanity: hash recorded at v2");

    // Downgrade: re-pin to the older commit, then upgrade applies the older
    // content (LIFE-11 pends on the hash change back to v1).
    assert!(
        sb.mind(&["meld", &spec, "--pin", &sha_v1, "--register-only"])
            .success,
        "re-pin to v1 must succeed"
    );
    let up = sb.mind(&["upgrade", "dev", "--yes"]);
    assert!(up.success, "downgrade upgrade failed: {}", up.stderr);

    let at_v1 = std::fs::read_to_string(&link).expect("installed agent after downgrade");
    assert!(
        at_v1.contains("dev v1"),
        "the agent must be rolled back to v1: {at_v1}"
    );
    assert!(
        !at_v1.contains("dev v2"),
        "the v2 content must be gone after the downgrade: {at_v1}"
    );

    // The recipe must update the STORE copy and the manifest's recorded hash,
    // not just the lobe symlink target (a link-only downgrade would leave a
    // stale store copy and hash behind, which `recall`/`introspect` would then
    // misreport as drift).
    let store_at_v1 = std::fs::read_to_string(&store_path).expect("store copy after downgrade");
    assert!(
        store_at_v1.contains("dev v1") && !store_at_v1.contains("dev v2"),
        "the store copy must roll back to v1, not just the link: {store_at_v1}"
    );
    let manifest_v1: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(sb.mind_home.join("manifest.json")).unwrap())
            .unwrap();
    let hash_v1 = manifest_v1["items"]["agent:dev"]["hash"].clone();
    assert_ne!(
        hash_v1, hash_v2,
        "the manifest's recorded hash must advance to the v1 content's hash, \
         not stay pinned at v2's: {manifest_v1:#}"
    );
}

// ---------------------------------------------------------------------------
// forget --dropped (CLI-245)
// ---------------------------------------------------------------------------
