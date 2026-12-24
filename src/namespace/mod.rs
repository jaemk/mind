//! Source namespacing: prefixing every item from a source, and rewriting the
//! intra-source references that prefixing would otherwise break.
//!
//! A source's *effective prefix* is the consumer's `--namespace` alias if set, else the
//! `[source].namespace` declared in its `mind.toml`, else none. When a prefix `p`
//! is in effect, item `name` installs as `p:name` (identity, symlink, ref).
//!
//! References between items in the same source must be written as `{{ns:name}}`
//! tokens so they survive prefixing. [`expand`] rewrites each token to the
//! effective name (`name` when unprefixed, `p:name` when prefixed) and validates
//! that the referent is a real sibling. Sources that instead reference siblings
//! in bare prose can be detected with [`unguarded_refs`].

use std::collections::HashSet;

mod paths;
mod structure;
pub use paths::*;
pub use structure::*;

/// The file extensions (case-insensitive) [`is_markdown`] recognizes as
/// markdown.
const MARKDOWN_EXTENSIONS: &[&str] = &["md", "markdown", "mdown", "mkd"];

/// Whether `path` is a markdown file, by a case-insensitive extension match
/// against [`MARKDOWN_EXTENSIONS`].
///
/// The extension half of NS-53. Ask [`expands_tokens`] instead for the question
/// "does a token expand in this file", which this alone no longer answers; what
/// is left here is the narrower "is this prose", which `review --fix` and
/// `init-source --template` still gate their REWRITES on (NS-54).
pub fn is_markdown(path: &std::path::Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        MARKDOWN_EXTENSIONS
            .iter()
            .any(|md| e.eq_ignore_ascii_case(md))
    })
}

/// Whether a token expands in `path`, a file belonging to an item of `kind`.
///
/// The single chokepoint for "does a token expand here" (NS-53): all five token
/// families (`{{ns:}}`, `{{path:}}`, `{{tools:}}`, `{{resources:}}`, `{{self}}`)
/// expand only in a file this returns `true` for. `install.rs` skips any other file before
/// expansion. Every caller that needs this question answered goes through here
/// rather than repeating an extension check.
///
/// The gate is a markdown extension, or the `workflow` kind (WF-25). A workflow
/// item IS one `.js` file, so the kind test names exactly that file. It is
/// granted on the kind and not on the extension: a workflow's content is agent
/// prompts, so a sibling reference in one is the designed use of the token,
/// where a `.js` file bundled inside some other item is ordinary code whose
/// `{{ }}` is more likely a templating language's than a mind token.
///
/// This is the KIND-and-extension half only. The third way in, an item's NS-57
/// `expand:` list, is per-item, so a caller that holds the item must ask
/// [`item_expands_tokens`] instead: this alone answers "would a token expand in
/// a file of this kind", not "does a token expand in this item's file", and
/// callers that confused the two silently skipped `expand:`-listed files.
///
/// spec: NS-53 WF-25
pub fn expands_tokens(path: &std::path::Path, kind: crate::kind::ItemKind) -> bool {
    is_markdown(path) || kind == crate::kind::ItemKind::Workflow
}

/// Whether `file`, a file of `item` rooted at `root`, is on the item's NS-57
/// `expand:` list: a non-markdown file the item opts into token expansion
/// (CLI-226). A single-file item has no bundled files to list, so this is
/// always false for one.
///
/// `root` is the directory the item's files are laid out under -- `item.path`
/// for a source-side caller, the staging directory for `install.rs` -- since
/// the list is written relative to the item's own root.
///
/// spec: NS-57
pub fn item_lists_file(
    item: &crate::discovery::catalog::CatalogItem,
    root: &std::path::Path,
    file: &std::path::Path,
) -> bool {
    root.is_dir()
        && file
            .strip_prefix(root)
            .is_ok_and(|rel| item.expand.iter().any(|e| std::path::Path::new(e) == rel))
}

