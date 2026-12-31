//! Terminal output context: color, Unicode glyphs, and the `--json` emitter.

use std::sync::OnceLock;

use serde::Serialize;

use crate::error::{MindError, Result};

static CTX: OnceLock<OutputCtx> = OnceLock::new();

/// `value` as a pretty-printed `--json` document. Every document is an object
/// with a top-level `"schema": 1`, and its tokens are hyphenated; a debug build
/// panics on one that is not, so a test driving the verb catches it.
// spec: CLI-270 CLI-309
pub(crate) fn json_document<T: Serialize>(value: &T) -> Result<String> {
    if cfg!(debug_assertions) {
        let doc = serde_json::to_value(value).unwrap_or_default();
        assert!(
            doc["schema"] == 1,
            "a --json document is an object with `schema: 1`"
        );
        assert_eq!(misspelled_token(&doc), None, "not a hyphenated token");
    }
    serde_json::to_string_pretty(value).map_err(|e| MindError::json("json output", e))
}

/// The first `action`, `outcome`, `reason`, or `kind` in `doc`, at any depth,
/// that is not lowercase words joined by hyphens.
// spec: CLI-309
fn misspelled_token(doc: &serde_json::Value) -> Option<&str> {
    use serde_json::Value;
    let hyphenated = |s: &str| {
        s.split('-').all(|word| {
            !word.is_empty()
                && word
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        })
    };
    match doc {
        Value::Object(fields) => fields.iter().find_map(|(name, v)| match v {
            Value::String(s) if ["action", "outcome", "reason", "kind"].contains(&&**name) => {
                (!hyphenated(s)).then_some(s.as_str())
            }
            v => misspelled_token(v),
        }),
        Value::Array(entries) => entries.iter().find_map(misspelled_token),
        _ => None,
    }
}

/// Serialize `value` as pretty JSON to stdout (for the `--json` flags). Shared by
/// every verb that emits structured output and by `evolve` (`commands/evolve.rs`).
pub(crate) fn print_json<T: Serialize>(value: &T) -> Result<()> {
    println!("{}", json_document(value)?);
    Ok(())
}

/// Emit one advisory line that is NOT part of a verb's machine-readable result:
/// a `note:`-style aside, a skipped-hook disclosure, a degraded-but-continuing
/// remark. Text mode writes it to stdout, byte for byte the `println!` it
/// replaces; `--json` writes it to stderr instead, so stdout stays exactly one
/// JSON document (CLI-217).
///
/// Use this for anything printed on a path that can also reach `print_json`.
/// A line that is already behind an `if out.json { return print_json(..) }`
/// early return can stay a plain `println!`; one that is not, cannot.
// spec: CLI-217
pub fn note(msg: impl AsRef<str>) {
    let msg = msg.as_ref();
    // spec: PRG-5
    crate::progress::suspend(|| {
        if ctx().json {
            eprintln!("{msg}");
        } else {
            println!("{msg}");
        }
    });
}

/// `names` on one line, the first `max` of them by name.
pub fn capped_list(names: &[String], max: usize) -> String {
    match names.len().saturating_sub(max) {
        0 => names.join(", "),
        more => format!("{}, and {more} more", names[..max].join(", ")),
    }
}

/// [`note`] with the context's warn marker (`!`) prefixed: the same routing
/// (stdout in text mode, stderr under `--json`, CLI-217) for a line that
/// reports something the user should act on but that did not stop the verb.
// spec: CLI-217
pub fn warn(msg: impl AsRef<str>) {
    let out = ctx();
    note(format!("{} {}", out.warn(), msg.as_ref()));
}

/// Whether the catalog scan's degraded-state warnings are muted (DSC-102).
static SCAN_QUIET: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Mute (or unmute) the catalog scan's degraded-state warnings for this process.
///
/// The TUI sets this for as long as it owns the terminal. Unlike [`set_ctx`],
/// which resolves once from the global flags, this is a live toggle: the scan
/// runs on the TUI's ~1s poll tick (TUI-15), so a warning about a persistent
/// condition (a linked source whose directory is gone, an item manifest that
/// will not parse) is not a one-time notice there but a line written into the
/// alternate screen every second.
///
/// spec: DSC-102
fn set_scan_quiet(quiet: bool) {
    SCAN_QUIET.store(quiet, std::sync::atomic::Ordering::Relaxed);
}

