//! ANSI-escape sanitization shared between the CLI and TUI layers.
//!
//! The CLI applies `strip_ansi` at every catalog-string display site
//! (commands/, MKT-9 / DSC-69). This module exposes the same logic as
//! `pub(crate)` so the TUI data layer can sanitize at its model boundary
//! (TUI-60) without depending on commands/.

/// An item's identity key (`kind:name`), where `name` is attacker-controlled:
/// a directory name in a melded repo, or a `[[items]] name` in its
/// `mind.toml` (DSC-95). This wraps the raw string so the two readings of a
/// key -- identity (map/set lookups, comparisons, the manifest key, a path
/// component) and display (a human/`--json` print site) -- are distinct
/// types, not two methods on `String` that happen to look alike at a call
/// site.
///
/// The actual property this type provides: `Display` is withheld, so the
/// DEFAULT formatting path (`println!("{}", key)`, `format!("{key}")`,
/// `{}` inside a `--json` struct via `#[derive(Serialize)]` on a `String`
/// field) cannot leak a raw key -- those are compile errors instead of a
/// call-site discipline a 19th print site could quietly skip. `.as_str()`
/// (identity) and `impl From<ItemKey> for String` (identity, e.g. to key a
/// `BTreeMap<String, _>`) remain as explicit, EXPLICITLY NAMED escape
/// hatches: each call site that reaches for one is stating, in its own
/// text, "I want the raw reading" -- the type does not stop a caller from
/// asking for the raw string, it only stops that string from reaching a
/// terminal by accident via the default path. Discipline is still required
/// at each `as_str()`/`.into()` call site; this type narrows where that
/// discipline is needed to those explicit sites instead of every print site
/// in the codebase.
///
/// `Debug` is still derived and is safe to use in a `{:?}` (e.g. a panic
/// message or an `expect`): `Debug for str` escapes control characters (an
/// ESC becomes `\u{1b}`), so it cannot forge a terminal escape sequence the
/// way `Display` could.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct ItemKey(String);

impl ItemKey {
    /// Build a key from its raw `kind:name` (or similar) string. Callers are
    /// the three `key()` constructors (`InstalledItem`, `CatalogItem`,
    /// `UnmanagedItem`); construct via those rather than directly where a
    /// `CatalogItem`/`InstalledItem`/`UnmanagedItem` is available.
    pub(crate) fn new(raw: impl Into<String>) -> Self {
        ItemKey(raw.into())
    }

    /// The raw key, for identity use only: map/set lookups, equality
    /// comparisons, a manifest key, a path component. An explicit,
    /// discipline-guarded escape hatch (see the type doc above) -- it does
    /// not sanitize, so a caller reaching for it is asking for the raw
    /// reading and must not hand the result to a `println!`/`format!`/
    /// `eprintln!` or a `--json` field; use [`Self::display`] there instead.
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }

    /// The key sanitized for a terminal (DSC-95): the only string this type
    /// produces that may reach a human/`--json` print site.
    pub(crate) fn display(&self) -> String {
        strip_ansi(&self.0)
    }
}

