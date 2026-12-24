//! Changing `config.toml` in place: only the keys whose value changed are
//! rewritten, so the user's comments and layout stay.
// spec: STO-99

use toml_edit::{Array, DocumentMut, Item, Value};

use super::Config;

/// `text`, which reads as `old`, changed to read as `new`. `None` when it
/// cannot be edited to, and the caller writes `new` out whole.
pub(crate) fn updated(text: &str, old: &Config, new: &Config) -> Option<String> {
    let mut doc: DocumentMut = text.parse().ok()?;
    let old = toml::Table::try_from(old).ok()?;
    let new = toml::Table::try_from(new).ok()?;
    for key in old.keys().filter(|k| !new.contains_key(*k)) {
        doc.remove(key);
        doc.remove(&legacy(key));
    }
    for (key, value) in &new {
        if old.get(key) == Some(value) {
            continue;
        }
        let edited = match (old.get(key), value, doc.get_mut(key)) {
            (Some(toml::Value::Array(was)), toml::Value::Array(now), Some(item)) => item
                .as_array_mut()
                .is_some_and(|array| edit_array(array, was, now)),
            _ => false,
        };
        if !edited {
            // spec: CLI-171
            doc.remove(&legacy(key));
            set(doc.as_item_mut(), key, to_edit(value)?);
        }
    }
    Some(doc.to_string())
}

/// The snake_case spelling a kebab-case key was once written with.
fn legacy(key: &str) -> String {
    match key.contains('-') {
        true => key.replace('-', "_"),
        // Not a second spelling: nothing to remove.
        false => String::new(),
    }
}

/// Set `key` in the table `item`, keeping the comments around a value it
/// replaces. Returns whether `item` is a table.
pub(crate) fn set(item: &mut Item, key: &str, mut value: Value) -> bool {
    let Some(table) = item.as_table_like_mut() else {
        return false;
    };
    if let Some(Item::Value(current)) = table.get_mut(key) {
        *value.decor_mut() = current.decor().clone();
        *current = value;
    } else {
        table.insert(key, Item::Value(value));
    }
    true
}

fn to_edit(value: &toml::Value) -> Option<Value> {
    value.to_string().parse().ok()
}

/// Edit `array` from `was` to `now` when `now` is `was` with elements dropped
/// and others appended. Returns `false`, having changed nothing, when it is not.
fn edit_array(array: &mut Array, was: &[toml::Value], now: &[toml::Value]) -> bool {
    if array.len() != was.len() {
        return false;
    }
    let mut kept = 0;
    let dropped: Vec<usize> = (0..was.len())
        .filter(|&i| {
            let keep = now.get(kept) == Some(&was[i]);
            kept += usize::from(keep);
            !keep
        })
        .collect();
    let Some(added) = now[kept..]
        .iter()
        .map(to_edit)
        .collect::<Option<Vec<Value>>>()
    else {
        return false;
    };
    for i in dropped.into_iter().rev() {
        remove(array, i);
    }
    for value in added {
        push(array, value);
    }
    true
}

/// The text before element `i`, or before the closing bracket for the length.
/// After the first element it starts right behind the comma, so a comment on
/// the line of the element before it is in here.
fn before(array: &Array, i: usize) -> String {
    let raw = match array.get(i) {
        Some(v) => v.decor().prefix(),
        None => Some(array.trailing()),
    };
    raw.and_then(|r| r.as_str()).unwrap_or_default().to_string()
}

fn set_before(array: &mut Array, i: usize, text: String) {
    match array.get_mut(i) {
        Some(v) => v.decor_mut().set_prefix(text),
        None => array.set_trailing(text),
    }
}

/// Remove element `i` with the comment on its own line, keeping the one on the
/// line of the element before it.
fn remove(array: &mut Array, i: usize) {
    let (own, next) = (before(array, i), before(array, i + 1));
    array.remove(i);
    match (own.split_once('\n'), next.split_once('\n')) {
        // One element per line.
        (Some((previous, above)), Some((_, rest))) => {
            let above = above.trim_end_matches([' ', '\t']);
            set_before(array, i, format!("{previous}\n{above}{rest}"));
        }
        // All on one line: the next element takes this one's place.
        (None, None) if i < array.len() => set_before(array, i, own),
        _ => {}
    }
}

