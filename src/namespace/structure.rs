//! Markdown structure: the byte map of what is prose, code, link syntax, or frontmatter, and the `{{ns:}}` token scan that reads it.

/// The structural context a `{{ns:}}` token sits in, for flagging misplaced ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NsContext {
    /// Natural-language prose: the only place a name reference belongs.
    Prose,
    /// Inside a fenced ```` ``` ```` code block.
    CodeBlock,
    /// Inside an inline `code span`.
    CodeSpan,
    /// Abutting a path separator (`/` or `~`).
    Path,
    /// The frontmatter `name:` field (an item namespacing its own name).
    FrontmatterName,
}

impl NsContext {
    /// Whether a name token here is misplaced (anything but prose; NS-24).
    pub fn is_misplaced(self) -> bool {
        !matches!(self, NsContext::Prose)
    }
}

/// One `{{ns:name}}` token found in `content`, with its context and byte span.
#[derive(Debug, Clone)]
pub struct NsRef {
    pub name: String,
    pub context: NsContext,
    pub start: usize,
    pub end: usize,
}

/// What one byte of a markdown document is, structurally (NS-46, NS-47, NS-49).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Cell {
    /// Natural-language prose: the only place a name reference belongs, and the
    /// only place wrapping may create one.
    Prose,
    /// Content of a code block, fenced or indented, wherever it sits (top level,
    /// inside a list item, inside a blockquote).
    Code,
    /// Inside an inline code span.
    Span,
    /// Link syntax: everything a link or an image is made of except its visible
    /// text -- the destination, the title, the reference label, and the whole of
    /// a link reference definition (NS-52). Rewriting any of it edits markdown
    /// syntax rather than prose, so wrapping never touches it.
    LinkSyntax,
    /// The frontmatter `name:` field.
    FmName,
    /// The *value* of the frontmatter `description:` field: the one frontmatter
    /// field that is free prose rather than machine-read structure, so the one
    /// wrapping may rewrite (NS-56).
    FmDescription,
    /// Any other frontmatter content: another field's key or value, the
    /// `description:` key itself, or a line with no `key:` at all. A token here
    /// is a reference (prose), but the field is structure mind or the harness
    /// parses out of the *source* file -- `requires:` is a list of item refs
    /// (DEP-4), `build:`/`install:`/`bin:` are shell commands (TOOL-6..) --
    /// and nothing ever expands a token there, so wrapping must never create
    /// one (NS-56).
    FmOther,
    /// Structure carrying no scannable content: a frontmatter delimiter, a code
    /// fence delimiter (info string included), or a container marker prefixing
    /// code-block content. A token here is not a reference and is not reported.
    Skip,
}

/// The structure of a markdown document as a byte map: what every byte of it is
/// (NS-46, NS-47, NS-49, NS-50, NS-52).
///
/// Derived from one CommonMark parse of the document (`pulldown-cmark`), which
/// is what makes this a lookup rather than a re-derivation of markdown's block
/// and inline rules: a code block's own event range is structure, the text
/// events inside it are code, and every inline-code event is a span. A link's
/// own event range is syntax and the text events inside it are its visible
/// prose (NS-52). Everything the parse claims as neither code nor link syntax is
/// prose. The leading `--- ... ---` frontmatter block is not CommonMark, so it
/// is marked by a pre-pass and the parse runs over the body after it (NS-47).
///
/// [`scan_ns_refs`] and [`super::templatize`] both read this one map, so un-wrapping
/// and wrapping cannot disagree about what is code (NS-51).
pub(super) struct Structure {
    /// One entry per byte of the document, in order.
    cells: Vec<Cell>,
}

