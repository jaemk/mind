//! Minimal reader for a workflow's `export const meta = { ... }` block.
//!
//! A workflow is a `.js` file (workflows.md WF-1), so it carries no YAML
//! frontmatter and `frontmatter.rs` has nothing to read. The metadata mind
//! wants lives in the object literal the harness requires at the top of the
//! file, so this is the same idea as the frontmatter reader applied to a
//! different syntax: scan for a few top-level string keys rather than pull in a
//! JavaScript parser.
//!
//! It reads exactly three keys, all optional: `name`, `description`, and
//! `whenToUse` (WF-5). Everything else in the object is skipped over, including
//! the nested `phases` array a real workflow carries.
//!
//! This is deliberately NOT a JavaScript parser, and the harness's own reader is
//! the authority on what actually loads (WF-5): it parses to an AST and admits a
//! narrower literal form than this accepts. A disagreement in either direction
//! changes only the description mind displays and the WF-30 finding, never
//! whether a file installs, so this reader never fails. Where it cannot read a
//! value it yields `None`.
//!
//! What it does handle:
//! - The `export const meta = {` opening, with any whitespace or comment
//!   (`//` and `/* */`) between the tokens.
//! - Keys written bare (`name:`) or quoted (`'name':`).
//! - String values in single quotes, double quotes, or an uninterpolated
//!   backtick template. A template containing `${` is skipped through its own
//!   closing backtick, nested templates included: the harness rejects it, and
//!   mind is not going to evaluate it.
//! - Backslash escapes in a string value: `\\`, `\'`, `\"`, `` \` ``, `\n`,
//!   `\r`, `\t`, `\b`, `\f`, `\v`, `\0`, `\xHH`, `\uHHHH` (a surrogate pair
//!   combines; a lone surrogate is U+FFFD), `\u{H...}`, and a backslash before
//!   a line break (a line continuation, which contributes nothing). Any other
//!   escape, including a malformed `\x` or `\u`, yields the escaped character
//!   itself, so `\d` reads as `d`.
//! - Any non-string value (a number, an array, a nested object, a call), by
//!   skipping to the next top-level comma. A `name` key nested inside `phases`
//!   is therefore invisible: only depth-1 keys are read.
//!
//! Values are returned exactly as written, untrimmed and with an empty string
//! kept as `Some("")`. Deciding that an empty `name` is a defect is WF-30's job
//! and an empty `description` is the catalog's; conflating either with "absent"
//! here would throw away the distinction before its reader sees it.
//!
//! The consumers are the catalog scan (WF-4, WF-51) and `workflow::check`, which
//! turns what is read here into the WF-24, WF-29, and WF-30 reports.

use std::path::Path;

use crate::error::{MindError, Result};

/// The three fields mind reads out of a workflow's `meta` object (WF-5). Every
/// field is absent unless the object declared it with a readable string value.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct WorkflowMeta {
    /// `meta.name`: the name the harness resolves the workflow by (WF-20),
    /// which is not necessarily the item's name (WF-21, WF-24).
    pub name: Option<String>,
    /// `meta.description`: the item's description (WF-4).
    pub description: Option<String>,
    /// `meta.whenToUse`: a second description field no other kind has,
    /// surfaced beside the description (WF-51).
    pub when_to_use: Option<String>,
}

impl WorkflowMeta {
    /// Whether no field was read at all: an unreadable `meta`, or one declaring
    /// none of the three keys with a string value. The WF-30 "no readable
    /// `meta`" condition.
    pub fn is_empty(&self) -> bool {
        self.name.is_none() && self.description.is_none() && self.when_to_use.is_none()
    }
}

/// Read a workflow file's `meta`, size-capped like every other metadata read
/// (DSC-91).
///
/// Only the size cap is an error, matching [`crate::discovery::frontmatter::text_capped`].
/// An absent, unreadable, or non-UTF-8 file yields an empty [`WorkflowMeta`],
/// because a reader that cannot read is exactly the "yields nothing" case WF-5
/// describes, not a reason to fail a scan.
///
/// The cap is a *configured* value (DSC-103), defaulting to 8 MiB against the
/// harness's 512 KiB workflow limit (WF-7): at the default every loadable
/// workflow is read whole and a file that trips it is 16x past the point where
/// the harness would have skipped it anyway, but an operator may lower it below
/// the harness's own limit, where a perfectly loadable workflow trips it. That
/// is why the error is passed up rather than folded into an empty `meta` here:
/// the caller (`workflow::check::read`) keeps it apart from "the file declares
/// nothing" and reports it as mind's own cap (WF-56), since only the caller
/// knows the difference matters.
pub fn file_meta(file: &Path) -> Result<WorkflowMeta> {
    match crate::limits::read_capped_metadata(file) {
        Ok(text) => Ok(parse(&text)),
        Err(err @ MindError::MetadataTooLarge { .. }) => Err(err),
        Err(_) => Ok(WorkflowMeta::default()),
    }
}