/// Whether a token expands in `file`, a file of `item` rooted at `root`.
///
/// THE chokepoint for "does a token expand here": a token expands in a file
/// when the file has a markdown extension, or the item is of the `workflow`
/// kind, or the file is on the item's NS-57 `expand:` list. The gate takes the
/// item, not just the path, so a caller asking the question answers it in one
/// place -- `install.rs` (which decides what to expand), `review` (which
/// decides whether an unresolved token is a hard failure or dead text), and the
/// dependency scan (which reads a `{{ns:}}` as an edge only where install would
/// expand it) all read the same rule.
///
/// A single-file item stages under a bare name with no extension, so its
/// markdown-ness is read from `item.path` rather than from the staged file;
/// that is what `root.is_dir()` distinguishes.
///
/// spec: NS-53 NS-57 WF-25
pub fn item_expands_tokens(
    item: &crate::discovery::catalog::CatalogItem,
    root: &std::path::Path,
    file: &std::path::Path,
) -> bool {
    let source_like: &std::path::Path = if root.is_dir() { file } else { &item.path };
    expands_tokens(source_like, item.kind) || item_lists_file(item, root, file)
}

/// Render `{{ns:name}}` tokens in `text` as their bare `name`, for a display
/// surface (`recall`, `probe`, `dump`) that shows raw source text -- a
/// frontmatter `description:` -- rather than an item's expanded store copy
/// (NS-56). This lets `templatize` wrap a sibling mention in a description
/// (NS-56) without the wrapped token leaking into a human-facing listing. Any
/// other `{{...}}` token is left as written; an unterminated token (no closing
/// `}}`) is left verbatim, mirroring [`expand`].
pub fn flatten_display(text: &str) -> String {
    const OPEN: &str = "{{ns:";
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find(OPEN) {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + OPEN.len()..];
        let Some(end) = after.find("}}") else {
            out.push_str(&rest[pos..]);
            return out;
        };
        let name = after[..end].trim();
        out.push_str(name);
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    out
}

/// Apply an effective prefix to a bare item name. An empty prefix is treated as
/// no prefix (the "no prefix" override; see [`prefix_choice`]).
pub fn apply(bare: &str, prefix: &Option<String>) -> String {
    match prefix {
        Some(p) if !p.is_empty() => format!("{p}:{bare}"),
        _ => bare.to_string(),
    }
}

/// Whether `c` is part of an item-name word (alphanumerics plus `-`/`_`), used
/// for whole-word matching when templating bare references.
fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '-' || c == '_'
}

/// Rewrite bare whole-word sibling mentions in `content` into `{{ns:name}}`
/// tokens, returning the new content and the number of replacements. Wrapping is
/// confined to prose (NS-24): text already inside a `{{...}}` brace span, a code
/// block, an inline code span, link syntax (a destination, a title, a reference
/// label; NS-52), the frontmatter `name:` field, or a path-adjacent position is
/// left untouched, so a keyword, a path component, a link, or the item's own
/// identity is never wrapped. A sibling mention in any other frontmatter field
/// (e.g. `description:`) is ordinary prose and is wrapped (NS-56): the
/// `description:` value is what `recall`/`probe`/`dump` display, so a display
/// surface flattens the token back to a bare name for that listing
/// ([`flatten_display`]) while the installed copy still expands it.
/// Still heuristic in prose (a sibling name can be an ordinary word), so callers
/// (init-source) keep it opt-in and reviewable, and apply it only to markdown.
///
/// Reads the document structure once (NS-46/NS-47) through the same
/// [`Structure`] map [`scan_ns_refs`] reads, so wrapping and un-wrapping cannot
/// disagree about what is code, and walks the document as a whole rather than
/// line by line, so a brace span that crosses a line break is copied verbatim
/// instead of being wrapped into (NS-51).
pub fn templatize(content: &str, siblings: &HashSet<String>) -> (String, usize) {
    let scan = MentionScan::new(content, siblings);
    let mut out = String::with_capacity(content.len());
    let mut count = 0usize;
    // Byte offset where the word being accumulated started, if any.
    let mut word: Option<usize> = None;
    // The last non-word character emitted, for the path-adjacency test.
    let mut before: Option<char> = None;
    let mut i = 0usize;
    while i < content.len() {
        let rest = &content[i..];
        // An existing `{{...}}` span is copied verbatim: wrapping never rewrites
        // inside a token, so it can neither nest one nor split one (NS-51).
        if rest.starts_with("{{") {
            let Some(close) = rest.find("}}") else {
                // Unterminated: the remainder is left verbatim, as `expand` does.
                count += scan.emit_word(word.take(), i, before, None, &mut out);
                out.push_str(rest);
                return (out, count);
            };
            count += scan.emit_word(word.take(), i, before, None, &mut out);
            out.push_str(&rest[..close + 2]);
            i += close + 2;
            before = Some('}');
            continue;
        }
        let c = rest.chars().next().expect("non-empty remainder");
        if is_word_char(c) {
            word.get_or_insert(i);
            i += c.len_utf8();
            continue;
        }
        count += scan.emit_word(word.take(), i, before, Some(c), &mut out);
        out.push(c);
        before = Some(c);
        i += c.len_utf8();
    }
    count += scan.emit_word(word.take(), content.len(), before, None, &mut out);
    (out, count)
}

