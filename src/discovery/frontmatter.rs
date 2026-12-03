//! Minimal YAML-frontmatter reader.
//!
//! Items already carry metadata in a leading `--- ... ---` block (skills in
//! `SKILL.md`, agents/rules in their `.md`). We only need a few top-level
//! string keys (today: `description`), so rather than pull in a full YAML
//! parser we scan the block for `key:` lines at column zero.
//!
//! The block must be closed by a `---` line; an unclosed block yields no keys
//! (DSC-24).
//!
//! Supported value forms:
//! - Plain scalars:  `key: some text`, ending at a ` # comment` (DSC-25)
//! - Quoted scalars: `key: "some text"` or `key: 'some text'`, with `''` in a
//!   single-quoted value and `\"`, `\\`, `\n`, `\t`, `\/`, `\ ` in a
//!   double-quoted one resolved; a `# comment` may follow the closing quote
//! - Multi-line plain or quoted scalars: more-indented continuation lines are
//!   trimmed and folded into the value with single spaces
//! - Block scalars:  `key: >` / `key: >-` / `key: >+` (folded)
//!   or              `key: |` / `key: |-` / `key: |+` (literal)
//!
//! Block scalar rules (YAML subset):
//! - The key is at column 0. Block content lines begin with whitespace.
//! - The block ends at the first column-zero non-empty line or the closing `---`.
//! - Dedent: strip the minimum indentation found across non-empty block lines.
//! - Folding (`>`): join consecutive non-empty lines with a single space;
//!   blank lines become a newline (paragraph break).
//! - Literal (`|`): preserve line breaks (join with "\n").
//! - Chomping: `-` (strip) removes all trailing newlines; none (clip) keeps
//!   exactly one trailing newline; `+` (keep) preserves all trailing newlines.
//! - The final value is trimmed of leading/trailing whitespace so display is clean.

use std::path::Path;

use crate::error::{MindError, Result};

/// Read a file's whole text once, size-capped (DSC-91), so a caller wanting
/// several keys out of one frontmatter block pays one read for all of them:
/// pass the result to [`field`] per key. `catalog::build_item` is that caller,
/// and it wants six keys, so a read per key was six reads per item per scan.
///
/// A file above the cap in effect ([`crate::limits::metadata_size_limit`]) is refused with
/// [`MindError::MetadataTooLarge`] rather than read in full. An absent or
/// otherwise unreadable file yields `Ok(String::new())`, which [`field`] reads
/// as "no frontmatter" (a tool's `TOOL.md` is optional, so this is the common
/// case, not an edge). Only the size cap is a hard error.
pub fn text_capped(file: &Path) -> Result<String> {
    match crate::limits::read_capped_metadata(file) {
        Ok(text) => Ok(text),
        Err(err @ MindError::MetadataTooLarge { .. }) => Err(err),
        Err(_) => Ok(String::new()),
    }
}