/// Extract `name`, `description`, and `whenToUse` from the `export const meta`
/// object literal in `text`. Yields an empty [`WorkflowMeta`] when there is no
/// such declaration or its initializer is not an object literal.
///
/// A UTF-8 BOM at the start of the text is stripped first, as the frontmatter
/// reader does (DSC-23).
pub fn parse(text: &str) -> WorkflowMeta {
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let mut cur = Cursor { s: text, i: 0 };
    match cur.seek_meta_object() {
        true => cur.read_meta_object(),
        false => WorkflowMeta::default(),
    }
}

/// A cursor over the file, with just enough JavaScript awareness to skip what
/// must be skipped: whitespace, comments, and string literals.
///
/// It walks the `&str` itself, holding a BYTE offset that always sits on a
/// character boundary (every advance moves by a whole character). Collecting a
/// `Vec<char>` first would cost four bytes per character of a file whose size
/// is bounded only by the configured metadata cap (DSC-103), which may be
/// `unlimited`; this way the scan allocates nothing at all.
struct Cursor<'a> {
    s: &'a str,
    i: usize,
}

impl<'a> Cursor<'a> {
    fn rest(&self) -> &'a str {
        // The offset is only ever advanced by whole characters, so this never
        // splits one; `get` rather than indexing keeps that a `None` instead of
        // a panic if it ever stopped being true.
        self.s.get(self.i..).unwrap_or("")
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn peek_at(&self, offset: usize) -> Option<char> {
        self.rest().chars().nth(offset)
    }

    /// Step over exactly one character, whatever its width. Every advance in
    /// this reader goes through here (or through a reader that ends on a
    /// boundary), which is what keeps [`Cursor::i`] on one.
    fn advance(&mut self) {
        if let Some(c) = self.peek() {
            self.i += c.len_utf8();
        }
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek();
        if let Some(c) = c {
            self.i += c.len_utf8();
        }
        c
    }

    fn eof(&self) -> bool {
        self.i >= self.s.len()
    }

    /// Skip whitespace and both comment forms, reporting whether any of it
    /// crossed a line break (which is a statement boundary for
    /// [`Cursor::seek_meta_object`]). An unterminated `/*` runs to end of file,
    /// which is what a JavaScript tokenizer does before erroring.
    fn skip_trivia(&mut self) -> bool {
        let mut newline = false;
        loop {
            match self.peek() {
                Some(c) if c.is_whitespace() => {
                    newline |= c == '\n';
                    self.advance();
                }
                Some('/') if self.peek_at(1) == Some('/') => {
                    while let Some(c) = self.bump() {
                        if c == '\n' {
                            newline = true;
                            break;
                        }
                    }
                }
                Some('/') if self.peek_at(1) == Some('*') => {
                    self.i += 2;
                    while !self.eof() {
                        if self.peek() == Some('*') && self.peek_at(1) == Some('/') {
                            self.i += 2;
                            break;
                        }
                        newline |= self.peek() == Some('\n');
                        self.advance();
                    }
                }
                _ => return newline,
            }
        }
    }