/// Whether [`set_scan_quiet`] is currently in effect.
pub fn scan_quiet() -> bool {
    SCAN_QUIET.load(std::sync::atomic::Ordering::Relaxed)
}

/// Mutes (or unmutes) the scan warnings until dropped, then puts back what was
/// in effect.
///
/// spec: DSC-102
pub struct ScanQuiet(bool);

impl ScanQuiet {
    pub fn set(quiet: bool) -> Self {
        let was = scan_quiet();
        set_scan_quiet(quiet);
        Self(was)
    }
}

impl Drop for ScanQuiet {
    fn drop(&mut self) {
        set_scan_quiet(self.0);
    }
}

/// Emit one degraded-state warning from the catalog scan, unless muted by
/// [`ScanQuiet`]. `msg` is already composed and sanitized by the caller.
///
/// spec: DSC-102
pub fn scan_warn(msg: impl AsRef<str>) {
    if scan_quiet() {
        return;
    }
    // spec: PRG-5
    crate::progress::suspend(|| eprintln!("{}", msg.as_ref()));
}

/// Install the process-wide output context. Call once, early in `main`, after
/// parsing the global flags. A second call is ignored.
pub fn set_ctx(ctx: OutputCtx) {
    let _ = CTX.set(ctx);
}

/// The process-wide output context. Defaults to plain (no color, no Unicode,
/// json=false) when `set_ctx` was never called — the safe default for unit/
/// integration tests and any non-main caller.
pub fn ctx() -> OutputCtx {
    CTX.get().copied().unwrap_or(OutputCtx {
        json: false,
        color: false,
        unicode: false,
        tui_unicode: false,
        verbose: false,
    })
}

/// Output capabilities resolved once from the global flags + environment.
#[derive(Clone, Copy)]
pub struct OutputCtx {
    pub json: bool,
    pub color: bool,
    pub unicode: bool,
    /// The TUI's Unicode-glyph capability (TUI-65). Unlike `unicode` (the CLI
    /// gate, CLI-151, which couples color and glyphs), this does NOT fold in
    /// `NO_COLOR`: in the TUI, `NO_COLOR` disables only color and the Unicode
    /// markers stay. Only a non-UTF-8 locale, `--ascii`, `--json`, or a non-TTY
    /// stdout force the ASCII glyph fallback.
    pub tui_unicode: bool,
    pub verbose: bool,
}

impl OutputCtx {
    /// Build from the global `--json`/`--ascii`/`--verbose` flags plus the environment and TTY.
    pub fn detect(json: bool, ascii: bool, verbose: bool) -> Self {
        use std::io::IsTerminal;
        let is_tty = std::io::stdout().is_terminal();
        let no_color = crate::settings::Env.no_color();
        let utf8_locale = detect_utf8_locale();
        Self {
            verbose,
            ..Self::compute(json, ascii, is_tty, no_color, utf8_locale)
        }
    }

    /// Pure, fully-injected core of `detect` so the gate is unit-testable without
    /// real env/tty. `detect` is just
    /// `compute(json, ascii, stdout_is_tty, no_color_set, utf8_locale)`.
    pub fn compute(
        json: bool,
        ascii: bool,
        is_tty: bool,
        no_color: bool,
        utf8_locale: bool,
    ) -> Self {
        // color and unicode are true ONLY when ALL of: is_tty AND utf8_locale AND NOT
        // no_color AND NOT json AND NOT ascii.
        let rich = is_tty && utf8_locale && !no_color && !json && !ascii;
        Self {
            json,
            color: rich,
            unicode: rich,
            // spec: TUI-65 - the TUI glyph gate omits no_color: NO_COLOR must
            // drop color only, never the Unicode markers.
            tui_unicode: is_tty && utf8_locale && !json && !ascii,
            verbose: false,
        }
    }

    // --- Semantic status markers ---

    /// Installed / success marker.  Unicode "✓" (green) or ASCII "+".
    pub fn ok(&self) -> String {
        if self.unicode {
            self.green("✓")
        } else {
            "+".to_string()
        }
    }

    /// Installed-but-stale marker.  An installed item whose source has moved
    /// ahead -- between [`ok`](Self::ok) (installed and current) and
    /// [`available`](Self::available) (not installed). Unicode "↑" (yellow,
    /// signalling an upgrade is available) or ASCII "^".
    pub fn stale(&self) -> String {
        if self.unicode {
            self.yellow("↑")
        } else {
            "^".to_string()
        }
    }