/// Extract a top-level scalar `key` from the leading frontmatter block.
///
/// A UTF-8 BOM (`\u{FEFF}`) at the start of the text is stripped before the
/// `---` delimiter check (DSC-23).
pub fn field(text: &str, key: &str) -> Option<String> {
    // spec: DSC-23 -- strip a utf-8 BOM (U+FEFF) before the delimiter check.
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let mut all = text.lines();
    // The very first line must be the opening delimiter.
    if all.next()?.trim() != "---" {
        return None;
    }
    // spec: DSC-24 -- a block with no closing delimiter is not frontmatter:
    // nothing is read from it, so markdown body text is never taken as a key.
    let body: Vec<&str> = all.collect();
    let end = body.iter().position(|l| l.trim() == "---")?;
    let mut lines = body[..end].iter().copied().peekable();
    while let Some(line) = lines.next() {
        if let Some(rest) = line.strip_prefix(key)
            && let Some(value) = rest.strip_prefix(':')
        {
            let trimmed = value.trim();
            // Collect subsequent lines until a column-zero non-empty line or
            // the end of the block.
            let mut block_lines: Vec<&str> = Vec::new();
            while let Some(&next) = lines.peek() {
                let is_col0_nonempty =
                    !next.is_empty() && !next.starts_with(' ') && !next.starts_with('\t');
                if is_col0_nonempty {
                    break;
                }
                lines.next();
                block_lines.push(next);
            }
            // Detect a block-scalar indicator: `>` or `|`, optional chomping.
            if let Some((style, chomp)) = parse_block_indicator(trimmed) {
                return Some(render_block(&block_lines, style, chomp));
            }
            // A quoted scalar may hold `#` freely; its own reader allows a
            // comment after the closing quote.
            if trimmed.starts_with(['"', '\'']) {
                return Some(unquote(&fold_continuation(trimmed, &block_lines)));
            }
            // spec: DSC-25 -- a plain scalar ends at a comment (` #`). A comment
            // on a continuation line ends the value there.
            let (first, commented) = strip_plain_comment(trimmed);
            // An empty value followed by indented lines is a nested mapping
            // (or something else this reader does not interpret, DSC-21).
            if first.is_empty() {
                return Some(String::new());
            }
            let mut rest: Vec<&str> = Vec::new();
            if !commented {
                for line in &block_lines {
                    let (kept, commented) = strip_plain_comment(line.trim());
                    // A line that is only a comment ends the value.
                    if commented && kept.is_empty() {
                        break;
                    }
                    rest.push(kept);
                    if commented {
                        break;
                    }
                }
            }
            // A plain scalar may continue on more-indented lines; YAML folds
            // them into the value (DSC-21).
            return Some(fold_continuation(first, &rest));
        }
    }
    None
}

/// Split a plain scalar line at its YAML comment: a `#` at the start of the
/// line or after a space or tab. Returns the text before it, trimmed, and
/// whether a comment was found. A `#` inside a word (`C#`, `a#b`) is text.
fn strip_plain_comment(s: &str) -> (&str, bool) {
    for (i, _) in s.match_indices('#') {
        if i == 0 || s[..i].ends_with([' ', '\t']) {
            return (s[..i].trim_end(), true);
        }
    }
    (s, false)
}

/// Fold a flow scalar's continuation lines into its first line: each line is
/// trimmed and joined with a single space; a blank line is a line break.
/// Trailing blank lines (between the value and the next key) are dropped.
fn fold_continuation(first: &str, rest: &[&str]) -> String {
    let end = rest
        .iter()
        .rposition(|l| !l.trim().is_empty())
        .map_or(0, |i| i + 1);
    let mut out = first.to_string();
    let mut after_break = false;
    for line in &rest[..end] {
        let line = line.trim();
        if line.is_empty() {
            out.push('\n');
            after_break = true;
        } else {
            if !after_break {
                out.push(' ');
            }
            out.push_str(line);
            after_break = false;
        }
    }
    out
}

/// Block style: folded (`>`) or literal (`|`).
#[derive(Clone, Copy, PartialEq, Debug)]
enum BlockStyle {
    Folded,
    Literal,
}

/// Chomping: strip all trailing newlines, clip to one, or keep all.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Chomp {
    Strip,
    Clip,
    Keep,
}

/// Parse a block-scalar indicator string (`>`, `|-`, `|+`, etc.).
/// Returns `None` if the string is not a valid indicator.
/// Anything after the indicator characters (besides whitespace or a comment) is rejected.
fn parse_block_indicator(s: &str) -> Option<(BlockStyle, Chomp)> {
    let s = s.trim();
    let mut chars = s.chars();
    let style = match chars.next()? {
        '>' => BlockStyle::Folded,
        '|' => BlockStyle::Literal,
        _ => return None,
    };
    let chomp = match chars.next() {
        None => Chomp::Clip,
        Some('-') => Chomp::Strip,
        Some('+') => Chomp::Keep,
        // Allow whitespace or '#' (comment start) after the indicator.
        Some(c) if c.is_whitespace() => Chomp::Clip,
        Some('#') => Chomp::Clip,
        _ => return None,
    };
    // Ensure nothing significant follows.
    let rest = chars.as_str().trim();
    if !rest.is_empty() && !rest.starts_with('#') {
        return None;
    }
    Some((style, chomp))
}