/// Append `value`, on a line of its own when the elements are.
fn push(array: &mut Array, value: Value) {
    let last = array.len().checked_sub(1).map(|i| before(array, i));
    let end = before(array, array.len());
    match (
        last.as_deref().and_then(|l| l.rsplit_once('\n')),
        end.rsplit_once('\n'),
    ) {
        (Some((_, indent)), Some((behind, closing))) if array.trailing_comma() => {
            let (prefix, closing) = (format!("{behind}\n{indent}"), format!("\n{closing}"));
            array.push_formatted(value.decorated(prefix, ""));
            array.set_trailing(closing);
        }
        _ => array.push(value),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::LobeEntry;

    /// `text` after its lobes become `lobes`.
    fn with_lobes(text: &str, lobes: &[&str]) -> String {
        let old: Config = toml::from_str(text).unwrap();
        let mut new: Config = toml::from_str(text).unwrap();
        new.lobes = lobes.iter().map(|l| LobeEntry::bare(*l)).collect();
        let out = updated(text, &old, &new).unwrap();
        let read: Config = toml::from_str(&out).unwrap_or_else(|e| panic!("{out}\n{e}"));
        assert_eq!(read.lobes, new.lobes, "{out}");
        assert_eq!(read.ssh, new.ssh, "{out}");
        out
    }

    const LISTED: &str = "\
# My lobes.
lobes = [
  \"~/.claude\", # main
  # for work
  \"~/w/.claude\", # work
]

# use keys
ssh = true
";

    #[test]
    fn a_new_lobe_goes_on_its_own_line() {
        // spec: STO-99
        assert_eq!(
            with_lobes(LISTED, &["~/.claude", "~/w/.claude", "~/.agents"]),
            LISTED.replace("# work\n", "# work\n  \"~/.agents\",\n")
        );
    }

    #[test]
    fn a_removed_lobe_takes_its_own_comment_with_it() {
        // spec: STO-99
        assert_eq!(
            with_lobes(LISTED, &["~/.claude"]),
            LISTED.replace("  \"~/w/.claude\", # work\n", "")
        );
        assert_eq!(
            with_lobes(LISTED, &["~/w/.claude"]),
            LISTED.replace("  \"~/.claude\", # main\n", "")
        );
    }

    #[test]
    fn lobes_on_one_line_stay_there() {
        // spec: STO-99
        let text = "lobes = [\"a\", \"b\"] # both\nssh = true\n";
        assert_eq!(
            with_lobes(text, &["a", "b", "c"]),
            text.replace("\"b\"", "\"b\", \"c\"")
        );
        assert_eq!(with_lobes(text, &["b"]), text.replace("\"a\", ", ""));
        assert_eq!(with_lobes(text, &["a"]), text.replace(", \"b\"", ""));
        assert_eq!(with_lobes(text, &[]), "lobes = [] # both\nssh = true\n");
        assert_eq!(
            with_lobes(text, &["b", "a"]),
            text.replace("\"a\", \"b\"", "\"b\", \"a\"")
        );
    }

    #[test]
    fn lobes_in_any_other_form_still_read_back() {
        // spec: STO-99
        for text in [
            "",
            "# nothing yet\n",
            "[[lobes]]\npath = \"a\"\n\n[[lobes]]\npath = \"b\"\n",
            "lobes = [\n  \"a\",\n  \"b\"\n]\n",
            "lobes = [\n  \"a\",\n  \"b\" # last\n]\n",
            "lobes = [\"a\",\n  \"b\"]\n",
            "lobes = [ # all\n  { path = \"a\", kinds = [\"skill\"] }, \"b\", ]",
        ] {
            for lobes in [&["a"][..], &["b"], &["a", "b", "c"], &["c"], &[]] {
                with_lobes(text, lobes);
            }
        }
    }

    #[test]
    fn a_changed_key_keeps_the_comments_around_it() {
        // spec: STO-99 CLI-171
        let text = "# where absorb puts things\nabsorb-to = \"a\" # mine\nssh = true\n";
        let old: Config = toml::from_str(text).unwrap();
        let mut new: Config = toml::from_str(text).unwrap();
        new.absorb_to = Some("b".into());
        assert_eq!(
            updated(text, &old, &new).unwrap(),
            text.replace("\"a\"", "\"b\"")
        );
        // The old spelling of a changed key is replaced, not repeated.
        let text = "absorb_to = \"a\"\nssh = true\n";
        let old: Config = toml::from_str(text).unwrap();
        assert_eq!(
            updated(text, &old, &new).unwrap(),
            "ssh = true\nabsorb-to = \"b\"\n"
        );
        new.absorb_to = None;
        assert_eq!(updated(text, &old, &new).unwrap(), "ssh = true\n");
    }
}