/// The text being scanned for sibling mentions: its structure map and the
/// sibling names, shared by [`templatize`] and [`unguarded_refs`].
struct MentionScan<'a> {
    content: &'a str,
    doc: Structure,
    siblings: &'a HashSet<String>,
}

impl<'a> MentionScan<'a> {
    fn new(content: &'a str, siblings: &'a HashSet<String>) -> Self {
        Self {
            content,
            doc: Structure::new(content),
            siblings,
        }
    }

    /// Emit the word spanning `[start, end)` of the content: wrapped as a
    /// `{{ns:}}` token when it is a sibling name in a wrappable position, else
    /// verbatim. Returns 1 if wrapped. See [`is_wrappable_mention`] for what
    /// counts.
    fn emit_word(
        &self,
        start: Option<usize>,
        end: usize,
        before: Option<char>,
        after: Option<char>,
        out: &mut String,
    ) -> usize {
        let Some(start) = start else { return 0 };
        let word = &self.content[start..end];
        if is_wrappable_mention(&self.doc, start, word, self.siblings, before, after) {
            out.push_str("{{ns:");
            out.push_str(word);
            out.push_str("}}");
            1
        } else {
            out.push_str(word);
            0
        }
    }
}

/// Whether the word `word` starting at byte `start` (with `before`/`after` its
/// neighboring non-word characters, for the path-adjacency test) is a bare
/// sibling mention `templatize` may wrap into a token and [`unguarded_refs`]
/// must report (NS-24, NS-46, NS-47, NS-52, NS-55, NS-56): a real sibling name,
/// in prose or in a frontmatter field other than `name:`, not abutting a path
/// separator (`/` or `~`). The one predicate both read, so wrapping and
/// reporting cannot disagree about what counts.
fn is_wrappable_mention(
    doc: &Structure,
    start: usize,
    word: &str,
    siblings: &HashSet<String>,
    before: Option<char>,
    after: Option<char>,
) -> bool {
    let path_adj = matches!(before, Some('/') | Some('~')) || matches!(after, Some('/'));
    !path_adj
        && matches!(doc.at(start), Cell::Prose | Cell::FmDescription)
        && siblings.contains(word)
}

/// Interpret the user's answer to the meld prefix prompt for a source that
/// declares `[source].namespace` (CLI-24). Returns the alias to set on the source:
/// `None` keeps the declared prefix; `Some("")` is the explicit "no prefix"
/// override; `Some(other)` is a custom prefix. Empty / `y` / `yes` accept the
/// declared prefix, `n` / `no` / `none` drop it, and anything else is taken
/// verbatim (trimmed) as a custom prefix.
pub fn prefix_choice(answer: &str) -> Option<String> {
    let a = answer.trim();
    match a.to_ascii_lowercase().as_str() {
        "" | "y" | "yes" => None,
        "n" | "no" | "none" => Some(String::new()),
        _ => Some(a.to_string()),
    }
}

/// Extended reserved prefix words (NS-29): plausible future item-kind
/// or CLI-subsystem names that are banned pre-emptively. The list is permanent
/// and append-only, so `command` stays here even though it is now a real kind
/// word rejected a step earlier by `ItemKind::parse` (commands.md CMD-9).
const EXTRA_RESERVED: &[&str] = &[
    "command",
    // spec: WF-52 -- appended when `workflow` became a real kind, for the same
    // reason `command` is here: the list is permanent, so a word that enters it
    // never leaves, whether or not `ItemKind::parse` now rejects it first.
    "workflow",
    "hook",
    "mcp",
    "plugin",
    "prompt",
    "mode",
    "output-style",
];