    /// Available / inactive marker.  Unicode "○" (dim) or ASCII "-".
    pub fn available(&self) -> String {
        if self.unicode {
            self.dim("○")
        } else {
            "-".to_string()
        }
    }

    /// Drift / removed / warn marker.  Unicode "!" (yellow) or ASCII "!".
    pub fn warn(&self) -> String {
        if self.unicode {
            self.yellow("!")
        } else {
            "!".to_string()
        }
    }

    /// Error marker.  Unicode "✗" (red) or ASCII "x".
    pub fn err(&self) -> String {
        if self.unicode {
            self.red("✗")
        } else {
            "x".to_string()
        }
    }

    /// Source / section bullet.  Unicode "●" or ASCII "*".
    pub fn bullet(&self) -> String {
        if self.unicode {
            "●".to_string()
        } else {
            "*".to_string()
        }
    }

    /// Marker of a detail line under a bullet.  Unicode "·" (dim) or ASCII "-".
    pub fn detail(&self) -> String {
        if self.unicode {
            self.dim("·")
        } else {
            "-".to_string()
        }
    }

    // --- Color wrappers ---

    /// Wrap `s` in green SGR codes, or return `s` unchanged when color is off.
    pub fn green(&self, s: &str) -> String {
        if self.color {
            format!("\x1b[32m{s}\x1b[0m")
        } else {
            s.to_string()
        }
    }

    /// Wrap `s` in yellow SGR codes, or return `s` unchanged when color is off.
    pub fn yellow(&self, s: &str) -> String {
        if self.color {
            format!("\x1b[33m{s}\x1b[0m")
        } else {
            s.to_string()
        }
    }

    /// Wrap `s` in red SGR codes, or return `s` unchanged when color is off.
    pub fn red(&self, s: &str) -> String {
        if self.color {
            format!("\x1b[31m{s}\x1b[0m")
        } else {
            s.to_string()
        }
    }

    /// Wrap `s` in dim SGR codes, or return `s` unchanged when color is off.
    pub fn dim(&self, s: &str) -> String {
        if self.color {
            format!("\x1b[2m{s}\x1b[0m")
        } else {
            s.to_string()
        }
    }

    /// Wrap `s` in bold SGR codes, or return `s` unchanged when color is off.
    pub fn bold(&self, s: &str) -> String {
        if self.color {
            format!("\x1b[1m{s}\x1b[0m")
        } else {
            s.to_string()
        }
    }

    /// Print rows as aligned columns.
    ///
    /// Every column except the last is left-padded to the widest VISIBLE width in
    /// that column; the last column is left as-is; trailing empty cells are trimmed.
    /// Width is measured ignoring ANSI SGR escapes via [`visible_width`].
    /// Columns are separated by two spaces.
    ///
    /// DSC-95: each cell is sanitized (`crate::sanitize::strip_ansi`) before
    /// the line is composed, not after. A cell built from a source-controlled
    /// name can carry an unterminated ANSI/OSC sequence; `strip_ansi_escapes`
    /// is a state machine, so sanitizing the already-composed line would let
    /// that sequence consume whatever a caller appended after it (a role tag,
    /// a status marker) instead of just the hostile cell. Sanitizing per cell
    /// keeps the damage contained to the cell that carried it. This is a
    /// single chokepoint: every `print_rows` caller is covered without having
    /// to sanitize at each call site.
    ///
    /// With color on, the SGR codes this type's own wrappers emit
    /// ([`Self::green`], [`Self::dim`], ...) are kept, so a status marker or a
    /// dimmed column keeps its color; every other escape is still stripped.
    // spec: CLI-232 DSC-95
    pub fn print_rows(&self, rows: &[Vec<String>]) {
        let Some(ncols) = rows.iter().map(Vec::len).max() else {
            return;
        };
        let rows: Vec<Vec<String>> = rows
            .iter()
            .map(|row| row.iter().map(|cell| self.sanitize_cell(cell)).collect())
            .collect();
        let mut widths = vec![0usize; ncols];
        for row in &rows {
            for (i, cell) in row.iter().enumerate() {
                if i + 1 < ncols {
                    widths[i] = widths[i].max(visible_width(cell));
                }
            }
        }
        for row in &rows {
            let mut line = String::new();
            for (i, cell) in row.iter().enumerate() {
                if i > 0 {
                    line.push_str("  ");
                }
                if i + 1 < ncols {
                    let pad = widths[i].saturating_sub(visible_width(cell));
                    line.push_str(cell);
                    line.extend(std::iter::repeat_n(' ', pad));
                } else {
                    line.push_str(cell);
                }
            }
            println!("{}", line.trim_end());
        }
    }

