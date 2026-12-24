//! Pure helpers for `init-source` scaffolding (INIT-10, INIT-11, INIT-12).
//!
//! Three public functions cover the three new behaviors; no filesystem I/O here.

// The same scaffold text written by INIT-3; kept here so `patch_source_meta`
// can start from it when no mind.toml exists yet. `{version}` is filled in by
// [`scaffold`] with the running release (INIT-13).
const SCAFFOLD: &str = concat!(
    "[source]\n",
    "description = \"\"   # what this source offers\n",
    "min-mind-version = \"{version}\"   # older mind versions warn before melding\n",
    "# namespace = \"prefix\"   # namespace items as prefix:<name>\n",
    "\n",
    "# Declare hooks that run when a consumer melds, upgrades, or unmelds this\n",
    "# source. Remove the leading `# ` to enable a hook.\n",
    "#\n",
    "# An install hook re-runs whenever the source advances, so write it to be\n",
    "# idempotent (safe to run again on a host it already set up). If a step\n",
    "# cannot be made idempotent, declare an update hook: it runs at upgrade\n",
    "# INSTEAD of the install hooks.\n",
    "#\n",
    "# [[hooks]]\n",
    "# run = \"make install\"         # shell command to run\n",
    "# name = \"Build\"               # optional label shown in the prompt\n",
    "# event = \"install\"             # \"install\" (default), \"update\", \"uninstall\", or \"items\"\n",
    "# optional = false              # false = required (default). optional only lets the\n",
    "#                               # user decline running it; a failure always aborts.\n",
    "#\n",
    "# [[hooks]]\n",
    "# run = \"make upgrade\"          # runs at upgrade in place of the install hooks\n",
    "# name = \"Upgrade\"\n",
    "# event = \"update\"\n",
    "#\n",
    "# [[hooks]]\n",
    "# run = \"make clean\"            # cleanup hook run at unmeld time\n",
    "# name = \"Cleanup\"\n",
    "# event = \"uninstall\"\n",
    "# optional = true               # the user may decline this step (its failure still aborts)\n",
    "#\n",
    "# [[hooks]]\n",
    "# run = \"make registry\"         # runs once per command that changes the installed items\n",
    "# name = \"Registry\"\n",
    "# event = \"items\"               # $MIND_ITEMS_FILE holds the full installed set: make the\n",
    "#                               # host match it, so a re-run with the same set changes nothing\n",
);

/// INIT-3 / INIT-13: the scaffold `init-source` writes for a new `mind.toml`,
/// with `min-mind-version` set to the running release.
pub(crate) fn scaffold() -> String {
    SCAFFOLD.replace(
        "{version}",
        crate::discovery::mindfile::running_release_version(),
    )
}

/// INIT-11: resolve the effective plugin name from the three-level priority.
///
/// `namespace_flag` (highest) > `mindfile_prefix` > `dir_basename`.
pub fn plugin_name(
    dir_basename: &str,
    mindfile_prefix: Option<&str>,
    namespace_flag: Option<&str>,
) -> String {
    if let Some(ns) = namespace_flag {
        return ns.to_string();
    }
    if let Some(p) = mindfile_prefix {
        return p.to_string();
    }
    dir_basename.to_string()
}

/// INIT-10: produce the `.claude-plugin/marketplace.json` content.
///
/// When `skills` is `None` the `"skills"` key is omitted entirely.
/// When `skills` is `Some(&[])` the key is present with an empty array.
pub fn render_marketplace_json(name: &str, description: &str, skills: Option<&[String]>) -> String {
    let mut plugin = serde_json::Map::new();
    plugin.insert("name".into(), serde_json::Value::String(name.to_string()));
    plugin.insert("source".into(), serde_json::Value::String(".".to_string()));
    plugin.insert(
        "description".into(),
        serde_json::Value::String(description.to_string()),
    );
    if let Some(paths) = skills {
        plugin.insert(
            "skills".into(),
            serde_json::Value::Array(
                paths
                    .iter()
                    .map(|p| serde_json::Value::String(p.clone()))
                    .collect(),
            ),
        );
    }

    let manifest = serde_json::json!({
        "name": name,
        "plugins": [serde_json::Value::Object(plugin)],
    });

    let mut out =
        serde_json::to_string_pretty(&manifest).expect("JSON serialization is infallible");
    out.push('\n');
    out
}

/// INIT-12: set the requested keys in the `[source]` table of a `mind.toml`,
/// keeping everything else as written, comments included.
///
/// When `existing_content` is `None`, starts from the built-in scaffold.
pub fn patch_source_meta(
    existing_content: Option<&str>,
    flat_skills: bool,
    namespace: Option<&str>,
) -> Result<String, String> {
    let mut result = existing_content.map_or_else(scaffold, str::to_string);
    if flat_skills {
        result = set_key(&result, "flat-skills", true.into())?;
    }
    if let Some(ns) = namespace {
        // spec: INIT-11
        result = set_key(&result, "namespace", ns.into())?;
    }
    Ok(result)
}

/// The default release-tag template `init-source` declares (VER-131).
pub const RELEASE_TAGS: &str = "v{version}";

/// VER-131: declare `release-tags = "v{version}"` in a generated `mind.toml`.
pub fn with_release_tags(content: &str) -> Result<String, String> {
    set_key(content, "release-tags", RELEASE_TAGS.into())
}

/// Set `key` in the `[source]` table, in whatever form the file has it, adding
/// the table when there is none. The error is a message for the caller to wrap.
fn set_key(content: &str, key: &str, value: toml_edit::Value) -> Result<String, String> {
    let mut doc: toml_edit::DocumentMut = content
        .parse()
        .map_err(|e: toml_edit::TomlError| e.to_string())?;
    let source = doc.entry("source").or_insert_with(toml_edit::table);
    if !crate::config::edit::set(source, key, value) {
        return Err("`source` is not a table".to_string());
    }
    let mut out = doc.to_string();
    if !out.ends_with('\n') {
        out.push('\n');
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