/// Return `true` when `prefix` passes the NS-28 path-safety requirement.
///
/// This is the low-level guard used by `validate_prefix` and by catalog code
/// that auto-generates a prefix from an untrusted name (e.g. a marketplace entry
/// name). Unlike `validate_prefix` it does **not** enforce the NS-25/NS-29
/// reserved-word lists: auto-generated prefixes originate from structured
/// content (not user input at a CLI/config ingress) and legitimate names like
/// `"plugin"` must remain usable.
///
/// A safe prefix must not be empty, `.`, or `..`; must not start with `~`; and
/// must not contain `/`, `\`, `:`, NUL, any ASCII control character (0x00-0x1F
/// or 0x7F), or a security-blocked Unicode code point (a bidi override, a
/// directional mark, a zero-width/invisible format character, or a member of
/// the Unicode tag block or the variation-selector block -- NS-72, broadened
/// by NS-73; see [`crate::sanitize::has_blocked_chars`]). The Path component
/// check is belt-and-suspenders: it rejects anything the scans would miss on
/// unusual platforms.
pub(crate) fn is_safe_prefix_component(prefix: &str) -> bool {
    if prefix.is_empty() || prefix == "." || prefix == ".." {
        return false;
    }
    if prefix.starts_with('~') {
        return false;
    }
    for b in prefix.bytes() {
        // Control characters and DEL.
        if b < 0x20 || b == 0x7f {
            return false;
        }
        // Path separators and the namespace colon separator.
        if b == b'/' || b == b'\\' || b == b':' || b == b'\0' {
            return false;
        }
    }
    // NS-72/NS-73: reject multi-byte control/bidi/zero-width/invisible code
    // points the byte scan above cannot see. The live path this changes
    // behavior on is `validate_prefix`: a user-supplied `meld --namespace`/`-N`
    // value or a repo's `[source].namespace` carrying one of these is refused with
    // `UnsafePrefix` rather than silently seeding a spoofing prefix onto every
    // namespaced ref. (An untrusted marketplace/catalog entry name is NOT a
    // live input to this function: `catalog/` already runs `strip_ansi` on
    // that name before it ever reaches here, so this guard is defense in depth
    // on that path, not what stands between a raw entry name and a prefix.)
    if crate::sanitize::has_blocked_chars(prefix) {
        return false;
    }
    // Belt-and-suspenders: exactly one Normal path component.
    let mut comps = std::path::Path::new(prefix).components();
    matches!(comps.next(), Some(std::path::Component::Normal(_))) && comps.next().is_none()
}

/// Validate that `prefix` is safe to use as a namespace prefix (NS-25, NS-28, NS-29).
///
/// Rejects any prefix that:
/// - is a reserved item-kind word (`skill`, `agent`, `rule`, `command`,
///   `workflow`, `tool`; NS-25), or
/// - is in the extended reserved list (NS-29), or
/// - is not a single safe path component (NS-28).
///
/// An empty prefix is always accepted -- it means "no prefix in effect" and is
/// handled by [`apply`].
///
/// This is the single chokepoint: every code path that accepts a user-supplied
/// prefix (`meld --namespace`, `[source].namespace`, config) must call this before
/// persisting the value.
pub fn validate_prefix(prefix: &str) -> crate::error::Result<()> {
    if prefix.is_empty() {
        return Ok(());
    }
    // NS-28: must be a single safe path component.
    if !is_safe_prefix_component(prefix) {
        return Err(crate::error::MindError::UnsafePrefix {
            prefix: prefix.to_string(),
        });
    }
    // NS-25: reject reserved item-kind words.
    if crate::kind::ItemKind::parse(prefix).is_some() {
        return Err(crate::error::MindError::ReservedPrefix {
            prefix: prefix.to_string(),
        });
    }
    // NS-29: reject extended reserved words.
    if EXTRA_RESERVED.contains(&prefix) {
        return Err(crate::error::MindError::ReservedPrefix {
            prefix: prefix.to_string(),
        });
    }
    Ok(())
}