    /// One [`Self::print_rows`] cell, sanitized: [`crate::sanitize::strip_ansi`]
    /// over the text between the [`OWN_SGR`] codes, which are kept when color
    /// is on. Each run of text is stripped on its own, so an unterminated
    /// escape in one run cannot consume a kept code after it.
    fn sanitize_cell(&self, cell: &str) -> String {
        if !self.color {
            return crate::sanitize::strip_ansi(cell);
        }
        let mut out = String::with_capacity(cell.len());
        let mut rest = cell;
        while let Some((at, code)) = OWN_SGR
            .iter()
            .filter_map(|code| rest.find(code).map(|at| (at, *code)))
            .min_by_key(|(at, _)| *at)
        {
            out.push_str(&crate::sanitize::strip_ansi(&rest[..at]));
            out.push_str(code);
            rest = &rest[at + code.len()..];
        }
        out.push_str(&crate::sanitize::strip_ansi(rest));
        out
    }
}

/// The SGR codes [`OutputCtx`]'s color wrappers emit: reset, bold, dim, red,
/// green, yellow. None of them moves the cursor or hides text.
const OWN_SGR: &[&str] = &[
    "\x1b[0m", "\x1b[1m", "\x1b[2m", "\x1b[31m", "\x1b[32m", "\x1b[33m",
];

/// Visible (display) width of `s`, ignoring ANSI SGR escape sequences like
/// `"\x1b[32m"` ... `"\x1b[0m"`. Uses `unicode-width` for each surviving char's
/// terminal column width (0 for combining marks, 1 for most, 2 for wide
/// CJK/emoji), not a raw char count, so a row containing wide characters
/// aligns with plain-ASCII rows instead of coming up short by however many
/// double-width characters it has.
pub fn visible_width(s: &str) -> usize {
    use unicode_width::UnicodeWidthChar;
    let mut count = 0usize;
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            // Consume the rest of the CSI/SGR sequence: '[' then digits/semicolons
            // then a single letter terminator (e.g. 'm').
            if chars.next() == Some('[') {
                for c2 in chars.by_ref() {
                    if c2.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            // If the char after ESC is not '[', we consumed just ESC and one unknown
            // char; we don't count either but we already advanced past them.
        } else {
            count += c.width().unwrap_or(0);
        }
    }
    count
}

/// The width plain output wraps to: `COLUMNS` when set to a number, else the
/// terminal's width when stdout is one, else 80. Never below 40, so a tiny or
/// bogus value still leaves room for a prefix and a word.
pub fn term_width() -> usize {
    use std::io::IsTerminal;
    let env = crate::settings::Env.columns();
    let tty = || {
        std::io::stdout()
            .is_terminal()
            .then(|| crossterm::terminal::size().ok())
            .flatten()
            .map(|(cols, _)| usize::from(cols))
    };
    env.or_else(tty).unwrap_or(80).max(40)
}

/// Lay `tokens` out on lines no wider than `width`, joined by single spaces:
/// the first line starts with `first`, each later one with `cont` (a hanging
/// indent). A line breaks only between tokens, so a token wider than the room
/// left overflows its own line rather than being split.
pub fn wrap_tokens<S: AsRef<str>>(
    tokens: &[S],
    first: &str,
    cont: &str,
    width: usize,
) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = first.to_string();
    let mut empty = true;
    for token in tokens {
        let token = token.as_ref();
        if !empty && visible_width(&line) + 1 + visible_width(token) > width {
            lines.push(std::mem::replace(&mut line, cont.to_string()));
            empty = true;
        }
        if !empty {
            line.push(' ');
        }
        line.push_str(token);
        empty = false;
    }
    lines.push(line);
    lines
}

/// Whether the active locale advertises UTF-8 ([`crate::settings::Env::utf8_locale`]).
pub(crate) fn detect_utf8_locale() -> bool {
    crate::settings::Env.utf8_locale()
}

#[cfg(test)]
mod tests;