impl Structure {
    pub(super) fn new(content: &str) -> Self {
        let mut cells = vec![Cell::Prose; content.len()];
        let body = mark_frontmatter(content, &mut cells);
        // Tables are the one non-CommonMark construct mind's own items rely on,
        // and each cell is its own inline run, so a stray backtick in one cell
        // cannot open a span that closes in the next row.
        let opts = pulldown_cmark::Options::ENABLE_TABLES;
        let parser = pulldown_cmark::Parser::new_ext(&content[body..], opts);
        // A link reference definition (`[label]: url "title"`) is resolved during
        // parsing and emits no event, so its span is read off the parser's own
        // definition table rather than from the event stream (NS-52).
        let refdefs: Vec<std::ops::Range<usize>> = parser
            .reference_definitions()
            .iter()
            .map(|(_, def)| (def.span.start + body)..(def.span.end + body))
            .collect();
        for range in refdefs {
            fill(&mut cells, range, Cell::LinkSyntax);
        }
        let mut depth = 0usize;
        // One entry per open link or image, `true` when that link's visible text
        // doubles as its label or its destination (NS-52).
        let mut links: Vec<bool> = Vec::new();
        for (event, range) in parser.into_offset_iter() {
            let range = (range.start + body)..(range.end + body);
            match event {
                // The whole block is structure to begin with (its delimiters and
                // any container markers); the text events inside it fill the
                // content back in below.
                pulldown_cmark::Event::Start(pulldown_cmark::Tag::CodeBlock(_)) => {
                    fill(&mut cells, range, Cell::Skip);
                    depth += 1;
                }
                pulldown_cmark::Event::End(pulldown_cmark::TagEnd::CodeBlock) => {
                    depth = depth.saturating_sub(1);
                }
                // The whole link is syntax to begin with -- brackets, label,
                // destination, title; the text events inside it fill the visible
                // text back in as prose below, unless that text is itself the
                // label or the destination (NS-52).
                pulldown_cmark::Event::Start(
                    pulldown_cmark::Tag::Link { link_type, .. }
                    | pulldown_cmark::Tag::Image { link_type, .. },
                ) => {
                    fill(&mut cells, range, Cell::LinkSyntax);
                    links.push(text_doubles_as_syntax(link_type));
                }
                pulldown_cmark::Event::End(
                    pulldown_cmark::TagEnd::Link | pulldown_cmark::TagEnd::Image,
                ) => {
                    links.pop();
                }
                pulldown_cmark::Event::Text(_) if depth > 0 => {
                    fill(&mut cells, range, Cell::Code);
                }
                pulldown_cmark::Event::Text(_)
                    if !links.is_empty() && links.iter().all(|opaque| !opaque) =>
                {
                    fill(&mut cells, range, Cell::Prose);
                }
                pulldown_cmark::Event::Code(_) => fill(&mut cells, range, Cell::Span),
                // An HTML tag (or comment) is markup, not prose: an attribute
                // value is a destination or an identifier, like link syntax
                // (NS-52). Text between tags stays prose.
                pulldown_cmark::Event::Html(_) | pulldown_cmark::Event::InlineHtml(_) => {
                    let bytes = content.as_bytes();
                    let mut i = range.start;
                    while let Some(open) = bytes[i..range.end].iter().position(|&b| b == b'<') {
                        let start = i + open;
                        let end = bytes[start..range.end]
                            .iter()
                            .position(|&b| b == b'>')
                            .map_or(range.end, |close| start + close + 1);
                        fill(&mut cells, start..end, Cell::LinkSyntax);
                        i = end;
                    }
                }
                _ => {}
            }
        }
        Structure { cells }
    }

    /// What the byte at `pos` is. Past the end of the document (only reachable
    /// from an empty word) it is prose, which wraps nothing.
    pub(super) fn at(&self, pos: usize) -> Cell {
        self.cells.get(pos).copied().unwrap_or(Cell::Prose)
    }

    /// The context of a `{{ns:}}` token spanning `[start, end)`, or `None` when
    /// the position carries no scannable content (a delimiter line).
    fn context(&self, content: &str, start: usize, end: usize) -> Option<NsContext> {
        Some(match self.at(start) {
            Cell::Skip => return None,
            Cell::FmName => NsContext::FrontmatterName,
            // A token in any other frontmatter field is an ordinary reference.
            Cell::FmDescription | Cell::FmOther => NsContext::Prose,
            Cell::Code => NsContext::CodeBlock,
            Cell::Span => NsContext::CodeSpan,
            // A destination, a label, or a title is a path or an identifier, not
            // prose: the same class of misplacement as a token beside a path
            // separator, and reported as one (NS-52).
            Cell::LinkSyntax => NsContext::Path,
            Cell::Prose if path_adjacent(content, start, end) => NsContext::Path,
            Cell::Prose => NsContext::Prose,
        })
    }
}