impl std::borrow::Borrow<str> for ItemKey {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl PartialEq<str> for ItemKey {
    fn eq(&self, other: &str) -> bool {
        self.0 == other
    }
}

impl PartialEq<&str> for ItemKey {
    fn eq(&self, other: &&str) -> bool {
        self.0 == *other
    }
}

impl PartialEq<ItemKey> for str {
    fn eq(&self, other: &ItemKey) -> bool {
        self == other.0
    }
}

impl PartialEq<ItemKey> for &str {
    fn eq(&self, other: &ItemKey) -> bool {
        *self == other.0
    }
}

/// Escape hatch for a call site that genuinely needs to own the raw string
/// as a plain `String` (e.g. to insert as a `BTreeMap<String, _>` key so an
/// on-disk format stays unchanged). Still the raw, unsanitized value --
/// identity, not display; see the type doc above for why this and
/// [`ItemKey::as_str`] are the two named, explicit ways to reach it.
///
/// No `Serialize`/`Deserialize` impl exists for `ItemKey` itself, and
/// deliberately so: nothing in this codebase serializes an `ItemKey`
/// directly today (every persisted/JSON site goes through this `Into<String>`
/// or `.as_str()` first), and adding a transparent `Serialize` impl would
/// reopen exactly the leak this type exists to close -- a future
/// `#[derive(Serialize)]` struct with a raw `ItemKey` field would silently
/// emit the unsanitized string into a `--json` envelope with no compile
/// error, the same class of miss (`ItemHooksJson`-style) this refactor was
/// written to catch.
impl From<ItemKey> for String {
    fn from(k: ItemKey) -> String {
        k.0
    }
}

/// Whether `c` is a C0, DEL, or C1 control character (the "collapse to a
/// space" bucket [`strip_ansi`] uses for a run of these -- see there).
fn is_control(c: char) -> bool {
    c < '\x20' || ('\x7f'..='\u{009f}').contains(&c)
}

/// Whether `c` is a security-blocked Unicode code point: a bidi-override,
/// directional-mark, or zero-width/invisible character (spoofing vectors), a
/// line/paragraph separator, or a member of the Unicode tag block or the
/// variation-selector block. Silently dropped by [`strip_ansi`], with no space
/// substituted -- unlike a control character, none of these represents a word
/// boundary, so inserting a space where one of them sat would add whitespace
/// that was never there.
///
/// This is the Unicode format category (Cf) -- code points that affect layout
/// or rendering but carry no visible glyph of their own -- plus two blocks that
/// are not Cf but are equally invisible: the tag block (U+E0000-U+E007F,
/// nominally deprecated but the standard "invisible ASCII smuggling" vector: a
/// payload hidden in tag characters renders as nothing to a human at a
/// terminal, yet is plain text to a parser or an AI agent reading the same
/// string) and the variation selectors (U+FE00-U+FE0F, U+E0100-U+E01EF: they
/// modify the glyph of the character before them and are themselves invisible,
/// so they can be smuggled between two characters to defeat a substring
/// comparison the same way a zero-width character can). Deliberately NOT
/// blocked: combining marks (U+0300 range) and printable non-ASCII generally --
/// both are visible, so stripping them would corrupt legitimate non-English
/// text (see [`strip_ansi`]'s doc comment) without closing an invisibility
/// vector.
///
/// The set is every Unicode `Default_Ignorable_Code_Point` (DerivedCoreProperties:
/// the code points a renderer shows as nothing), plus the line/paragraph
/// separators and the interlinear annotation characters (NS-75). That
/// includes ZWNJ/ZWJ (U+200C/U+200D): an item named `review` + ZWJ would
/// otherwise pass [`has_blocked_chars`] and display identically to `review`.
/// The cost is display-only: an emoji ZWJ sequence in a curator message
/// splits into its component emoji, the same trade already made for U+FE0F.
///
/// M5 (NS-73) broadened this from the original bidi/zero-width/separator set;
/// every code point blocked before that change is still blocked (a superset),
/// so DSC-96-era callers that only exercise the older set keep working.
fn is_blocked_unicode(c: char) -> bool {
    matches!(
        c,
        // Bidi-override code points: phishing/spoofing vectors.
        '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
        // Line separator and paragraph separator.
        | '\u{2028}' | '\u{2029}'
        // Directional marks (LRM, RLM, Arabic Letter Mark): weaker spoofing
        // vectors than the overrides above, but still non-printing marks that
        // can misrepresent direction-sensitive text; stripped as
        // defense-in-depth (the overrides are the primary threat and are
        // already blocked above).
        | '\u{200E}' | '\u{200F}' | '\u{061C}'
        // Zero-width characters (ZWSP, ZWNJ, ZWJ; U+200E/U+200F are the marks
        // above): invisible, so a hostile source can use them to defeat a
        // visual/substring comparison of a sanitized string.
        | '\u{200B}'..='\u{200D}' | '\u{FEFF}'
        // Soft hyphen: renders as nothing unless a line break falls there.
        | '\u{00AD}'
        // Combining grapheme joiner: a mark with no glyph.
        | '\u{034F}'
        // Mongolian free variation selectors and vowel separator.
        | '\u{180B}'..='\u{180F}'
        // Khmer inherent vowels: default-ignorable, render as nothing.
        | '\u{17B4}' | '\u{17B5}'
        // Word joiner, invisible math operators, the reserved U+2065, and the
        // deprecated Cf format characters (inhibit/activate symmetric
        // swapping, national/nominal digit shapes). The isolates U+2066-U+2069
        // in the middle of this run are listed with the bidi overrides above.
        | '\u{2060}'..='\u{2065}'
        | '\u{206A}'..='\u{206F}'
        // Variation selectors: modify the glyph of the preceding character
        // and are themselves invisible, so one can be smuggled between two
        // characters to defeat a substring comparison.
        | '\u{FE00}'..='\u{FE0F}'
        // Reserved default-ignorable code points, and interlinear annotation
        // characters (invisible markup, never meant to reach a plain-text
        // display).
        | '\u{FFF0}'..='\u{FFFB}'
        // Hangul fillers: assigned code points that render as blank.
        | '\u{115F}' | '\u{1160}' | '\u{3164}' | '\u{FFA0}'
        // Shorthand format controls and musical symbol format controls.
        | '\u{1BCA0}'..='\u{1BCA3}' | '\u{1D173}'..='\u{1D17A}'
        // The Unicode tag block (U+E0000-U+E007F), the supplementary variation
        // selectors (U+E0100-U+E01EF), and the reserved default-ignorable rest
        // of plane 14. The tag block is the standard "invisible ASCII
        // smuggling" vector -- a payload hidden here renders as nothing to a
        // human at a terminal, yet is plain text to a parser or an AI agent
        // reading the same string.
        | '\u{E0000}'..='\u{E0FFF}'
    )
}

/// Strip ANSI escape sequences, C0/DEL/C1 control characters, and Unicode
/// bidi-override/separator/zero-width/invisible code points from `s`
/// (DSC-69, MKT-9; the invisible/format set is [`is_blocked_unicode`], NS-73).
///
/// Printable non-ASCII (U+00A0 and above, minus the blocked ranges) is
/// preserved so non-English curator messages are not corrupted.
///
/// The first pass, `strip_ansi_escapes::strip`, is itself a small terminal
/// emulator: it does not merely delete a recognized escape sequence, it
/// *executes* it against a virtual terminal state and forwards only what that
/// terminal would have printed. One consequence a caller composing a display
/// string must know about: a bare OSC introducer (`\x1b]`) with no terminator
/// is treated as "sequence still open" and consumes everything after it to the
/// end of input -- so a value ending in an unterminated OSC (e.g. an item named
/// `evil\x1b]`) silently swallows whatever a caller appends *after* it in the
/// same composed string, not just the item name itself. Sanitize each field
/// with this function BEFORE composing a line out of several fields, never
/// after: compose-then-sanitize lets one field's dangling escape eat its
/// neighbors.
///
/// A maximal run of consecutive control characters that reach this function's
/// own filter collapses to a single space rather than vanishing, so text
/// built by joining lines with one -- a multi-line hook command embedded in a
/// consent disclosure, say -- does not have two originally-separate lines
/// silently fuse into one word when the separator between them is stripped
/// (CLI-224). In practice the only control character that ever reaches this
/// filter is `\n`: the first pass, `strip_ansi_escapes::strip`, is itself a
/// small terminal emulator that forwards a C0 control byte to its output only
/// when it is `\n` (see its `Perform::execute`), so every other C0/DEL/C1
/// control is already gone, without a trace, before this function's loop
/// runs -- unaffected by the collapse behavior below, which only ever
/// operates on what actually arrives. A security-blocked Unicode code point
/// ([`is_blocked_unicode`]) is still dropped with no space substituted: none
/// of those represents a word boundary the way a control character does.
pub(crate) fn strip_ansi(s: &str) -> String {
    let bytes = strip_ansi_escapes::strip(s);
    // Input is valid UTF-8, so output is too; lossy conversion is a no-op in practice.
    let text = String::from_utf8_lossy(&bytes);
    let mut out = String::with_capacity(text.len());
    let mut in_control_run = false;
    for c in text.chars() {
        if is_blocked_unicode(c) {
            continue;
        }
        if is_control(c) {
            if !in_control_run {
                out.push(' ');
                in_control_run = true;
            }
            continue;
        }
        out.push(c);
        in_control_run = false;
    }
    out
}

/// [`strip_ansi`] each line of `s` on its own, keeping the line breaks, for
/// multi-line text such as git's stderr (CLI-186). Sanitizing the whole string
/// would collapse every newline to a space.
pub(crate) fn strip_ansi_lines(s: &str) -> String {
    s.lines().map(strip_ansi).collect::<Vec<_>>().join("\n")
}

/// Render a shell command a consent surface asks the user to approve (HOOK-91,
/// HOOK-199), so what is shown is what runs.
///
/// [`strip_ansi`] cannot be used here: it deletes a whole escape sequence, OSC
/// payload included, while `sh -c` still executes the bytes inside it, so
/// `echo ok \x1b]; curl ... | sh #\x07` would display as `echo ok`. Instead
/// every control character (ESC, CR, BEL, ...) and every blocked invisible code
/// point is written as a visible `\u{..}` escape, and nothing is dropped. A tab
/// stays a tab. Each newline is written as `newline`, so a caller can keep a
/// multi-line script readable (a newline plus the field's indent) or keep a
/// one-line message unambiguous (`\n`).
// spec: HOOK-91 HOOK-199
pub(crate) fn show_command(s: &str, newline: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\n' => out.push_str(newline),
            '\t' => out.push('\t'),
            c if is_control(c) || is_blocked_unicode(c) => {
                out.push_str(&format!("\\u{{{:x}}}", u32::from(c)));
            }
            c => out.push(c),
        }
    }
    out
}