/// The NS-42 bare-name set: every sibling AGENT name that no non-agent sibling
/// also holds (the cross-kind shadow rule). A `{{ns:}}` token naming one of
/// these expands bare even under a prefix. The one definition shared by
/// install (`expand_references`), `review`, and meld's unguarded-reference scan.
pub(crate) fn bare_agent_names<'a>(
    siblings: impl IntoIterator<Item = (crate::kind::ItemKind, &'a str)>,
) -> HashSet<String> {
    let mut agents: HashSet<String> = HashSet::new();
    let mut others: HashSet<String> = HashSet::new();
    for (kind, name) in siblings {
        if kind == crate::kind::ItemKind::Agent {
            agents.insert(name.to_string());
        } else {
            others.insert(name.to_string());
        }
    }
    agents.retain(|n| !others.contains(n));
    agents
}

/// Expand every `{{ns:name}}` token in `content` to its effective name.
///
/// Returns `Err(name)` if a token names something that is not a sibling, so the
/// caller can report the typo. Sources with no tokens pass through unchanged.
///
/// `bare_names` is the set of sibling bare names that must expand to their bare
/// name even when a prefix is in effect (NS-42: agent referents, unless they are
/// also shadowed by a non-agent sibling of the same name). A name in
/// `bare_names` is still validated against `siblings` as normal; only the output
/// form is bare rather than `<prefix>:<name>`.
pub fn expand(
    content: &str,
    prefix: &Option<String>,
    siblings: &HashSet<String>,
    bare_names: &HashSet<String>,
) -> Result<String, String> {
    const OPEN: &str = "{{ns:";
    let mut out = String::with_capacity(content.len());
    let mut rest = content;
    while let Some(pos) = rest.find(OPEN) {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + OPEN.len()..];
        let Some(end) = after.find("}}") else {
            // Unterminated token: leave the rest verbatim.
            out.push_str(&rest[pos..]);
            return Ok(out);
        };
        let name = after[..end].trim();
        if !siblings.contains(name) {
            return Err(name.to_string());
        }
        // spec: NS-42 -- agent referents expand bare; skill/rule/tool referents
        // expand with the prefix as before.
        if bare_names.contains(name) {
            out.push_str(name);
        } else {
            out.push_str(&apply(name, prefix));
        }
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    Ok(out)
}

/// The names of the `{{ns:}}` tokens in `content` that [`expand`] would refuse,
/// each once, in document order.
pub fn bad_names(content: &str, siblings: &HashSet<String>) -> Vec<String> {
    const OPEN: &str = "{{ns:";
    let mut seen: HashSet<&str> = HashSet::new();
    let mut bad: Vec<String> = Vec::new();
    let mut rest = content;
    while let Some(pos) = rest.find(OPEN) {
        let after = &rest[pos + OPEN.len()..];
        let Some(end) = after.find("}}") else { break };
        let name = after[..end].trim();
        if !siblings.contains(name) && seen.insert(name) {
            bad.push(name.to_string());
        }
        rest = &after[end + 2..];
    }
    bad
}

/// The next `}}` at or after an offset that only moves forward, searched for
/// once. The scanners that resume just past a `{{` they do not recognize would
/// otherwise search to the same distant `}}` again from every `{{` before it,
/// which a file of nothing but `{` turns into a hang (NS-76).
struct NextClose<'a> {
    content: &'a str,
    at: Option<usize>,
}

impl<'a> NextClose<'a> {
    fn new(content: &'a str) -> Self {
        Self { content, at: None }
    }

    /// The byte offset of the first `}}` at or after `from`.
    fn after(&mut self, from: usize) -> Option<usize> {
        if self.at.is_none_or(|at| at < from) {
            self.at = self.content[from..].find("}}").map(|i| from + i);
        }
        self.at
    }
}

/// Find every well-formed `{{...}}` span in `content`, in document order, as
/// `(start, end, inner)`: `start`/`end` are the byte offsets of the whole span
/// (braces included), `inner` is the text between the braces with surrounding
/// whitespace trimmed. An unterminated span (no closing `}}`) stops the scan,
/// mirroring [`expand`]/[`scan_ns_refs`].
///
/// The one low-level `{{...}}` tokenizer this module has for "any token,
/// whatever family": [`strip_braced`] (masking a token so prose scanning skips
/// it) and [`inert_tokens`] (review's non-markdown-file check, CLI-223) both
/// read it, so they cannot disagree about what counts as a token span.
fn scan_braced(content: &str) -> Vec<(usize, usize, &str)> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while let Some(rel) = content[pos..].find("{{") {
        let start = pos + rel;
        let after_start = start + 2;
        let Some(rel_end) = content[after_start..].find("}}") else {
            break;
        };
        let inner_end = after_start + rel_end;
        let end = inner_end + 2;
        out.push((start, end, content[after_start..inner_end].trim()));
        pos = end;
    }
    out
}