/// Whether a link of this type has visible text that is also its reference label
/// or its destination, so rewriting the text breaks the link (NS-52).
///
/// A shortcut (`[label]`) or collapsed (`[label][]`) link resolves by its own
/// text, and an autolink (`<https://x/y>`, `<a@b.c>`) renders its destination as
/// its text. An inline (`[text](url)`) or full reference (`[text][label]`) link
/// keeps the two apart, so its text is ordinary prose and stays wrappable.
pub(super) fn text_doubles_as_syntax(link_type: pulldown_cmark::LinkType) -> bool {
    use pulldown_cmark::LinkType as L;
    matches!(
        link_type,
        L::Shortcut
            | L::ShortcutUnknown
            | L::Collapsed
            | L::CollapsedUnknown
            | L::Autolink
            | L::Email
            | L::WikiLink { .. }
    )
}

/// Set every byte of `range` to `cell`, clamped to the map.
pub(super) fn fill(cells: &mut [Cell], range: std::ops::Range<usize>, cell: Cell) {
    let end = range.end.min(cells.len());
    if range.start < end {
        cells[range.start..end].fill(cell);
    }
}

/// Mark the leading `--- ... ---` frontmatter block, returning the byte offset
/// the markdown body starts at (0 when the document has no frontmatter).
///
/// Frontmatter is not CommonMark -- to a parser the opening `---` is a thematic
/// break and the closing one a setext underline -- so it is read here instead,
/// exactly as before: the block opens only on the document's first line, its
/// delimiters carry no content, a `name:` field is the item's own identity
/// (NS-24), and an unterminated block runs to the end of the document.
///
/// A leading UTF-8 BOM is stripped before the delimiter check, exactly as
/// `frontmatter.rs` strips it (DSC-23). A BOM-prefixed item file is one mind
/// discovers and installs normally, so its frontmatter has to be visible here
/// too; without the strip the opening `---` fails the check, the whole file
/// parses as CommonMark, and the block's fields read as prose that wrapping
/// rewrites (NS-47). The BOM is marked with the opening delimiter, and every
/// offset returned or recorded stays document-global.
pub(super) fn mark_frontmatter(content: &str, cells: &mut [Cell]) -> usize {
    /// The one frontmatter key whose value is free prose (NS-56).
    const DESCRIPTION_KEY: &str = "description:";
    let bom = if content.starts_with('\u{feff}') {
        '\u{feff}'.len_utf8()
    } else {
        0
    };
    // A BOM is never part of the body, whether or not frontmatter follows it.
    // Returning 0 here would hand `U+FEFF` to the parser on line one, and it is
    // not whitespace in CommonMark, so it displaces that line's block structure:
    // a first-line fence stops opening, its closer reads as an opener, and the
    // rest of the file is a code block (NS-47).
    fill(cells, 0..bom, Cell::Skip);
    let mut lines = content[bom..].split_inclusive('\n');
    let Some(first) = lines.next() else {
        return bom;
    };
    if first.trim() != "---" {
        return bom;
    }
    fill(cells, 0..bom + first.len(), Cell::Skip);
    let mut offset = bom + first.len();
    for raw in lines {
        let line = raw.strip_suffix('\n').unwrap_or(raw);
        let end = offset + raw.len();
        if line.trim() == "---" {
            fill(cells, offset..end, Cell::Skip);
            return end;
        }
        // NS-56: `description:` is the one frontmatter field that is free prose,
        // so its *value* is the one frontmatter region wrapping may rewrite. Its
        // key is not (a source with a sibling literally named `description`
        // would otherwise have the key itself wrapped, breaking the field), and
        // neither is any other line: `requires:`, `build:`, `install:`, `bin:`,
        // `link:` and every harness-owned field are structure parsed out of this
        // source file, where no token is ever expanded.
        //
        // The classifier below is line-shape-based (does this line's trimmed
        // text start with `name:` / `description:`), not YAML-nesting-aware: it
        // does not track indentation depth, so a `name:`/`description:`-shaped
        // line that is actually a continuation of a folded/literal block
        // scalar (`>-`/`|-`) or a nested mapping key under some other field
        // would still classify by its own text. Every frontmatter field mind's
        // own convention uses is flat, so this holds in practice; a nested
        // document is outside what this scanner is built to read (a real YAML
        // parser would be needed for that), and this classifier only ever
        // widens or narrows a *wrappable* range, never expands a token, so a
        // false positive here is at most an over-eager `--fix` suggestion, not
        // a install-time defect.
        let trimmed = line.trim_start();
        if trimmed.starts_with("name:") {
            fill(cells, offset..end, Cell::FmName);
        } else if trimmed.starts_with(DESCRIPTION_KEY) {
            let indent = line.len() - trimmed.len();
            let value_start = offset + indent + DESCRIPTION_KEY.len();
            fill(cells, offset..value_start, Cell::FmOther);
            fill(cells, value_start..end, Cell::FmDescription);
        } else {
            fill(cells, offset..end, Cell::FmOther);
        }
        offset = end;
    }
    content.len()
}