    /// Read an identifier, or `None` if the cursor is not on one. JavaScript
    /// identifiers may start with `$` or `_`; the exact Unicode identifier rules
    /// do not matter here, since the only identifiers this reader compares
    /// against are ASCII.
    fn read_ident(&mut self) -> Option<&'a str> {
        let start = self.i;
        match self.peek() {
            Some(c) if c.is_alphanumeric() || c == '_' || c == '$' => {}
            _ => return None,
        }
        while let Some(c) = self.peek() {
            if c.is_alphanumeric() || c == '_' || c == '$' {
                self.i += c.len_utf8();
            } else {
                break;
            }
        }
        self.s.get(start..self.i)
    }

    /// Read a string literal, consuming it either way. Yields `None` for an
    /// interpolated template (the harness rejects those) and for an unterminated
    /// literal, in both cases after consuming what is there so the caller does
    /// not re-read it as code.
    fn read_string(&mut self) -> Option<String> {
        let quote = match self.peek() {
            Some(c @ ('\'' | '"' | '`')) => c,
            _ => return None,
        };
        self.advance();
        let mut out = String::new();
        let mut terminated = false;
        while let Some(c) = self.bump() {
            match c {
                c if c == quote => {
                    terminated = true;
                    break;
                }
                '\\' => match self.bump() {
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some('b') => out.push('\u{8}'),
                    Some('f') => out.push('\u{c}'),
                    Some('v') => out.push('\u{b}'),
                    Some('0') => out.push('\0'),
                    Some('x') => match self.read_hex_digits(2) {
                        Some(v) => out.push(char::from_u32(v).unwrap_or('\u{FFFD}')),
                        None => out.push('x'),
                    },
                    Some('u') => match self.read_unicode_escape() {
                        Some(ch) => out.push(ch),
                        None => out.push('u'),
                    },
                    // A line continuation: the escaped line break is dropped.
                    Some('\r') => {
                        if self.peek() == Some('\n') {
                            self.advance();
                        }
                    }
                    Some('\n' | '\u{2028}' | '\u{2029}') => {}
                    Some(other) => out.push(other),
                    None => break,
                },
                // An interpolated template is not a value: skip the rest of
                // it, interpolations and nested templates included.
                '$' if quote == '`' && self.peek() == Some('{') => {
                    self.advance();
                    self.skip_template_tail();
                    return None;
                }
                c => out.push(c),
            }
        }
        if !terminated {
            return None;
        }
        Some(out)
    }

    /// Skip the rest of a template literal, the cursor sitting just inside a
    /// `${`, through the template's closing backtick (WF-57). Inside an
    /// interpolation, strings, comments and braces are code, and a backtick
    /// opens a nested template, so a backtick in a string there (a code fence
    /// in a prompt) does not close the outer template. The nesting is kept on
    /// a heap stack, not recursed into, so no file can overflow the call
    /// stack. An unterminated template runs to end of file.
    fn skip_template_tail(&mut self) {
        /// Template text, or the code of an interpolation with its count of
        /// open braces.
        enum Frame {
            Text,
            Code(usize),
        }
        let mut stack = vec![Frame::Text, Frame::Code(0)];
        while let Some(top) = stack.last_mut() {
            match top {
                Frame::Text => match self.bump() {
                    None => return,
                    Some('\\') => self.advance(),
                    Some('`') => {
                        stack.pop();
                    }
                    Some('$') if self.peek() == Some('{') => {
                        self.advance();
                        stack.push(Frame::Code(0));
                    }
                    Some(_) => {}
                },
                Frame::Code(depth) => {
                    self.skip_trivia();
                    match self.peek() {
                        None => return,
                        Some('\'' | '"') => {
                            let _ = self.read_string();
                        }
                        Some('{') => {
                            *depth += 1;
                            self.advance();
                        }
                        Some('}') if *depth > 0 => {
                            *depth -= 1;
                            self.advance();
                        }
                        Some('}') => {
                            self.advance();
                            stack.pop();
                        }
                        Some('`') => {
                            self.advance();
                            stack.push(Frame::Text);
                        }
                        Some(_) => self.advance(),
                    }
                }
            }
        }
    }

    /// Consume exactly `n` hex digits and return their value, or consume
    /// nothing and return `None` if the next `n` characters are not all hex.
    fn read_hex_digits(&mut self, n: usize) -> Option<u32> {
        let digits = self.rest().get(..n)?;
        if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let v = u32::from_str_radix(digits, 16).ok()?;
        self.i += n;
        Some(v)
    }

    /// The rest of a `\u` escape, the cursor sitting after the `u`: either
    /// `XXXX` or `{X...}` (at most U+10FFFF). A high surrogate followed by a
    /// `\uXXXX` low surrogate combines into one character; a lone surrogate is
    /// U+FFFD. A malformed escape consumes nothing and yields `None`.
    fn read_unicode_escape(&mut self) -> Option<char> {
        if self.peek() == Some('{') {
            let rest = self.rest();
            // `{` + at most 8 digits + `}`: look no further, so a file full of
            // unclosed `\u{` stays linear.
            let close = rest.bytes().take(10).position(|b| b == b'}')?;
            let digits = &rest[1..close];
            if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            let ch = u32::from_str_radix(digits, 16)
                .ok()
                .and_then(char::from_u32)?;
            self.i += close + 1;
            return Some(ch);
        }
        let unit = self.read_hex_digits(4)?;
        if !(0xD800..0xDC00).contains(&unit) {
            return Some(char::from_u32(unit).unwrap_or('\u{FFFD}'));
        }
        // A high surrogate: combine with a following `\uDC00`-`\uDFFF`.
        if self.rest().starts_with("\\u") {
            let save = self.i;
            self.i += 2;
            if let Some(low) = self.read_hex_digits(4)
                && (0xDC00..0xE000).contains(&low)
            {
                let cp = 0x10000 + ((unit - 0xD800) << 10) + (low - 0xDC00);
                return Some(char::from_u32(cp).unwrap_or('\u{FFFD}'));
            }
            self.i = save;
        }
        Some('\u{FFFD}')
    }

    /// Advance to the `{` of the `export const meta` initializer, consuming it.
    /// Returns `false` if the file has no such declaration.
    ///
    /// The match is on the identifier sequence `export`, `const`, `meta`, so
    /// whitespace and comments between the tokens are immaterial and the
    /// identifier `metadata` does not match `meta`. Scanning skips strings and
    /// comments, so the same three words inside a prompt do not trip it.
    ///
    /// spec: WF-57 -- the triple has to be at STATEMENT POSITION: the `export`
    /// must be the first token of a statement (start of file, or after `;`,
    /// `}`, or a line break) at bracket depth 0, and nothing but trivia may
    /// come between the three words. Without that, `export`, `const` and `meta`
    /// were matched as a sequence of identifiers with all punctuation between
    /// them skipped, so the member expression
    ///
    /// ```js
    /// shim.export.const.meta = { name: 'decoy' }
    /// ```
    ///
    /// matched, and matched FIRST -- the scan stops at the first hit, so a
    /// decoy like that hid the real declaration below it and mind reported a
    /// `meta.name` the harness never sees. Both halves of the rule are load
    /// bearing: `.` is what a member expression has instead of a boundary, and
    /// the depth test keeps a `meta` declared inside a block or a call from
    /// standing in for the module-level one the harness reads.
    ///
    /// spec: WF-57 -- regex literals are skipped whole, so their contents never
    /// move the bracket count or open a string. A `/` is a regex opener only in
    /// EXPRESSION-START position, the place a JavaScript tokenizer expects an
    /// operand: the start of the file, after a line break at depth 0, after one
    /// of the punctuators `= ( , : [ ! & | ? ; { } ~ + - * % < > ^ /`, a prefix
    /// `++`/`--`, or after one of the keywords `return typeof instanceof in of
    /// new delete void throw case do else yield await`. After any other
    /// identifier, a number, a string or template, `)`, `]`, or a postfix
    /// `++`/`--`, a `/` is the division operator. Inside the literal a
    /// backslash escapes the next character and a `[ ... ]` class hides a `/`;
    /// an unescaped `/` outside a class closes it and its flags are skipped. An
    /// unterminated literal stops at the line break (or end of file) that ends
    /// it. Without this, `/[{]/` left the count one bracket high for the rest
    /// of the file (hiding the real declaration), `/}/` inside a block closed
    /// the block early (exposing a nested one), and `` /`/ `` opened a template
    /// that swallowed the real declaration while a decoy spelled inside the
    /// "template" text was read as code.
    fn seek_meta_object(&mut self) -> bool {
        /// How much of `export const meta` has been matched, contiguously.
        #[derive(PartialEq)]
        enum Seen {
            Nothing,
            Export,
            ExportConst,
        }
        let mut seen = Seen::Nothing;
        // Statement position: the start of the file is one.
        let mut at_statement = true;
        // Bracket nesting. Saturating, so an unbalanced closer in a file mind
        // is not parsing cannot push the scan below zero and lock it out of
        // ever matching.
        let mut depth: usize = 0;
        // Expression-start position: whether a `/` here opens a regex literal
        // rather than dividing. The start of the file is one.
        let mut expr_start = true;
        // Whether the previous token was a `.`: the word after it is a property
        // name, never a keyword, so `obj.return / 2` still divides.
        let mut after_dot = false;
        loop {
            if self.skip_trivia() && depth == 0 {
                // A line break at depth 0 ends a statement (JavaScript's own
                // automatic semicolon insertion reads it the same way), but it
                // does not interrupt the triple: `export /* c */ const\n meta`
                // is one declaration.
                at_statement = true;
                expr_start = true;
            }
            let Some(c) = self.peek() else { return false };
            let was_dot = std::mem::take(&mut after_dot);
            if c == '\'' || c == '"' || c == '`' {
                let _ = self.read_string();
                seen = Seen::Nothing;
                at_statement = false;
                expr_start = false;
                continue;
            }
            // Comments were consumed by `skip_trivia`, so a `/` here is either
            // a regex opener or the division operator.
            if c == '/' && expr_start {
                self.skip_regex();
                seen = Seen::Nothing;
                at_statement = false;
                expr_start = false;
                continue;
            }
            // `++` / `--` leave the position as it was: prefix (at expression
            // start) is followed by an operand, postfix (after one) by an
            // operator. Read singly, the second `+` would flag a postfix
            // `a++ / b` as a regex opener.
            if (c == '+' || c == '-') && self.peek_at(1) == Some(c) {
                self.advance();
                self.advance();
                seen = Seen::Nothing;
                at_statement = false;
                continue;
            }
            let Some(word) = self.read_ident() else {
                expr_start = matches!(
                    c,
                    '=' | '('
                        | ','
                        | ':'
                        | '['
                        | '!'
                        | '&'
                        | '|'
                        | '?'
                        | ';'
                        | '{'
                        | '}'
                        | '~'
                        | '+'
                        | '-'
                        | '*'
                        | '%'
                        | '<'
                        | '>'
                        | '^'
                        | '/'
                );
                match c {
                    '(' | '[' | '{' => {
                        depth += 1;
                        at_statement = false;
                    }
                    ')' | ']' => {
                        depth = depth.saturating_sub(1);
                        at_statement = false;
                    }
                    // A closing brace ends a block or an object; either way the
                    // next token starts a statement.
                    '}' => {
                        depth = depth.saturating_sub(1);
                        at_statement = depth == 0;
                    }
                    ';' => at_statement = depth == 0,
                    _ => at_statement = false,
                }
                seen = Seen::Nothing;
                after_dot = c == '.';
                self.advance();
                continue;
            };
            // A number reads as an identifier here too, and is an operand.
            expr_start = !was_dot
                && matches!(
                    word,
                    "return"
                        | "typeof"
                        | "instanceof"
                        | "in"
                        | "of"
                        | "new"
                        | "delete"
                        | "void"
                        | "throw"
                        | "case"
                        | "do"
                        | "else"
                        | "yield"
                        | "await"
                );
            seen = match (word, &seen) {
                ("export", _) if at_statement && depth == 0 => Seen::Export,
                ("const", Seen::Export) => Seen::ExportConst,
                ("meta", Seen::ExportConst) => {
                    self.skip_trivia();
                    if self.peek() != Some('=') {
                        return false;
                    }
                    self.advance();
                    self.skip_trivia();
                    if self.peek() != Some('{') {
                        // An initializer that is not an object literal: a call,
                        // an identifier, a spread. Nothing to read, and the
                        // harness rejects it too.
                        return false;
                    }
                    self.advance();
                    return true;
                }
                _ => Seen::Nothing,
            };
            at_statement = false;
        }
    }

    /// Skip a regex literal, the cursor sitting on its opening `/` (WF-57).
    /// A backslash escapes the next character, a `[ ... ]` class hides a `/`,
    /// and an unescaped `/` outside a class closes the literal, after which its
    /// flags are skipped. An unterminated literal stops, unconsumed, at the
    /// line terminator (or end of file) that ends it, so the caller still sees
    /// the line break as a statement boundary. Every step is a whole character.
    fn skip_regex(&mut self) {
        fn line_end(c: Option<char>) -> bool {
            matches!(c, None | Some('\n' | '\r' | '\u{2028}' | '\u{2029}'))
        }
        self.advance();
        let mut in_class = false;
        loop {
            let c = self.peek();
            if line_end(c) {
                return;
            }
            match c {
                Some('\\') => {
                    self.advance();
                    if line_end(self.peek()) {
                        return;
                    }
                    self.advance();
                }
                Some('[') => {
                    in_class = true;
                    self.advance();
                }
                Some(']') => {
                    in_class = false;
                    self.advance();
                }
                Some('/') if !in_class => {
                    self.advance();
                    let _ = self.read_ident();
                    return;
                }
                _ => self.advance(),
            }
        }
    }

    /// Read the depth-1 keys of the object literal the cursor sits inside,
    /// having just consumed its `{`.
    ///
    /// Every pass of the loop advances the cursor, unconditionally. Neither
    /// `read_ident` nor `skip_value` consumes a character the other cannot
    /// start with - a stray `)` or `]` at depth 0, say, which `read_ident`
    /// refuses and `skip_value` leaves for a caller that is not there - so
    /// without the explicit bump below the loop would restart on the same index
    /// forever. This reader runs on every discovered workflow in the ordinary
    /// catalog scan, holding the process lock, so a no-progress path is a hang
    /// of every verb, not a bad read. WF-5 lets this yield less on malformed
    /// code; it never lets it fail or stall.
    fn read_meta_object(&mut self) -> WorkflowMeta {
        let mut meta = WorkflowMeta::default();
        loop {
            self.skip_trivia();
            let Some(c) = self.peek() else { return meta };
            match c {
                '}' => {
                    self.advance();
                    return meta;
                }
                ',' => {
                    self.advance();
                    continue;
                }
                _ => {}
            }
            let entry_start = self.i;

            // The key: bare, quoted, or computed. A computed key is read as no
            // key at all, so its value is skipped like any unrecognized one.
            let key: Option<String> = match c {
                '\'' | '"' | '`' => self.read_string(),
                '[' => {
                    self.skip_value();
                    None
                }
                // A bare key is a borrow of the text; the quoted form has to be
                // unescaped into a `String`, so the two meet as one here.
                _ => self.read_ident().map(str::to_string),
            };

            self.skip_trivia();
            if self.peek() != Some(':') {
                // Shorthand (`name,`), a method (`run() {}`), or a spread.
                // Nothing to bind, so skip to the next entry.
                self.skip_value();
                if self.i == entry_start {
                    // Nothing here was consumable. Drop the character and carry
                    // on: the object is malformed, and the keys after it are
                    // still worth reading.
                    self.advance();
                }
                continue;
            }
            self.advance();
            self.skip_trivia();

            let value = match self.peek() {
                Some('\'' | '"' | '`') => {
                    let v = self.read_string();
                    // A template that turned out to be interpolated has been
                    // consumed; there is nothing left of this entry to skip.
                    // A string that is only the head of an expression
                    // (`'a' + 'b'`) is not a literal value: drop it and skip
                    // the rest of the entry.
                    if v.is_some() {
                        self.skip_trivia();
                        if matches!(self.peek(), Some(ch) if ch != ',' && ch != '}') {
                            self.skip_value();
                            None
                        } else {
                            v
                        }
                    } else {
                        v
                    }
                }
                _ => {
                    self.skip_value();
                    None
                }
            };

            // Last writer wins, as it does in JavaScript. A duplicate key in a
            // hand-written `meta` is pathological, but guessing the other way
            // would report a value the harness does not use.
            match (key.as_deref(), value) {
                (Some("name"), Some(v)) => meta.name = Some(v),
                (Some("description"), Some(v)) => meta.description = Some(v),
                (Some("whenToUse"), Some(v)) => meta.when_to_use = Some(v),
                _ => {}
            }
        }
    }

    /// Skip a value (or anything else) up to the comma or closing brace that
    /// ends it, tracking nesting and skipping strings and comments. The
    /// terminator itself is left for the caller.
    fn skip_value(&mut self) {
        let mut depth = 0usize;
        loop {
            self.skip_trivia();
            let Some(c) = self.peek() else { return };
            match c {
                '\'' | '"' | '`' => {
                    let _ = self.read_string();
                }
                '{' | '[' | '(' => {
                    depth += 1;
                    self.advance();
                }
                '}' | ']' | ')' => {
                    if depth == 0 {
                        // The object's own closing brace: the caller handles it.
                        return;
                    }
                    depth -= 1;
                    self.advance();
                }
                ',' if depth == 0 => return,
                _ => self.advance(),
            }
        }
    }
}

#[cfg(test)]
mod tests;