/// Replace every `{{...}}` span with a space, so prose scanning ignores anything
/// already inside a reference token (any token kind, not just `{{ns:}}`).
///
/// An unterminated `{{` (no closing `}}` anywhere after it) is not a span
/// [`scan_braced`] reports, so it -- and everything from it to the end of
/// `content` -- is left verbatim rather than masked, mirroring [`expand`]'s
/// "leave the rest verbatim" treatment of an unterminated token.
fn strip_braced(content: &str) -> String {
    let mut out = String::with_capacity(content.len());
    let mut last = 0;
    for (start, end, _) in scan_braced(content) {
        out.push_str(&content[last..start]);
        out.push(' ');
        last = end;
    }
    out.push_str(&content[last..]);
    out
}

/// Every `{{...}}` token found in `content`, as written (braces included),
/// deduplicated in first-seen order.
///
/// Used by `review` to flag any token in a non-markdown item file (NS-53): no
/// token family expands outside markdown, so even a token that would resolve
/// if the file were markdown -- e.g. `{{tools:detect}}` in a bundled `.sh` --
/// is left literal at install and is dead/inert text, not a working reference
/// (CLI-223). This closes the gap [`expand_paths`]'s resolution check leaves:
/// that one only reports a token here when it does NOT resolve (still
/// advisory, never hard, since it can never break an install either way); this
/// one reports the token regardless of whether it resolves, since neither case
/// ever actually expands outside markdown.
///
/// For a nested construct (`{{ {{tools:detect}} }}`) [`scan_braced`] reports
/// the outer span, so the string returned here is a superset of the inner
/// token rather than the inner token alone -- cosmetic (the advisory message
/// still names a span that covers the real token; the never-miss invariant in
/// the tests below holds), not a correctness issue, so left as-is.
pub fn inert_tokens(content: &str) -> Vec<String> {
    // O(n) dedup via a seen-set (a hostile source can pack a non-markdown file
    // with an attacker-controlled number of distinct tokens; `review` must stay
    // linear in that count rather than the O(k^2) an `out.iter().any(...)` scan
    // would cost per token). `out` still preserves first-seen order, since a
    // `HashSet` alone would not.
    let mut seen: HashSet<&str> = HashSet::new();
    let mut out: Vec<String> = Vec::new();
    for (start, end, _) in scan_braced(content) {
        let tok = &content[start..end];
        if seen.insert(tok) {
            out.push(tok.to_string());
        }
    }
    out
}

/// Find sibling TOOL names mentioned in `content`'s prose without a token
/// (CLI-137). Unlike [`unguarded_refs`], this is prefix-independent: a tool is
/// reached by a path token, never by name, so a bare tool name is always suspect.
pub fn bare_tool_refs(content: &str, siblings: &[PathSibling]) -> Vec<String> {
    let stripped = strip_braced(content);
    let mut found: Vec<String> = siblings
        .iter()
        .filter(|s| s.kind == crate::kind::ItemKind::Tool)
        .map(|s| s.name.clone())
        .filter(|name| whole_word_present(&stripped, name))
        .collect();
    found.sort();
    found.dedup();
    found
}

/// Extract the bare name of every `{{ns:name}}` token in `content`.
///
/// Mirrors [`expand`]'s inline parser: the open delimiter is `{{ns:`, the name
/// is the text up to the next `}}` with surrounding whitespace trimmed, and an
/// unterminated token (no closing `}}`) stops the scan and is not a reference
/// (NS-15). Names are returned in first-seen order, de-duplicated. These are the
/// intra-source dependency edges (DEP-1). Called by [`crate::deps::resolve`].
pub fn referenced_names(content: &str) -> Vec<String> {
    const OPEN: &str = "{{ns:";
    let mut seen: HashSet<&str> = HashSet::new();
    let mut names: Vec<String> = Vec::new();
    let mut rest = content;
    while let Some(pos) = rest.find(OPEN) {
        let after = &rest[pos + OPEN.len()..];
        let Some(end) = after.find("}}") else {
            // Unterminated token: stop, exactly like `expand` does.
            break;
        };
        let name = after[..end].trim();
        if !name.is_empty() && seen.insert(name) {
            names.push(name.to_string());
        }
        rest = &after[end + 2..];
    }
    names
}

