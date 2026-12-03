//! Pure helpers for `init-source` scaffolding (INIT-10, INIT-11, INIT-12).
//!
//! Three public functions cover the three new behaviors; no filesystem I/O here.

// The same scaffold text written by INIT-3; kept here so `patch_source_meta`
// can start from it when no mind.toml exists yet. `{version}` is filled in by
// [`scaffold`] with the running release (INIT-13).
// The `[source]` table accepts both `namespace` and `prefix` (DSC-82 alias).
// On write, `namespace` is the canonical key (DSC-82); any active `prefix =`
// line is stripped so a patched file never carries both keys.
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

/// INIT-12: text-patch the `[source]` section of a `mind.toml`.
///
/// When `existing_content` is `None`, starts from the built-in scaffold.
/// Each requested key is inserted after the `[source]` header if absent, or
/// the existing active line is replaced in place. Comments are preserved.
pub fn patch_source_meta(
    existing_content: Option<&str>,
    flat_skills: bool,
    namespace: Option<&str>,
) -> String {
    let mut result = existing_content.map_or_else(scaffold, str::to_string);

    if flat_skills {
        result = set_key(&result, "flat-skills", "true");
    }
    if let Some(ns) = namespace {
        let value = toml_string(ns);
        // spec: INIT-11 / DSC-82 -- write `namespace =` as the active key.
        // `set_key("namespace", ...)` replaces any existing `namespace =` line
        // or inserts a new one after the `[source]` header.
        result = set_key(&result, "namespace", &value);
        // spec: DSC-82 -- strip any active `prefix =` line that may remain
        // (the deprecated alias key). This prevents a file from ending up with
        // both `namespace =` and `prefix =`.
        // Only `[source]` is touched: a nested entry's keys are its own. A
        // removed key's value may run on over more lines (a multi-line
        // string); those go with it.
        let mut in_source = false;
        let mut dropping = false;
        result = code_lines(&result)
            .into_iter()
            .filter(|&(l, code)| {
                if !code {
                    return !dropping;
                }
                if let Some(header) = table_header(l) {
                    in_source = is_source_header(header);
                }
                dropping = in_source && is_active_key(l, "prefix");
                !dropping
            })
            .map(|(l, _)| l)
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
    }

    result
}

/// The default release-tag template `init-source` declares (VER-131).
pub const RELEASE_TAGS: &str = "v{version}";

/// VER-131: declare `release-tags = "v{version}"` in a generated `mind.toml`.
pub fn with_release_tags(content: &str) -> String {
    set_key(content, "release-tags", &toml_string(RELEASE_TAGS))
}

/// Split `content` into lines, each paired with whether it starts outside a
/// multi-line string (`"""` or `'''`). Only such a line can open a table or
/// assign a key: a `[source]` or `prefix = ...` line inside a string value is
/// part of that value.
fn code_lines(content: &str) -> Vec<(&str, bool)> {
    #[derive(Clone, Copy, PartialEq)]
    enum In {
        Code,
        Basic,
        Literal,
    }
    // The end of a run of `q` quotes at `i`, at most `max` long.
    fn quote_run(b: &[u8], i: usize, q: u8, max: usize) -> usize {
        let mut j = i;
        while j < b.len() && b[j] == q && j - i < max {
            j += 1;
        }
        j
    }
    let mut state = In::Code;
    let mut out = Vec::new();
    for line in content.lines() {
        out.push((line, state == In::Code));
        let b = line.as_bytes();
        let mut i = 0;
        while i < b.len() {
            match state {
                In::Code => match b[i] {
                    b'#' => break,
                    q @ (b'"' | b'\'') => {
                        if quote_run(b, i, q, 3) - i == 3 {
                            state = if q == b'"' { In::Basic } else { In::Literal };
                            i += 3;
                            continue;
                        }
                        // A one-line string: skip to its closing quote.
                        i += 1;
                        while i < b.len() && b[i] != q {
                            i += if q == b'"' && b[i] == b'\\' { 2 } else { 1 };
                        }
                        i += 1;
                    }
                    _ => i += 1,
                },
                In::Basic | In::Literal => {
                    let q = if state == In::Basic { b'"' } else { b'\'' };
                    if q == b'"' && b[i] == b'\\' {
                        i += 2;
                    } else if b[i] == q && quote_run(b, i, q, 3) - i == 3 {
                        // The closer may follow up to two quotes of content.
                        i = quote_run(b, i, q, 5);
                        state = In::Code;
                    } else {
                        i += 1;
                    }
                }
            }
        }
    }
    out
}

/// The table header a line opens (`[source]`, `[[discover.sources]]`), with
/// any trailing comment dropped; `None` for any other line.
fn table_header(line: &str) -> Option<&str> {
    let t = line.trim();
    t.starts_with('[')
        .then(|| t.split_once('#').map_or(t, |(h, _)| h).trim_end())
}

/// Whether a [`table_header`] opens the `[source]` table, in any spelling TOML
/// allows for it: `[source]`, `[ source ]`, `["source"]`, `['source']`.
/// Missing one would append a second `[source]` table, which TOML rejects.
fn is_source_header(header: &str) -> bool {
    header
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .filter(|h| !h.starts_with('['))
        .is_some_and(|h| matches!(h.trim(), "source" | "\"source\"" | "'source'"))
}

/// Whether `line` is an active (uncommented) `<key> = ...` assignment.
fn is_active_key(line: &str, key: &str) -> bool {
    line.trim_start()
        .strip_prefix(key)
        .is_some_and(|rest| rest.trim_start().starts_with('='))
}

/// Replace the active `<key> = ...` line in the `[source]` table, or insert it
/// after the `[source]` header. Commented lines, and lines in any other table
/// (a `[[discover.sources]]` entry has its own `namespace`), are left
/// untouched.
///
/// When no `[source]` section exists, appends one at the end of the file
/// before inserting the key.
///
/// Always emits a trailing newline; normalizes content that lacks one.
fn set_key(content: &str, key: &str, value: &str) -> String {
    let new_line = format!("{key} = {value}");

    let mut output: Vec<String> = Vec::new();
    let mut replaced = false;
    let mut source_line_idx: Option<usize> = None;
    let mut in_source = false;
    // Set while the lines after a replaced key are still its old value.
    let mut skipping = false;

    for (line, code) in code_lines(content) {
        if !code {
            if !skipping {
                output.push(line.to_string());
            }
            continue;
        }
        skipping = false;
        if let Some(header) = table_header(line) {
            in_source = is_source_header(header);
            if in_source && source_line_idx.is_none() {
                source_line_idx = Some(output.len());
            }
        }

        if in_source && is_active_key(line, key) {
            output.push(new_line.clone());
            replaced = true;
            skipping = true;
        } else {
            output.push(line.to_string());
        }
    }

    if !replaced {
        if let Some(i) = source_line_idx {
            output.insert(i + 1, new_line);
        } else {
            // No [source] section in the file; append one followed by the key.
            output.push("[source]".to_string());
            output.push(new_line);
        }
    }

    let mut result = output.join("\n");
    result.push('\n');
    result
}

/// A TOML basic string holding `s`, always on one line: `\` and `"` are
/// escaped, and so is every control character, which TOML refuses raw (a raw
/// line break would also split the line this module edits by line).
fn toml_string(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests;