/// Render collected block lines according to style and chomping.
fn render_block(lines: &[&str], style: BlockStyle, chomp: Chomp) -> String {
    // Find minimum indentation of non-empty lines.
    let min_indent = lines
        .iter()
        .filter(|l| !l.trim().is_empty())
        .map(|l| leading_spaces(l))
        .min()
        .unwrap_or(0);

    // Dedent: strip up to min_indent leading space/tab bytes from each line.
    // Only those ASCII bytes are removed, so the cut is always on a char
    // boundary, even for a whitespace-only line of multi-byte whitespace
    // (U+3000, U+00A0) that `min_indent` skipped (DSC-22).
    let dedented: Vec<&str> = lines
        .iter()
        .map(|l| &l[leading_spaces(l).min(min_indent)..])
        .collect();

    // Build the value according to style.
    let value = match style {
        BlockStyle::Literal => {
            // Join with newlines, preserving blank lines.
            dedented.join("\n")
        }
        BlockStyle::Folded => fold_lines(&dedented),
    };

    // Apply chomping.
    let value = apply_chomp(&value, chomp);

    // Trim leading/trailing whitespace for clean display.
    value.trim().to_string()
}

/// Count leading space/tab characters (bytes, since YAML indent is spaces).
fn leading_spaces(s: &str) -> usize {
    s.bytes().take_while(|&b| b == b' ' || b == b'\t').count()
}

/// Fold lines: consecutive non-empty lines join with a space; a blank line
/// produces a newline (paragraph break).
fn fold_lines(lines: &[&str]) -> String {
    let mut result = String::new();
    let mut in_paragraph = false;

    for line in lines {
        if line.trim().is_empty() {
            // Blank line: paragraph break.
            result.push('\n');
            in_paragraph = false;
        } else {
            if in_paragraph {
                result.push(' ');
            }
            result.push_str(line);
            in_paragraph = true;
        }
    }
    result
}

/// Apply chomping to the trailing newlines of `value`.
fn apply_chomp(value: &str, chomp: Chomp) -> String {
    match chomp {
        Chomp::Strip => value.trim_end_matches('\n').to_string(),
        Chomp::Clip => {
            let stripped = value.trim_end_matches('\n');
            format!("{stripped}\n")
        }
        Chomp::Keep => value.to_string(),
    }
}

/// Strip a quoted scalar's quotes and resolve its escapes: `''` in a
/// single-quoted value, backslash escapes in a double-quoted one. A comment
/// may follow the closing quote. Anything that is not a well-formed quoted
/// scalar is returned as written.
fn unquote(s: &str) -> String {
    let parsed = match s.chars().next() {
        Some('\'') => single_quoted(&s[1..]),
        Some('"') => double_quoted(&s[1..]),
        _ => None,
    };
    parsed.unwrap_or_else(|| s.to_string())
}

/// Whether the text after a closing quote is empty or a comment.
fn only_comment_follows(rest: &str) -> bool {
    let rest = rest.trim();
    rest.is_empty() || rest.starts_with('#')
}

/// Body of a single-quoted scalar (after the opening quote): `''` is a literal
/// quote, a lone `'` closes it.
fn single_quoted(body: &str) -> Option<String> {
    let mut out = String::new();
    let mut chars = body.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if c == '\'' {
            if chars.peek().is_some_and(|&(_, n)| n == '\'') {
                chars.next();
                out.push('\'');
                continue;
            }
            return only_comment_follows(&body[i + 1..]).then_some(out);
        }
        out.push(c);
    }
    None
}

/// Body of a double-quoted scalar (after the opening quote): backslash escapes
/// are resolved, an unescaped `"` closes it. An unknown escape is kept as
/// written.
fn double_quoted(body: &str) -> Option<String> {
    let mut out = String::new();
    let mut chars = body.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '"' => return only_comment_follows(&body[i + 1..]).then_some(out),
            '\\' => match chars.next()?.1 {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                '/' => out.push('/'),
                ' ' => out.push(' '),
                other => {
                    out.push('\\');
                    out.push(other);
                }
            },
            _ => out.push(c),
        }
    }
    None
}

#[cfg(test)]
mod tests;