/// One token in an item's text that names a SIBLING item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SiblingRef {
    /// The token exactly as written, braces included, e.g. `{{ns:dev}}`.
    pub token: String,
    /// The referent's bare name (may be empty for a malformed token).
    pub name: String,
    /// The kind the token narrows to: `Tool` for `{{tools:}}`, `Resource` for
    /// `{{resources:}}`, the named kind
    /// for a qualified `{{path:kind:name}}`, `None` when the token matches any
    /// kind (`{{ns:}}`, bare `{{path:name}}`).
    pub kind: Option<crate::kind::ItemKind>,
}

/// Every token in `content` that resolves against a SIBLING: `{{ns:name}}`
/// (NS-10), `{{tools:name}}` (TOOL-15), `{{resources:name}}` (RES-10), and
/// `{{path:[kind:]name}}` (TOOL-18).
///
/// This is the union of what [`expand`] and [`expand_paths`] resolve against the
/// sibling set, so a caller can decide up front whether a given catalog could
/// satisfy an item's references at all (LNK-18). Each family's prefix test
/// mirrors the expander that actually recognizes it: the `ns:` test is against
/// the UNTRIMMED text right after `{{`, matching [`expand`]'s literal, no-space
/// `{{ns:` scan (so `{{ ns:name }}` -- a space before `ns:` -- is not a token
/// here either, since it never expands there); the `tools:`/`path:`/`self`
/// tests are against the trimmed inner text, matching [`expand_paths`], which
/// trims the whole span before testing (so a space there IS still a token, on
/// both sides). `{{self}}` is excluded: it names the item itself and always
/// resolves. Any other `{{...}}` span is not a reference and is skipped, and an
/// unterminated token stops the scan, matching both expanders. Tokens are
/// returned in first-seen order, de-duplicated by token text.
///
/// A malformed token whose name is empty is still returned: [`expand`] rejects
/// an empty referent as a non-sibling, so reporting it here keeps the two in
/// step rather than letting it fall through to a blunter error.
pub fn sibling_reference_tokens(content: &str) -> Vec<SiblingRef> {
    let mut out: Vec<SiblingRef> = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();
    let mut closes = NextClose::new(content);
    let mut at = 0;
    while let Some(pos) = content[at..].find("{{") {
        let open = at + pos;
        let Some(close) = closes.after(open + 2) else {
            // Unterminated token: stop, exactly like both expanders do.
            break;
        };
        // `raw` is the span between the braces, untrimmed; `inner` is it without
        // its leading whitespace (see `is_self` for why not the trailing). The `ns:` prefix test uses `raw` (matching `expand`'s literal
        // `{{ns:` scan, which tolerates no whitespace before `ns:`); the other
        // arms use `inner` (matching `expand_paths`, which trims the whole span
        // first).
        let raw = &content[open + 2..close];
        let inner = raw.trim_start();
        let token = &content[open..close + 2];
        let parsed: Option<(String, Option<crate::kind::ItemKind>)> = if is_self(inner) {
            None
        } else if let Some(name) = raw.strip_prefix("ns:") {
            Some((name.trim().to_string(), None))
        } else if let Some(name) = inner.strip_prefix("tools:") {
            Some((name.trim().to_string(), Some(crate::kind::ItemKind::Tool)))
        } else if let Some(name) = inner.strip_prefix("resources:") {
            // spec: RES-10
            Some((
                name.trim().to_string(),
                Some(crate::kind::ItemKind::Resource),
            ))
        } else if let Some(reference) = inner.strip_prefix("path:") {
            let reference = reference.trim();
            // `{{path:kind:name}}` narrows by kind; a `kind` that does not parse
            // means `resolve_token` fails immediately with `Bad(NoMatch)` (see
            // `paths.rs`) rather than falling back to treating the whole
            // reference as a plain name. This scanner instead reports the whole
            // reference text as the referent name: it will not match any real
            // sibling either (a colon is not a legal item name), so both paths
            // agree the token cannot resolve -- only the internal rationale for
            // "why not" differs, which is cosmetic for this scanner's purpose.
            match reference.split_once(':') {
                Some((k, n)) => match crate::kind::ItemKind::parse(k) {
                    Some(kind) => Some((n.trim().to_string(), Some(kind))),
                    None => Some((reference.to_string(), None)),
                },
                None => Some((reference.to_string(), None)),
            }
        } else {
            None
        };
        match parsed {
            Some((name, kind)) => {
                if seen.insert(token) {
                    let token = token.to_string();
                    out.push(SiblingRef { token, name, kind });
                }
                at = close + 2;
            }
            // Not a reference: resume just past the `{{`, not past the span, so
            // a token opening inside it is still seen -- the same passthrough
            // rule `expand_paths` follows.
            None => at = open + 2,
        }
    }
    out
}