/// Sanitize a filesystem path for display (DSC-95): a path built from a
/// source-controlled item name (a store path, a lobe link target) can embed
/// ANSI/control/bidi bytes just as much as the name itself.
// spec: CLI-232 DSC-95
pub(crate) fn display_path(p: &std::path::Path) -> String {
    strip_ansi(&p.display().to_string())
}

/// Whether `s` contains any character [`strip_ansi`] would remove or collapse: a
/// C0/DEL/C1 control character (ESC, `\x1b`, is one, so any ANSI escape sequence
/// makes this true) or a security-blocked Unicode code point -- bidi override,
/// directional mark, zero-width/invisible format character, line/paragraph
/// separator, or a member of the Unicode tag block or the variation-selector
/// block ([`is_blocked_unicode`], broadened by NS-73).
///
/// Use this to *reject* a source-controlled value that will key a filesystem
/// path, a namespace prefix, or an item's identity (DSC-95, DSC-96, NS-72,
/// NS-73), where sanitizing in place would silently mutate identity -- e.g. two
/// item names that differ only by a tag-block code point would otherwise
/// render identically after display sanitization, making them indistinguishable
/// in `recall`/`probe` while remaining distinct on disk. To clean a value that
/// is only ever displayed, use [`strip_ansi`] instead.
pub(crate) fn has_blocked_chars(s: &str) -> bool {
    s.chars().any(|c| is_control(c) || is_blocked_unicode(c))
}

/// Single-quote `s` for safe interpolation into a POSIX shell command line
/// (HOOK-106): every embedded single quote is closed, escaped with a
/// backslash-quoted literal quote, and reopened -- the standard `'\''` idiom.
/// A resolved source or item identity is attacker-influenced (a source name,
/// marketplace alias, or item-link path segment; see `validate_prefix` /
/// `is_safe_manifest_path`, which allow shell metacharacters) and is placed
/// verbatim into a "copy this and run it" remedy, so every such identity must
/// pass through here before it reaches a formatted command string. Quoting
/// even a value with no metacharacters is harmless (`'plain'` behaves
/// identically to `plain` once past the shell), so this is applied
/// unconditionally rather than only when something "looks dangerous".
///
/// `pub(crate)` so the non-error skip NOTE `commands/hooks_run.rs` prints during
/// the hook loop (which interpolates the same attacker-influenced identity into a
/// pasteable `mind hooks run <id> ...` command) reuses this exact quoting rather
/// than re-deriving it, keeping the note and the
/// [`crate::error::MindError::HooksNotRun`] error
/// consistent (HOOK-106).
pub(crate) fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests;