/// True when the token spanning `[start, end)` of `content` abuts a path
/// separator.
pub(super) fn path_adjacent(content: &str, start: usize, end: usize) -> bool {
    let before = content[..start].chars().next_back();
    let after = content[end..].chars().next();
    matches!(before, Some('/') | Some('~')) || matches!(after, Some('/'))
}

/// Find every `{{ns:name}}` token in `content`, each with its structural context
/// (NS-24) and byte span. Reads the document's structure once (NS-46/NS-47) so a
/// token can be classified as misplaced (in code, a path, or `name:`).
///
/// The scan is document-wide, matching [`super::expand`]: the opener is `{{ns:`, the
/// name runs to the next `}}` with whitespace trimmed, and an unterminated token
/// stops the scan (NS-15). A token on a delimiter line carries no reference and
/// is not reported (NS-47).
pub fn scan_ns_refs(content: &str) -> Vec<NsRef> {
    const OPEN: &str = "{{ns:";
    let mut out = Vec::new();
    let doc = Structure::new(content);
    let mut from = 0usize;
    while let Some(rel) = content[from..].find(OPEN) {
        let start = from + rel;
        let after = &content[start + OPEN.len()..];
        let Some(erel) = after.find("}}") else { break };
        let end = start + OPEN.len() + erel + 2;
        let name = after[..erel].trim();
        if !name.is_empty()
            && let Some(context) = doc.context(content, start, end)
        {
            out.push(NsRef {
                name: name.to_string(),
                context,
                start,
                end,
            });
        }
        from = end;
    }
    out
}

/// Un-wrap misplaced `{{ns:name}}` tokens (NS-24) back to the bare `name`. With
/// `all_code` false, only non-prose tokens are un-wrapped; with it true, every
/// token is un-wrapped. Returns the new content and the count.
///
/// `review --fix` (NS-54) only ever calls this with `all_code = false`, and
/// only on a markdown file ([`super::is_markdown`]): a token has no reportable
/// "misplaced" reading outside markdown, since none expands there at all, so
/// `--fix` reports it instead of rewriting (see `review/checks.rs`). The `all_code`
/// parameter stays for callers that do want to unwrap every token in a
/// known-all-code text uniformly.
pub fn unwrap_misplaced(content: &str, all_code: bool) -> (String, usize) {
    let mut out = String::with_capacity(content.len());
    let mut last = 0;
    let mut count = 0;
    for r in scan_ns_refs(content) {
        if all_code || r.context.is_misplaced() {
            out.push_str(&content[last..r.start]);
            out.push_str(&r.name);
            last = r.end;
            count += 1;
        }
    }
    out.push_str(&content[last..]);
    (out, count)
}