/// Find sibling names referenced in bare prose (outside any `{{...}}` token).
///
/// Heuristic and advisory: used to warn when a source is about to be prefixed
/// but references siblings without the token that would keep them resolvable.
/// A sibling name that already appears inside any token kind (`{{ns:}}`,
/// `{{tools:}}`, `{{path:}}`, `{{self}}`) is correctly guarded and is NOT
/// reported; only names in genuinely bare prose are flagged.
///
/// Structure-aware (NS-55): reads the same [`Structure`] map `templatize` and
/// `scan_ns_refs` read, through the same [`is_wrappable_mention`] predicate
/// `templatize` wraps with, so a mention inside a code span, a fenced or
/// indented code block, link syntax, or a path-adjacent position is never
/// reported (it was never a real reference there), while a mention in prose or
/// in a frontmatter field other than `name:` is (NS-56) -- exactly the set
/// `templatize` can wrap, so `--fix` clears every mention this reports instead
/// of leaving some of them permanently unclearable (NS-48).
///
/// `content` need not be markdown (a script, data): [`Structure`] still reads
/// it as a CommonMark document, which is a heuristic parse rather than a
/// meaningful one for such a file, but it only ever suppresses a report (an
/// indented line reads as code), never adds a false one, so applying it to any
/// text file moves in the right direction rather than the wrong one.
pub fn unguarded_refs(content: &str, siblings: &HashSet<String>) -> Vec<String> {
    let scan = MentionScan::new(content, siblings);
    let mut found: Vec<String> = Vec::new();
    let mut word: Option<usize> = None;
    let mut before: Option<char> = None;
    let mut i = 0usize;
    while i < content.len() {
        let rest = &content[i..];
        // An existing `{{...}}` span is not a bare mention: skip it whole,
        // exactly as `templatize` does, so a name already inside any token kind
        // is never reported (it is correctly guarded, whatever the token).
        if rest.starts_with("{{") {
            scan.note_mention(word.take(), i, before, None, &mut found);
            let Some(close) = rest.find("}}") else {
                break;
            };
            i += close + 2;
            before = Some('}');
            continue;
        }
        let c = rest.chars().next().expect("non-empty remainder");
        if is_word_char(c) {
            word.get_or_insert(i);
            i += c.len_utf8();
            continue;
        }
        scan.note_mention(word.take(), i, before, Some(c), &mut found);
        before = Some(c);
        i += c.len_utf8();
    }
    scan.note_mention(word.take(), content.len(), before, None, &mut found);
    found.sort();
    found.dedup();
    found
}

impl MentionScan<'_> {
    /// Record the word spanning `[start, end)` of the content when it is a
    /// bare sibling mention ([`is_wrappable_mention`]).
    fn note_mention(
        &self,
        start: Option<usize>,
        end: usize,
        before: Option<char>,
        after: Option<char>,
        found: &mut Vec<String>,
    ) {
        let Some(start) = start else { return };
        let word = &self.content[start..end];
        if is_wrappable_mention(&self.doc, start, word, self.siblings, before, after) {
            found.push(word.to_string());
        }
    }
}

fn whole_word_present(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    let mut start = 0;
    while let Some(i) = haystack[start..].find(needle) {
        let idx = start + i;
        let before = haystack[..idx].chars().next_back();
        let after = haystack[idx + needle.len()..].chars().next();
        if !before.is_some_and(is_word_char) && !after.is_some_and(is_word_char) {
            return true;
        }
        start = idx + needle.len();
    }
    false
}

#[cfg(test)]
mod tests;
